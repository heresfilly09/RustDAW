//! Offline arrangement render and audio export.
//!
//! The reference renders through `gui.RenderWindow`: `TMixDownWorker` (56 B,
//! one slot) derives from `TRenderWorker`, and the window has WAV, FLAC, MP3
//! and OGG format controls (`forms.wavrenderform.formatbox.flacbox` and
//! `mp3box`). The preserved trace shows the host render switch
//! `/R /Ewav /F<project>`. The Rust path renders the project arrangement into
//! planar blocks with the same engine that plays live, then writes the file.
//!
//! The render drops the engine latency at the start, so the first musical
//! sample is at frame zero. The default tail is zero; a caller can add a tail
//! for reverbs and release envelopes.
//!
//! WAV uses `hound`. FLAC uses the pure-Rust `flacenc` encoder. MP3 uses the
//! pure-Rust shine encoder (`shine-rs`), with the bitrate control that the
//! reference `mp3bitratelabel` exposes. Dither is not applied, so a 16-bit
//! write has plain rounding. The reference dither box is documented as an
//! open item.
//!
//! See `docs/re-notes/11-transport-project.md` section 6.

use std::path::Path;

use flacenc::component::BitRepr;
use flacenc::error::Verify;
use hound::{SampleFormat, WavSpec, WavWriter};
use rustdaw_effects::{Limiter, LimiterParams};
use rustdaw_engine::graph::{BlockContext, Constant, Inputs, Processor};
use rustdaw_engine::{AudioBlock, DeviceConfig, Engine, Instrument, Lane, LaneSet, SineInstrument};
use rustdaw_mixer::{AuxBus, ChannelStrip, Send, SendBank};
use rustdaw_sequencer::playback::PlaybackScheduler;
use rustdaw_sequencer::Tick;
use shine_rs::{encode_pcm_to_mp3, Mp3EncoderConfig, StereoMode};

use crate::audio_clip::AudioClip;
use crate::project::Project;
use crate::ProjectError;

/// Options for one offline render.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExportOptions {
    /// Output sample rate.
    pub sample_rate: u32,
    /// Output channels.
    pub channels: usize,
    /// Frames per engine block.
    pub block_frames: usize,
    /// First musical tick to keep.
    pub start_tick: Tick,
    /// Exclusive last musical tick. Zero renders to the last clip end.
    pub end_tick: Tick,
    /// Extra frames after the last tick, in milliseconds.
    pub tail_ms: u64,
    /// Scale the result so its peak is 0.99.
    pub normalize: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            sample_rate: 48_000,
            channels: 2,
            block_frames: 512,
            start_tick: 0,
            end_tick: 0,
            tail_ms: 0,
            normalize: false,
        }
    }
}

impl ExportOptions {
    /// Validate the device shape.
    pub fn validate(&self) -> Result<(), ProjectError> {
        DeviceConfig::new(self.sample_rate, self.channels, self.block_frames)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
        if self.start_tick < 0
            || self.end_tick < 0
            || (self.end_tick > 0 && self.end_tick <= self.start_tick)
        {
            return Err(ProjectError::Encode(format!(
                "invalid export range {}..{}",
                self.start_tick, self.end_tick
            )));
        }
        Ok(())
    }
}

/// A rendered stereo or mono result in planar order.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderedAudio {
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Channel count.
    pub channels: usize,
    /// Frames per channel.
    pub frames: usize,
    /// Channel planes, `frames` samples each.
    pub samples: Vec<f32>,
}

/// One stem render: a soloed track plus the master bus.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderedStem {
    /// Track name, or `Master` for the full mix.
    pub name: String,
    /// Track id, or zero for the master.
    pub track: u32,
    /// Rendered audio.
    pub audio: RenderedAudio,
}

impl RenderedAudio {
    /// One channel plane.
    pub fn channel(&self, channel: usize) -> &[f32] {
        let start = channel * self.frames;
        &self.samples[start..start + self.frames]
    }

    /// Highest absolute sample.
    pub fn peak(&self) -> f32 {
        self.samples
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    }

    /// Duration in seconds.
    pub fn seconds(&self) -> f64 {
        self.frames as f64 / f64::from(self.sample_rate)
    }

    /// Interleaved frames.
    pub fn interleaved(&self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.samples.len());
        for frame in 0..self.frames {
            for channel in 0..self.channels {
                out.push(self.samples[channel * self.frames + frame]);
            }
        }
        out
    }

    /// Scale every sample. A non-finite or non-positive gain is ignored.
    pub fn scale(&mut self, gain: f32) {
        if gain.is_finite() && gain > 0.0 {
            for sample in &mut self.samples {
                *sample *= gain;
            }
        }
    }

    /// Scale the result so the peak is `target`. Silence stays silent.
    pub fn normalize(&mut self, target: f32) {
        let peak = self.peak();
        if peak > 0.0 && target.is_finite() && target > 0.0 {
            self.scale(target / peak);
        }
    }
}

/// Render a project through the live engine path.
///
/// `instruments` holds one optional instrument per channel. A channel without
/// an instrument uses the sine fallback. Install order is the vector order.
pub fn render_project(
    project: &Project,
    options: ExportOptions,
    instruments: Vec<(u32, Box<dyn Instrument>)>,
) -> Result<RenderedAudio, ProjectError> {
    render_project_with_progress(project, options, instruments, |_, _| {})
}

/// Render a project and report progress after every block. `done` and `total`
/// count rendered frames, including the latency trim and the tail.
pub fn render_project_with_progress(
    project: &Project,
    options: ExportOptions,
    instruments: Vec<(u32, Box<dyn Instrument>)>,
    mut progress: impl FnMut(usize, usize),
) -> Result<RenderedAudio, ProjectError> {
    let end_tick = if options.end_tick > 0 {
        options.end_tick
    } else {
        project_end_tick(project)
    };
    let mut options = options;
    options.end_tick = end_tick;
    options.validate()?;
    if end_tick <= options.start_tick {
        return Err(ProjectError::Encode(format!(
            "export range {}..{} is empty",
            options.start_tick, end_tick
        )));
    }

    let scheduler = PlaybackScheduler::new(options.sample_rate, project.tempo().clone())
        .map_err(|error| ProjectError::Encode(error.to_string()))?;
    let start_sample = scheduler.sample_at(options.start_tick);
    let end_sample = scheduler.sample_at(end_tick);
    let tail = options.sample_rate as u64 * options.tail_ms / 1_000;

    let config = DeviceConfig::new(options.sample_rate, options.channels, options.block_frames)
        .map_err(|error| ProjectError::Encode(error.to_string()))?;
    let mut lanes = LaneSet::new(config.channels, config.block_frames)
        .map_err(|error| ProjectError::Encode(error.to_string()))?;
    let mut lane = Lane::new("render", config.channels, config.block_frames)
        .map_err(|error| ProjectError::Encode(error.to_string()))?;
    lane.add(Constant::new(0.0))
        .map_err(|error| ProjectError::Encode(error.to_string()))?;
    lanes
        .add(lane)
        .map_err(|error| ProjectError::Encode(error.to_string()))?;
    let mut engine =
        Engine::new(config, lanes, 1).map_err(|error| ProjectError::Encode(error.to_string()))?;
    engine
        .set_channel_instruments_isolated(true)
        .map_err(|error| ProjectError::Encode(error.to_string()))?;
    for track in 0..project.tracks().len() {
        let mut sine = SineInstrument::new(config.sample_rate)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
        sine.set_gain(0.2);
        engine
            .set_channel_instrument(track, sine)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
    }
    for (channel, instrument) in crate::session::project_instruments(
        project,
        config.sample_rate,
        config.channels,
        config.block_frames,
    )? {
        engine
            .set_channel_instrument(channel as usize, instrument)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
    }
    for (channel, instrument) in instruments {
        engine
            .set_channel_instrument(channel as usize, instrument)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
    }
    engine
        .start_routing()
        .map_err(|error| ProjectError::Encode(error.to_string()))?;
    let latency = u64::from(engine.latency());
    let master = project.mixer().master;
    let master_gain = 10.0_f32.powf(master.gain_db / 20.0);
    let mut master_limiter = if master.limiter_enabled {
        let mut limiter = Limiter::new(config.sample_rate)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
        limiter
            .set_params(LimiterParams {
                threshold_db: master.limiter_ceiling_db,
                ceiling_db: master.limiter_ceiling_db,
                ..LimiterParams::default()
            })
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
        Some(limiter)
    } else {
        None
    };
    let master_latency = master_limiter
        .as_ref()
        .map_or(0, |limiter| u64::from(limiter.latency()));
    let target = end_sample
        .saturating_add(tail)
        .saturating_add(latency)
        .saturating_add(master_latency);

    schedule_audible(&mut engine, &scheduler, project, end_tick)?;
    let chains = crate::session::project_plugin_chains(
        project,
        config.sample_rate,
        config.channels,
        config.block_frames,
    )?;
    let (clips, mut tracks) = schedule_audio_clips(project, &scheduler, &options, chains)?;
    let any_solo = project.tracks().iter().any(|track| track.solo);
    let mut strip_block = AudioBlock::new(config.channels, config.block_frames)
        .map_err(|error| ProjectError::Encode(error.to_string()))?;
    let mut master_block = AudioBlock::new(config.channels, config.block_frames)
        .map_err(|error| ProjectError::Encode(error.to_string()))?;
    let mut aux_buses = (0..5)
        .map(|bus| {
            AuxBus::new(
                format!("aux {}", bus + 1),
                config.channels,
                config.block_frames,
            )
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| ProjectError::Encode(error.to_string()))?;

    let frames = usize::try_from(target)
        .map_err(|_| ProjectError::Encode("render is too long".to_string()))?;
    let mut planes: Vec<Vec<f32>> = vec![Vec::with_capacity(frames); config.channels];
    let mut block = AudioBlock::new(config.channels, config.block_frames)
        .map_err(|error| ProjectError::Encode(error.to_string()))?;
    let mut cursor = 0_u64;
    while cursor < target {
        block.clear();
        engine
            .render_next(&mut block)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
        mix_audio_clips(
            &clips,
            &mut tracks,
            any_solo,
            cursor.saturating_sub(latency),
            &mut block,
            &mut strip_block,
            &mut aux_buses,
            &engine,
        )?;
        if master.gain_db != 0.0 {
            for channel in 0..block.channels() {
                for sample in block.channel_mut(channel) {
                    *sample *= master_gain;
                }
            }
        }
        if let Some(limiter) = master_limiter.as_mut() {
            master_block
                .copy_from(&block)
                .map_err(|error| ProjectError::Encode(error.to_string()))?;
            let context = BlockContext::new(config.sample_rate, block.frames(), cursor);
            limiter
                .process(&context, Inputs::direct(&[&master_block]), &mut block)
                .map_err(|error| ProjectError::Encode(error.to_string()))?;
        }
        let take = usize::try_from((target - cursor).min(config.block_frames as u64))
            .unwrap_or(config.block_frames);
        for (channel, plane) in planes.iter_mut().enumerate() {
            plane.extend_from_slice(&block.channel(channel)[..take]);
        }
        cursor += take as u64;
        progress(
            usize::try_from(cursor.min(target)).unwrap_or(usize::MAX),
            frames,
        );
    }

    let from = usize::try_from(
        start_sample
            .saturating_add(latency)
            .saturating_add(master_latency),
    )
    .map_err(|_| ProjectError::Encode("range start is too large".to_string()))?;
    let to = usize::try_from(target)
        .map_err(|_| ProjectError::Encode("range end is too large".to_string()))?;
    let frames = to.saturating_sub(from);
    let mut samples = Vec::with_capacity(frames * config.channels);
    for plane in &planes {
        let available = plane.len().min(to);
        if available <= from {
            samples.extend(std::iter::repeat_n(0.0, frames));
        } else {
            samples.extend_from_slice(&plane[from..available]);
            samples.extend(std::iter::repeat_n(0.0, to - available));
        }
    }
    let mut rendered = RenderedAudio {
        sample_rate: config.sample_rate,
        channels: config.channels,
        frames,
        samples,
    };
    if options.normalize {
        rendered.normalize(0.99);
    }
    Ok(rendered)
}

/// Schedule every note on an audible track, with the track gain and pan.
///
/// The reference mixer applies track mute, solo, fader and pan before the
/// render. The engine has no per-channel fader yet, so the gain scales the
/// note velocity and the pan adds to the note pan. Mute and solo remove the
/// track from the schedule.
fn schedule_audible(
    engine: &mut Engine,
    scheduler: &PlaybackScheduler,
    project: &Project,
    end_tick: Tick,
) -> Result<(), ProjectError> {
    let any_solo = project.tracks().iter().any(|track| track.solo);
    let events = project
        .arrangement()
        .events(project.bank(), 0, end_tick)
        .map_err(|error| ProjectError::Encode(error.to_string()))?;
    for (index, event) in events.into_iter().enumerate() {
        let Some(track) = project.tracks().get(event.track as usize) else {
            continue;
        };
        if track.mute || (any_solo && !track.solo) {
            continue;
        }
        let on_sample = scheduler.sample_at(event.tick);
        let end = event.tick.saturating_add(event.length);
        let off_sample = scheduler.sample_at(end).max(on_sample + 1);
        let note = rustdaw_engine::NoteEvent {
            kind: rustdaw_engine::NoteEventKind::On,
            tick: event.tick,
            track: event.track,
            pattern: event.pattern,
            key: event.key,
            velocity: event.velocity,
            pan: event.pan,
            pitch: event.pitch,
            slide: event.slide,
            porta: event.porta,
            note_id: index as u64 + 1,
        };
        engine
            .schedule_note(on_sample, note)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
        engine
            .schedule_note(
                off_sample,
                rustdaw_engine::NoteEvent {
                    kind: rustdaw_engine::NoteEventKind::Off,
                    velocity: 0,
                    ..note
                },
            )
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
    }
    Ok(())
}

struct ExportClip {
    start_sample: u64,
    end_sample: u64,
    offset_frames: usize,
    gain: f32,
    track: usize,
    source: AudioClip,
}

struct ExportTrack {
    strip: ChannelStrip,
    block: AudioBlock,
    sends: Option<SendBank>,
}

/// Load every timeline audio clip at the export rate and build one strip for
/// each project track.
fn schedule_audio_clips(
    project: &Project,
    scheduler: &PlaybackScheduler,
    options: &ExportOptions,
    chains: Vec<(u32, rustdaw_mixer::InsertChain)>,
) -> Result<(Vec<ExportClip>, Vec<Option<ExportTrack>>), ProjectError> {
    let mut clips = Vec::with_capacity(project.audio_clips().len());
    for clip in project.audio_clips() {
        if clip.track as usize >= project.tracks().len() {
            return Err(ProjectError::Encode(format!(
                "audio clip {} uses unknown track {}",
                clip.id, clip.track
            )));
        }
        let source = AudioClip::load(&clip.path, options.sample_rate)?;
        let offset_frames = (clip.offset_frames as f64 * f64::from(options.sample_rate)
            / f64::from(project.sample_rate()))
        .round() as usize;
        if offset_frames >= source.frames() {
            return Err(ProjectError::Encode(format!(
                "audio clip {} offset is outside its source",
                clip.id
            )));
        }
        clips.push(ExportClip {
            start_sample: scheduler.sample_at(clip.start),
            end_sample: scheduler.sample_at(clip.end()),
            offset_frames,
            gain: clip.gain,
            track: clip.track as usize,
            source,
        });
    }
    let mut chains: std::collections::BTreeMap<u32, rustdaw_mixer::InsertChain> =
        chains.into_iter().collect();
    let mut tracks = Vec::with_capacity(project.tracks().len());
    for (index, track) in project.tracks().iter().enumerate() {
        let mut strip = match chains.remove(&(index as u32)) {
            Some(chain) => ChannelStrip::new_with_inserts(
                track.name.clone(),
                options.channels,
                options.block_frames,
                chain,
            ),
            None => ChannelStrip::new(track.name.clone(), options.channels, options.block_frames),
        }
        .map_err(|error| ProjectError::Encode(error.to_string()))?;
        strip
            .set_gain_db(track.gain_db)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
        strip
            .set_pan(f32::from(track.pan) / 64.0)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
        strip.set_mute(track.mute);
        strip.set_solo(track.solo);
        let block = AudioBlock::new(options.channels, options.block_frames)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
        let sends = project
            .mixer()
            .channels
            .iter()
            .find(|channel| channel.track == track.id)
            .map(|channel| {
                let mut bank = SendBank::new();
                for (bus, level) in channel.sends.iter().enumerate() {
                    bank.add(
                        Send::new(bus, *level, true)
                            .map_err(|error| ProjectError::Encode(error.to_string()))?,
                    )
                    .map_err(|error| ProjectError::Encode(error.to_string()))?;
                }
                Ok::<_, ProjectError>(bank)
            })
            .transpose()?;
        tracks.push(Some(ExportTrack {
            strip,
            block,
            sends,
        }));
    }
    Ok((clips, tracks))
}

/// Mix timeline clips into per-track blocks, run each channel strip and add
/// the dry result and its aux returns to the rendered master block.
#[allow(clippy::too_many_arguments)]
fn mix_audio_clips(
    clips: &[ExportClip],
    tracks: &mut [Option<ExportTrack>],
    any_solo: bool,
    start_sample: u64,
    output: &mut AudioBlock,
    strip_block: &mut AudioBlock,
    aux_buses: &mut [AuxBus],
    engine: &Engine,
) -> Result<(), ProjectError> {
    let channels = output.channels();
    let frames = output.frames();
    for bus in aux_buses.iter_mut() {
        bus.clear();
    }
    for (index, track) in tracks.iter_mut().enumerate() {
        let Some(track) = track else {
            continue;
        };
        track.block.clear();
        if let Some(pattern) = engine.channel_block(index) {
            track
                .block
                .copy_from(pattern)
                .map_err(|error| ProjectError::Encode(error.to_string()))?;
        }
    }
    for frame in 0..frames {
        let sample = start_sample + frame as u64;
        for clip in clips {
            if sample < clip.start_sample || sample >= clip.end_sample {
                continue;
            }
            let Some(track) = tracks.get_mut(clip.track).and_then(Option::as_mut) else {
                continue;
            };
            let position = clip.offset_frames + (sample - clip.start_sample) as usize;
            if position >= clip.source.frames() {
                continue;
            }
            for channel in 0..channels {
                track.block.channel_mut(channel)[frame] +=
                    clip.source.channel_sample(channel, channels, position) * clip.gain;
            }
        }
    }
    let context = BlockContext::new(engine.config().sample_rate, frames, start_sample);
    for track in tracks.iter_mut().flatten() {
        track.strip.set_any_solo(any_solo);
        strip_block.clear();
        let source = [&track.block];
        track
            .strip
            .process(&context, Inputs::direct(&source), strip_block)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
        output
            .add_from(strip_block)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
        if let Some(bank) = track.sends.as_ref() {
            bank.route(&track.block, strip_block, aux_buses)
                .map_err(|error| ProjectError::Encode(error.to_string()))?;
        }
    }
    for bus in aux_buses.iter() {
        bus.render(output)
            .map_err(|error| ProjectError::Encode(error.to_string()))?;
    }
    Ok(())
}

/// Last clip end, or one bar when the arrangement is empty.
pub fn project_end_tick(project: &Project) -> Tick {
    project
        .arrangement()
        .clips()
        .iter()
        .map(|clip| clip.end())
        .chain(project.audio_clips().iter().map(|clip| clip.end()))
        .max()
        .unwrap_or_else(|| project.time_signature().bar_ticks_at(0))
        .max(1)
}

/// WAV sample format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WavDepth {
    /// Signed 16-bit PCM.
    Int16,
    /// Signed 24-bit PCM.
    Int24,
    /// IEEE 32-bit float.
    Float32,
}

impl WavDepth {
    const fn bits(self) -> u16 {
        match self {
            Self::Int16 => 16,
            Self::Int24 => 24,
            Self::Float32 => 32,
        }
    }

    const fn format(self) -> SampleFormat {
        match self {
            Self::Float32 => SampleFormat::Float,
            Self::Int16 | Self::Int24 => SampleFormat::Int,
        }
    }
}

/// Render every track alone through its channel strip, then the full master.
/// Each track render mutes the other tracks and clears solos, so only that
/// track, its inserts and the master processing reach the file.
pub fn render_stems(
    project: &Project,
    options: ExportOptions,
) -> Result<Vec<RenderedStem>, ProjectError> {
    render_stems_with_progress(project, options, |_, _| {})
}

/// Render stems and report `(finished, total)` after each file.
pub fn render_stems_with_progress(
    project: &Project,
    options: ExportOptions,
    mut progress: impl FnMut(usize, usize),
) -> Result<Vec<RenderedStem>, ProjectError> {
    let tracks: Vec<(usize, u32, String)> = project
        .tracks()
        .iter()
        .enumerate()
        .map(|(index, track)| (index, track.id, track.name.clone()))
        .collect();
    let total = tracks.len() + 1;
    let mut stems = Vec::with_capacity(total);
    for (target, id, name) in &tracks {
        let mut solo = project.clone();
        for (index, track) in solo.tracks_mut().iter_mut().enumerate() {
            track.mute = index != *target;
            track.solo = false;
        }
        let audio = render_project(&solo, options, Vec::new())?;
        stems.push(RenderedStem {
            name: name.clone(),
            track: *id,
            audio,
        });
        progress(stems.len(), total);
    }
    stems.push(RenderedStem {
        name: "Master".to_string(),
        track: 0,
        audio: render_project(project, options, Vec::new())?,
    });
    progress(total, total);
    Ok(stems)
}

/// Write a rendered result as a WAV file.
pub fn write_wav(
    path: impl AsRef<Path>,
    audio: &RenderedAudio,
    depth: WavDepth,
) -> Result<(), ProjectError> {
    let spec = WavSpec {
        channels: audio.channels as u16,
        sample_rate: audio.sample_rate,
        bits_per_sample: depth.bits(),
        sample_format: depth.format(),
    };
    let mut writer =
        WavWriter::create(path, spec).map_err(|error| ProjectError::Encode(error.to_string()))?;
    for frame in 0..audio.frames {
        for channel in 0..audio.channels {
            let sample = audio.samples[channel * audio.frames + frame].clamp(-1.0, 1.0);
            match depth {
                WavDepth::Int16 => writer
                    .write_sample((sample * 32_767.0).round() as i16)
                    .map_err(|error| ProjectError::Encode(error.to_string()))?,
                WavDepth::Int24 => writer
                    .write_sample((sample * 8_388_607.0).round() as i32)
                    .map_err(|error| ProjectError::Encode(error.to_string()))?,
                WavDepth::Float32 => writer
                    .write_sample(sample)
                    .map_err(|error| ProjectError::Encode(error.to_string()))?,
            }
        }
    }
    writer
        .finalize()
        .map_err(|error| ProjectError::Encode(error.to_string()))
}

/// Default MP3 bitrate in kbps.
pub const DEFAULT_MP3_BITRATE: u32 = 192;

/// Write a rendered result as an MP3 file.
///
/// The encoder accepts 32, 44.1 and 48 kHz. Other rates are refused before
/// the encoder starts. Channels are limited to mono or stereo.
pub fn write_mp3(
    path: impl AsRef<Path>,
    audio: &RenderedAudio,
    bitrate_kbps: u32,
) -> Result<(), ProjectError> {
    if audio.channels != 1 && audio.channels != 2 {
        return Err(ProjectError::Encode(format!(
            "MP3 needs mono or stereo, got {} channels",
            audio.channels
        )));
    }
    let config = Mp3EncoderConfig::new()
        .sample_rate(audio.sample_rate)
        .bitrate(bitrate_kbps)
        .channels(audio.channels as u8)
        .stereo_mode(if audio.channels == 1 {
            StereoMode::Mono
        } else {
            StereoMode::Stereo
        });
    config
        .validate()
        .map_err(|error| ProjectError::Encode(format!("MP3 config: {error:?}")))?;
    let pcm: Vec<i16> = audio
        .interleaved()
        .into_iter()
        .map(|sample| (sample.clamp(-1.0, 1.0) * 32_767.0).round() as i16)
        .collect();
    let bytes = encode_pcm_to_mp3(config, &pcm)
        .map_err(|error| ProjectError::Encode(format!("MP3 encode: {error:?}")))?;
    std::fs::write(path, bytes).map_err(|error| ProjectError::Io(error.to_string()))
}

/// Write a rendered result as a 16-bit FLAC file.
pub fn write_flac(path: impl AsRef<Path>, audio: &RenderedAudio) -> Result<(), ProjectError> {
    let mut samples = Vec::with_capacity(audio.samples.len());
    for frame in 0..audio.frames {
        for channel in 0..audio.channels {
            let sample = audio.samples[channel * audio.frames + frame].clamp(-1.0, 1.0);
            samples.push((sample * 32_767.0).round() as i32);
        }
    }
    let config = flacenc::config::Encoder::default()
        .into_verified()
        .map_err(|error| ProjectError::Encode(format!("FLAC config: {error:?}")))?;
    let source = flacenc::source::MemSource::from_samples(
        &samples,
        audio.channels,
        16,
        audio.sample_rate as usize,
    );
    let stream = flacenc::encode_with_fixed_block_size(&config, source, config.block_size)
        .map_err(|error| ProjectError::Encode(format!("FLAC encode: {error:?}")))?;
    let mut sink = flacenc::bitsink::ByteSink::new();
    stream
        .write(&mut sink)
        .map_err(|error| ProjectError::Encode(format!("FLAC stream: {error:?}")))?;
    std::fs::write(path, sink.as_slice()).map_err(|error| ProjectError::Io(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustdaw_sequencer::note::Note;
    use rustdaw_sequencer::pattern::Clip;
    use rustdaw_sequencer::BAR_TICKS;

    fn project() -> Project {
        let mut project = Project::new("render", 120.0).unwrap();
        project.bank_mut().create("clip", 1).unwrap();
        project
            .bank_mut()
            .get_mut(1)
            .unwrap()
            .notes
            .add(Note::new(69, 48, 48).unwrap())
            .unwrap();
        project
            .arrangement_mut()
            .add_clip(Clip::new(1, 0, 0, BAR_TICKS, 0).unwrap())
            .unwrap();
        project
    }

    fn temp_path(extension: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "rustdaw-export-{}-{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            extension
        ))
    }

    fn three_track_project() -> Project {
        let mut project = Project::new("stems", 120.0).unwrap();
        project.track_mut(0).unwrap().name = "Drums".to_string();
        project.add_track("Bass").unwrap();
        project.add_track("Lead").unwrap();
        assert_eq!(project.tracks().len(), 3);
        project.bank_mut().create("all", 1).unwrap();
        let pattern = project.bank_mut().get_mut(1).unwrap();
        for (index, key) in [60_u8, 64, 67].into_iter().enumerate() {
            let mut note = Note::new(key, 0, 48).unwrap();
            note.track = Some(index as u32);
            pattern.notes.add(note).unwrap();
        }
        project
            .arrangement_mut()
            .add_clip(Clip::new(1, 0, 0, 96, 0).unwrap())
            .unwrap();
        for (index, gain) in [0.0_f32, -12.0, -24.0].into_iter().enumerate() {
            project.track_mut(index).unwrap().gain_db = gain;
        }
        project
    }

    #[test]
    fn stems_render_each_track_and_the_master() {
        let project = three_track_project();
        let options = ExportOptions {
            channels: 2,
            end_tick: 96,
            ..ExportOptions::default()
        };
        let mut progress = Vec::new();
        let stems = render_stems_with_progress(&project, options, |done, total| {
            progress.push((done, total));
        })
        .unwrap();
        assert_eq!(stems.len(), 4);
        assert_eq!(
            stems
                .iter()
                .map(|stem| stem.name.as_str())
                .collect::<Vec<_>>(),
            ["Drums", "Bass", "Lead", "Master"]
        );
        assert_eq!(progress.first().copied(), Some((1, 4)));
        assert_eq!(progress.last().copied(), Some((4, 4)));
        for stem in &stems {
            assert!(stem.audio.peak() > 1e-4, "{} is silent", stem.name);
            assert_eq!(stem.audio.channels, 2);
        }
        assert!(stems[0].audio.peak() > stems[1].audio.peak());
        assert!(stems[1].audio.peak() > stems[2].audio.peak());
        assert!(stems[3].audio.peak() > 1e-4);
    }

    #[test]
    fn stem_files_are_named_and_non_empty() {
        let project = three_track_project();
        let options = ExportOptions {
            channels: 1,
            end_tick: 96,
            ..ExportOptions::default()
        };
        let stems = render_stems(&project, options).unwrap();
        let directory = std::env::temp_dir().join(format!(
            "rustdaw-stems-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        for stem in &stems {
            let path = directory.join(format!("{}.wav", stem.name));
            write_wav(&path, &stem.audio, WavDepth::Int24).unwrap();
            assert!(path.is_file());
            assert!(std::fs::metadata(&path).unwrap().len() > 44);
        }
        assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 4);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn track_sends_are_in_the_offline_render() {
        let project = project();
        let options = ExportOptions {
            channels: 2,
            end_tick: 96,
            ..ExportOptions::default()
        };
        let dry = render_project(&project, options, Vec::new()).unwrap();
        let mut wet = project.clone();
        let mixer = wet.mixer_mut();
        if let Some(channel) = mixer.channels.iter_mut().find(|channel| channel.track == 1) {
            channel.sends[0] = 0.5;
        } else {
            mixer.channels.push(crate::MixerChannelData {
                track: 1,
                sends: [0.5, 0.0, 0.0, 0.0, 0.0],
            });
        }
        let sent = render_project(&wet, options, Vec::new()).unwrap();
        assert!(dry.peak() > 1e-4);
        assert!(
            sent.peak() > dry.peak() * 1.2,
            "send did not add the aux return: {} vs {}",
            sent.peak(),
            dry.peak()
        );
    }

    #[test]
    fn master_gain_is_in_the_offline_render() {
        let project = project();
        let options = ExportOptions {
            channels: 1,
            end_tick: 96,
            ..ExportOptions::default()
        };
        let loud = render_project(&project, options, Vec::new()).unwrap();
        let mut quiet = project.clone();
        quiet.mixer_mut().master.gain_db = -6.0;
        let soft = render_project(&quiet, options, Vec::new()).unwrap();
        assert!(loud.peak() > 0.1);
        assert!(soft.peak() < loud.peak() * 0.55);
    }

    #[test]
    fn a_project_renders_its_clip() {
        let project = project();
        let options = ExportOptions {
            channels: 1,
            end_tick: 96,
            ..ExportOptions::default()
        };
        let audio = render_project(&project, options, Vec::new()).unwrap();
        assert_eq!(audio.sample_rate, 48_000);
        assert_eq!(audio.channels, 1);
        assert_eq!(audio.frames, 24_000);
        assert!((audio.seconds() - 0.5).abs() < 1e-9);
        assert!(audio.peak() > 0.1);
        assert!(audio.samples.iter().all(|sample| sample.is_finite()));
        assert!(ExportOptions::default().validate().is_ok());
    }

    #[test]
    fn timeline_audio_clips_are_in_the_render() {
        let path = temp_path("wav");
        let audio = RenderedAudio {
            sample_rate: 48_000,
            channels: 1,
            frames: 12_000,
            samples: vec![0.5; 12_000],
        };
        write_wav(&path, &audio, WavDepth::Float32).unwrap();
        let mut project = Project::new("audio", 120.0).unwrap();
        project.add_audio_clip(0, 0, &path).unwrap();

        let rendered = render_project(
            &project,
            ExportOptions {
                channels: 1,
                ..ExportOptions::default()
            },
            Vec::new(),
        )
        .unwrap();
        assert!(rendered.frames >= 12_000);
        assert!((rendered.channel(0)[0] - 0.5).abs() < 1e-3);
        assert!((rendered.peak() - 0.5).abs() < 1e-3);

        project.track_mut(0).unwrap().mute = true;
        let muted = render_project(
            &project,
            ExportOptions {
                channels: 1,
                ..ExportOptions::default()
            },
            Vec::new(),
        )
        .unwrap();
        assert_eq!(muted.peak(), 0.0);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn mute_solo_and_gain_reach_the_render() {
        let mut project = project();
        let full = render_project(
            &project,
            ExportOptions {
                channels: 1,
                end_tick: 96,
                ..ExportOptions::default()
            },
            Vec::new(),
        )
        .unwrap()
        .peak();
        project.track_mut(0).unwrap().mute = true;
        let muted = render_project(
            &project,
            ExportOptions {
                channels: 1,
                end_tick: 96,
                ..ExportOptions::default()
            },
            Vec::new(),
        )
        .unwrap()
        .peak();
        assert_eq!(muted, 0.0);
        let track = project.track_mut(0).unwrap();
        track.mute = false;
        track.solo = true;
        track.gain_db = -6.0;
        let quiet = render_project(
            &project,
            ExportOptions {
                channels: 1,
                end_tick: 96,
                ..ExportOptions::default()
            },
            Vec::new(),
        )
        .unwrap()
        .peak();
        assert!(quiet > 0.0);
        assert!(quiet < full);
    }

    #[test]
    fn a_render_range_and_normalize_are_honoured() {
        let project = project();
        let options = ExportOptions {
            channels: 1,
            start_tick: 48,
            end_tick: 96,
            normalize: true,
            ..ExportOptions::default()
        };
        let audio = render_project(&project, options, Vec::new()).unwrap();
        assert_eq!(audio.frames, 12_000);
        assert!((audio.peak() - 0.99).abs() < 1e-5);
        assert!(ExportOptions {
            start_tick: 96,
            end_tick: 96,
            ..options
        }
        .validate()
        .is_err());
    }

    #[test]
    fn progress_reports_every_block_and_reaches_the_end() {
        let project = project();
        let options = ExportOptions {
            channels: 1,
            end_tick: 96,
            ..ExportOptions::default()
        };
        let mut seen = Vec::new();
        let audio = render_project_with_progress(&project, options, Vec::new(), |done, total| {
            seen.push((done, total));
        })
        .unwrap();
        assert!(!seen.is_empty());
        let (done, total) = *seen.last().unwrap();
        assert_eq!(done, total);
        assert!(done >= audio.frames, "progress stopped before the render");
        assert!(seen.windows(2).all(|pair| pair[0].0 <= pair[1].0));
    }

    #[test]
    fn a_hosted_insert_is_in_the_offline_render() {
        let path = std::path::PathBuf::from(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
        );
        if !path.is_dir() {
            eprintln!("Surge XT Effects is not installed; skipping");
            return;
        }
        let mut project = project();
        project
            .add_plugin(crate::PluginReferenceData {
                id: 1,
                name: "Surge XT Effects".to_string(),
                kind: "vst3".to_string(),
                path: path.display().to_string(),
                track: Some(1),
                insert: Some(0),
                state: Vec::new(),
            })
            .unwrap();
        let audio = render_project(
            &project,
            ExportOptions {
                channels: 2,
                end_tick: 96,
                ..ExportOptions::default()
            },
            Vec::new(),
        )
        .unwrap();
        assert!(audio.peak() > 1e-4, "effect chain rendered silence");
    }

    #[test]
    fn wav_round_trips_through_hound() {
        let project = project();
        let audio = render_project(
            &project,
            ExportOptions {
                channels: 2,
                end_tick: 96,
                ..ExportOptions::default()
            },
            Vec::new(),
        )
        .unwrap();
        let path = temp_path("wav");
        write_wav(&path, &audio, WavDepth::Int16).unwrap();
        let reader = hound::WavReader::open(&path).unwrap();
        let spec = reader.spec();
        assert_eq!(spec.channels, 2);
        assert_eq!(spec.sample_rate, 48_000);
        assert_eq!(spec.bits_per_sample, 16);
        assert_eq!(reader.len() as usize, audio.frames * 2);
        std::fs::remove_file(path).unwrap();

        let path = temp_path("wav");
        write_wav(&path, &audio, WavDepth::Float32).unwrap();
        let reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.spec().sample_format, hound::SampleFormat::Float);
        std::fs::remove_file(path).unwrap();

        let path = temp_path("wav");
        write_wav(&path, &audio, WavDepth::Int24).unwrap();
        let reader = hound::WavReader::open(&path).unwrap();
        assert_eq!(reader.spec().bits_per_sample, 24);
        assert_eq!(reader.len() as usize, audio.frames * 2);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn flac_round_trips_through_claxon() {
        let project = project();
        let audio = render_project(
            &project,
            ExportOptions {
                channels: 1,
                end_tick: 96,
                ..ExportOptions::default()
            },
            Vec::new(),
        )
        .unwrap();
        let path = temp_path("flac");
        write_flac(&path, &audio).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..4], b"fLaC");
        let mut reader = claxon::FlacReader::open(&path).unwrap();
        assert_eq!(reader.streaminfo().sample_rate, 48_000);
        assert_eq!(reader.streaminfo().channels, 1);
        let decoded: Vec<i32> = reader.samples().map(Result::unwrap).collect();
        assert_eq!(decoded.len(), audio.frames);
        assert!(decoded.iter().any(|sample| *sample != 0));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn mp3_round_trips_through_symphonia() {
        use symphonia::core::audio::SampleBuffer;
        use symphonia::core::codecs::DecoderOptions;
        use symphonia::core::formats::FormatOptions;
        use symphonia::core::io::MediaSourceStream;
        use symphonia::core::meta::MetadataOptions;
        use symphonia::core::probe::Hint;

        let project = project();
        let audio = render_project(
            &project,
            ExportOptions {
                channels: 1,
                end_tick: 96,
                ..ExportOptions::default()
            },
            Vec::new(),
        )
        .unwrap();
        let path = temp_path("mp3");
        write_mp3(&path, &audio, 128).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert!(bytes.len() > 1_000);
        assert_eq!(bytes[0], 0xff);
        assert_eq!(bytes[1] & 0xe0, 0xe0);

        let file = std::fs::File::open(&path).unwrap();
        let source = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        hint.with_extension("mp3");
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                source,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .unwrap();
        let mut format = probed.format;
        let track = format.default_track().unwrap();
        let track_id = track.id;
        let mut decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .unwrap();
        let mut frames = 0_usize;
        let mut peak = 0.0_f32;
        loop {
            let packet = match format.next_packet() {
                Ok(packet) => packet,
                Err(symphonia::core::errors::Error::IoError(error))
                    if error.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    break
                }
                Err(error) => panic!("MP3 read failed: {error}"),
            };
            if packet.track_id() != track_id {
                continue;
            }
            match decoder.decode(&packet) {
                Ok(decoded) => {
                    frames += decoded.frames();
                    let spec = *decoded.spec();
                    let mut buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
                    buffer.copy_interleaved_ref(decoded);
                    peak = buffer
                        .samples()
                        .iter()
                        .fold(peak, |peak, sample| peak.max(sample.abs()));
                }
                Err(symphonia::core::errors::Error::DecodeError(_)) => continue,
                Err(error) => panic!("MP3 decode failed: {error}"),
            }
        }
        assert!(frames > 10_000, "decoded {frames} frames");
        assert!(peak > 0.05, "decoded peak {peak}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn mp3_refuses_a_bad_channel_count_and_rate() {
        let mut audio = RenderedAudio {
            sample_rate: 48_000,
            channels: 6,
            frames: 1,
            samples: vec![0.0; 6],
        };
        assert!(write_mp3(temp_path("mp3"), &audio, 128).is_err());
        audio.channels = 3;
        assert!(write_mp3(temp_path("mp3"), &audio, 128).is_err());
        audio.channels = 2;
        audio.sample_rate = 96_000;
        audio.samples = vec![0.0; 2];
        assert!(write_mp3(temp_path("mp3"), &audio, 128).is_err());
    }

    #[test]
    fn an_empty_project_still_renders_one_bar_of_silence() {
        let project = Project::new("empty", 120.0).unwrap();
        assert_eq!(
            project_end_tick(&project),
            project.time_signature().bar_ticks_at(0)
        );
        let audio = render_project(
            &project,
            ExportOptions {
                channels: 1,
                ..ExportOptions::default()
            },
            Vec::new(),
        )
        .unwrap();
        assert_eq!(audio.frames, 96_000);
        assert_eq!(audio.peak(), 0.0);
    }
}
