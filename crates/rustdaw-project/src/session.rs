//! Live playback session: engine, transport, loop re-arm and metronome.
//!
//! The session owns the engine and renders from the CPAL callback. A
//! `SessionHandle` sends play and stop with atomics, so the audio thread never
//! locks. The session schedules one loop pass ahead. When the transport wraps,
//! the next pass is already in the engine queue, so its notes restart at the
//! loop boundary without a gap.
//!
//! The click is mixed after the engine block and delayed by the engine
//! latency, so it stays with the instrument output. Play/stop gates the
//! engine: a stopped session clears the block, and a new play seeks back to
//! the launch tick and rebuilds the note schedule.
//!
//! See `docs/re-notes/11-transport-project.md` sections 1, 3 and 4.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use rustdaw_effects::{Limiter, LimiterParams};
use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, Engine, Instrument, NoteEvent, NoteEventKind, SineInstrument};
use rustdaw_mixer::{AuxBus, ChannelStrip, InsertChain, InsertEffect, Send, SendBank};
use rustdaw_playlist::automation::AutomationClip;
use rustdaw_playlist::{Marker, Region, TimeSigMap};
use rustdaw_plugins::{ClapProcessor, Vst3Instance, Vst3Instrument};
use rustdaw_record::{BitDepth, RecordFormat, RecordOptions, Recorder, Take};
use rustdaw_sequencer::note::Note;
use rustdaw_sequencer::pattern::{Arrangement, PatternBank};
use rustdaw_sequencer::record::MidiRecorder;
use rustdaw_sequencer::tempo::TempoMap;
use rustdaw_sequencer::{Tick, BAR_TICKS};

use crate::audio_clip::AudioClip;
use crate::metronome::ClickVoice;
use crate::midi_input::{LiveMidiEvent, LiveMidiKind};
use crate::project::{PluginReferenceData, Project};
use crate::transport::{Transport, TransportBlock};
use crate::ProjectError;

const STATE_STOPPED: u8 = 0;
const STATE_PLAYING: u8 = 1;
const STATE_RECORDING: u8 = 2;
const STATE_PAUSED: u8 = 3;

/// Which timeline the live session plays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackMode {
    /// The arrangement clips.
    Song,
    /// A selected pattern, tiled four times from tick zero.
    Pattern(u32),
}

/// Lock-free control for a session that runs on the audio thread.
#[derive(Clone, Debug)]
pub struct SessionHandle {
    state: Arc<AtomicU8>,
    stop_epoch: Arc<AtomicU64>,
}

impl SessionHandle {
    /// Ask the session to play.
    pub fn play(&self) {
        self.state.store(STATE_PLAYING, Ordering::Release);
    }

    /// Ask the session to play and record a take.
    pub fn record(&self) {
        self.state.store(STATE_RECORDING, Ordering::Release);
    }

    /// True when the last request was record.
    pub fn is_recording(&self) -> bool {
        self.state.load(Ordering::Acquire) == STATE_RECORDING
    }

    /// Ask the session to stop at its launch tick.
    pub fn stop(&self) {
        self.stop_epoch.fetch_add(1, Ordering::AcqRel);
        self.state.store(STATE_STOPPED, Ordering::Release);
    }

    /// Ask the session to hold the playhead where it is.
    pub fn pause(&self) {
        self.state.store(STATE_PAUSED, Ordering::Release);
    }

    /// True when the last request was pause.
    pub fn is_paused(&self) -> bool {
        self.state.load(Ordering::Acquire) == STATE_PAUSED
    }

    /// True when the last request was play.
    pub fn is_playing(&self) -> bool {
        self.state.load(Ordering::Acquire) == STATE_PLAYING
    }
}

/// One note copied from the arrangement before the callback starts.
#[derive(Clone, Copy, Debug)]
struct SessionNote {
    tick: Tick,
    length: Tick,
    track: u32,
    pattern: u32,
    key: u8,
    velocity: u8,
    pan: i8,
    pitch: f32,
    slide: bool,
    porta: bool,
}

/// One event in a captured live MIDI take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordedMidiEvent {
    /// Pattern tick when the event reached the session.
    pub tick: Tick,
    /// MIDI channel, 0..=15.
    pub channel: u8,
    /// Message kind.
    pub kind: LiveMidiKind,
    /// First data byte.
    pub data1: u8,
    /// Second data byte.
    pub data2: u8,
}

/// A MIDI take captured from the live input.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LiveMidiTake {
    /// Events in arrival order.
    pub events: Vec<RecordedMidiEvent>,
}

/// One MIDI event waiting for its block.
#[derive(Clone, Copy, Debug)]
struct RecordEvent {
    at: u64,
    off: bool,
    tick: Tick,
    key: u8,
    velocity: u8,
}

/// One audio clip placed on the playlist timeline.
#[derive(Clone, Debug)]
pub struct TimelineAudioClip {
    /// Stable clip id inside this session.
    pub id: u64,
    /// Arrangement track that owns the clip.
    pub track: u32,
    /// First timeline tick.
    pub start_tick: Tick,
    /// Clip length on the timeline.
    pub length_tick: Tick,
    /// Source frame offset when playback starts.
    pub offset_frames: usize,
    /// Linear gain.
    pub gain: f32,
    /// Decoded samples at the device rate.
    pub source: Arc<AudioClip>,
    /// Source file, for project save and reload.
    pub path: PathBuf,
}

/// Decoded samples and timeline geometry for one new audio clip.
#[derive(Clone, Debug)]
pub struct TimelineClipSpec {
    /// Source file, for save and reload.
    pub path: PathBuf,
    /// Decoded samples at the device rate.
    pub source: Arc<AudioClip>,
    /// Clip length on the timeline.
    pub length_tick: Tick,
    /// First source frame shown.
    pub offset_frames: usize,
    /// Linear gain.
    pub gain: f32,
}

/// Fader, pan, mute and solo for one arrangement track.
///
/// The session applies these settings through a real mixer `ChannelStrip`
/// before the clip reaches the master. A track without settings stays at
/// unity, center and audible.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackStripSettings {
    /// Post-fader gain in dB, -96..=12.
    pub gain_db: f32,
    /// Pan, -64..=64.
    pub pan: i8,
    /// Mute flag.
    pub mute: bool,
    /// Solo flag.
    pub solo: bool,
}

impl Default for TrackStripSettings {
    fn default() -> Self {
        Self {
            gain_db: 0.0,
            pan: 0,
            mute: false,
            solo: false,
        }
    }
}

impl TrackStripSettings {
    fn apply(&self, strip: &mut ChannelStrip) -> Result<(), ProjectError> {
        strip
            .set_gain_db(self.gain_db)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        strip
            .set_pan(f32::from(self.pan) / 64.0)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        strip.set_mute(self.mute);
        strip.set_solo(self.solo);
        Ok(())
    }
}

/// One engine, transport and metronome for live playback.
pub struct PlaybackSession {
    /// Native editor for the live insert. Declared first so the view drops
    /// before the plugin instance that owns it.
    #[cfg(windows)]
    editor_window: Option<rustdaw_plugins::Vst3EditorWindow>,
    engine: Engine,
    transport: Transport,
    click: ClickVoice,
    notes: Vec<SessionNote>,
    arrangement: Arrangement,
    mode: PlaybackMode,
    audio: Recorder,
    midi: MidiRecorder,
    record_events: Vec<RecordEvent>,
    recording: bool,
    state: Arc<AtomicU8>,
    stop_epoch: Arc<AtomicU64>,
    seen_stop: u64,
    running: bool,
    pass: u64,
    next_note_id: u64,
    end_tick: Tick,
    latency: u64,
    midi_events: Receiver<LiveMidiEvent>,
    midi_sender: Sender<LiveMidiEvent>,
    live_notes: [Option<u64>; 128],
    live_note_channel: [u8; 128],
    live_track: u32,
    live_events: Vec<RecordedMidiEvent>,
    live_takes: Vec<LiveMidiTake>,
    audio_clips: Vec<TimelineAudioClip>,
    markers: Vec<Marker>,
    regions: Vec<Region>,
    track_ids: Vec<u32>,
    automations: Vec<AutomationClip>,
    automation_bases: Vec<Option<(f32, f32)>>,
    next_audio_clip_id: u64,
    channel_strips: Vec<Option<ChannelStrip>>,
    track_blocks: Vec<Option<AudioBlock>>,
    track_meters: Vec<(f32, f32)>,
    master_meter: (f32, f32),
    master_gain_db: f32,
    strip_block: AudioBlock,
    strip_chains: BTreeMap<u32, InsertChain>,
    loaded_plugins: usize,
    send_banks: Vec<Option<SendBank>>,
    send_levels: Vec<[f32; 5]>,
    aux_buses: Vec<AuxBus>,
    aux_meters: Vec<(f32, f32)>,
    master_limiter: Limiter,
    scope: [f32; 256],
    limiter_enabled: bool,
    limiter_ceiling_db: f32,
    limiter_block: AudioBlock,
    swap_fade_remaining: usize,
    swap_fade_total: usize,
}

impl PlaybackSession {
    /// Build a stopped session with no hosted plugins. Every arrangement track
    /// gets a sine instrument, so pattern notes are audible. Routing starts
    /// before the device opens.
    pub fn new(
        engine: Engine,
        bank: PatternBank,
        arrangement: Arrangement,
        tempo: TempoMap,
    ) -> Result<Self, ProjectError> {
        Self::new_with_plugin_chains(engine, bank, arrangement, tempo, Vec::new())
    }

    /// Build a stopped session with one plugin chain per channel strip. The
    /// engine renders each instrument into an isolated channel block, and the
    /// strip processes that block and the timeline clips together.
    pub fn new_with_plugin_chains(
        mut engine: Engine,
        bank: PatternBank,
        arrangement: Arrangement,
        tempo: TempoMap,
        strip_chains: Vec<(u32, InsertChain)>,
    ) -> Result<Self, ProjectError> {
        let config = engine.config();
        let bpm = tempo
            .points()
            .first()
            .map(|point| point.bpm)
            .unwrap_or(120.0);
        let mut transport = Transport::new(config.sample_rate, bpm)?;
        transport.set_tempo_map(tempo);
        transport.set_time_signature_map(TimeSigMap::default());
        let end_tick = arrangement
            .clips()
            .iter()
            .map(|clip| clip.end())
            .max()
            .unwrap_or(4 * BAR_TICKS)
            .max(1);
        let notes: Vec<SessionNote> = arrangement
            .events(&bank, 0, end_tick)
            .map_err(|error| ProjectError::Transport(error.to_string()))?
            .into_iter()
            .map(|event| SessionNote {
                tick: event.tick,
                length: event.length,
                track: event.track,
                pattern: event.pattern,
                key: event.key,
                velocity: event.velocity,
                pan: event.pan,
                pitch: event.pitch,
                slide: event.slide,
                porta: event.porta,
            })
            .collect();
        let loaded_plugins = strip_chains.iter().map(|(_, chain)| chain.len()).sum();
        let track_count = arrangement.track_count;
        engine
            .set_channel_instruments_isolated(true)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        for track in 0..track_count.min(128) {
            if engine.has_channel_instrument(track as usize) {
                continue;
            }
            let mut sine = SineInstrument::new(config.sample_rate)
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
            sine.set_gain(0.2);
            engine
                .set_channel_instrument(track as usize, sine)
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
        }
        engine
            .start_routing()
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        engine.reserve_notes(notes.len().saturating_mul(2).saturating_add(64));
        let latency = u64::from(engine.latency());
        let click = ClickVoice::new(config.sample_rate)?;
        let format = RecordFormat::new(config.channels, config.sample_rate, BitDepth::F32)
            .map_err(|error| ProjectError::Record(error.to_string()))?;
        let options = RecordOptions {
            bit_depth: BitDepth::F32,
            ..RecordOptions::default()
        };
        let mut audio = Recorder::new(format, options);
        audio
            .arm(0, "Session")
            .map_err(|error| ProjectError::Record(error.to_string()))?;
        let (midi_sender, midi_events) = crossbeam_channel::bounded(1_024);
        let strip_block = AudioBlock::new(config.channels, config.block_frames)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        let limiter_block = AudioBlock::new(config.channels, config.block_frames)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        let master_limiter = Limiter::new(config.sample_rate)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        let mut aux_buses = Vec::with_capacity(5);
        for bus in 0..5 {
            aux_buses.push(
                AuxBus::new(
                    format!("aux {}", bus + 1),
                    config.channels,
                    config.block_frames,
                )
                .map_err(|error| ProjectError::Transport(error.to_string()))?,
            );
        }
        let mut session = Self {
            #[cfg(windows)]
            editor_window: None,
            engine,
            transport,
            click,
            notes,
            arrangement: arrangement.clone(),
            mode: PlaybackMode::Song,
            audio,
            midi: MidiRecorder::new(),
            record_events: Vec::new(),
            recording: false,
            state: Arc::new(AtomicU8::new(STATE_STOPPED)),
            stop_epoch: Arc::new(AtomicU64::new(0)),
            seen_stop: 0,
            running: false,
            pass: 0,
            next_note_id: 1,
            end_tick,
            latency,
            midi_events,
            midi_sender,
            live_notes: [None; 128],
            live_note_channel: [0; 128],
            live_track: 0,
            live_events: Vec::new(),
            live_takes: Vec::new(),
            audio_clips: Vec::new(),
            markers: Vec::new(),
            regions: Vec::new(),
            track_ids: Vec::new(),
            automations: Vec::new(),
            automation_bases: Vec::new(),
            next_audio_clip_id: 1,
            channel_strips: Vec::new(),
            track_blocks: Vec::new(),
            track_meters: Vec::new(),
            master_meter: (0.0, 0.0),
            master_gain_db: 0.0,
            strip_block,
            strip_chains: strip_chains.into_iter().collect(),
            loaded_plugins,
            send_banks: Vec::new(),
            send_levels: Vec::new(),
            aux_buses,
            aux_meters: vec![(0.0, 0.0); 5],
            master_limiter,
            scope: [0.0; 256],
            limiter_enabled: false,
            limiter_ceiling_db: -0.2,
            limiter_block,
            swap_fade_remaining: 0,
            swap_fade_total: 0,
        };
        for track in 0..track_count.min(128) {
            session.ensure_track_strip(track)?;
        }
        Ok(session)
    }

    /// A sender for live MIDI events. A full queue drops the newest event;
    /// the audio path never blocks on MIDI.
    pub fn midi_sender(&self) -> Sender<LiveMidiEvent> {
        self.midi_sender.clone()
    }

    /// Engine track that live MIDI notes use. The app installs its demo
    /// instrument on track 0, so every MIDI channel reaches that sound.
    pub fn set_live_midi_track(&mut self, track: u32) {
        self.live_track = track;
    }

    /// A handle that another thread can use to play or stop.
    pub fn handle(&self) -> SessionHandle {
        SessionHandle {
            state: Arc::clone(&self.state),
            stop_epoch: Arc::clone(&self.stop_epoch),
        }
    }

    /// The transport, for position and state.
    pub const fn transport(&self) -> &Transport {
        &self.transport
    }

    /// Metronome settings, for live level or enable changes.
    pub fn metronome_mut(&mut self) -> &mut crate::Metronome {
        self.transport.metronome_mut()
    }

    /// Replace the time-signature map used by the transport, metronome and
    /// bar navigation. Stop before changing it.
    pub fn set_time_signature_map(&mut self, time_sig: TimeSigMap) -> Result<(), ProjectError> {
        if self.running {
            return Err(ProjectError::Transport(
                "stop before changing time signatures".to_string(),
            ));
        }
        self.transport.set_time_signature_map(time_sig);
        Ok(())
    }

    /// Set and enable the loop. Stop before changing it.
    pub fn set_loop(&mut self, start: Tick, end: Tick) -> Result<(), ProjectError> {
        if self.running {
            return Err(ProjectError::Transport(
                "stop before changing the loop".to_string(),
            ));
        }
        self.transport.set_loop(start, end)
    }

    /// Enable or disable the loop. Stop before changing it.
    pub fn set_loop_enabled(&mut self, enabled: bool) -> Result<(), ProjectError> {
        if self.running {
            return Err(ProjectError::Transport(
                "stop before changing the loop".to_string(),
            ));
        }
        self.transport.set_loop_enabled(enabled)
    }

    /// Decode an audio file at the device rate and place it at `start_tick`.
    pub fn add_audio_clip(
        &mut self,
        track: u32,
        start_tick: Tick,
        path: impl AsRef<std::path::Path>,
    ) -> Result<u64, ProjectError> {
        if start_tick < 0 {
            return Err(ProjectError::Transport(
                "audio clip start must not be negative".to_string(),
            ));
        }
        let path = path.as_ref();
        let source = Arc::new(AudioClip::load(path, self.transport.sample_rate())?);
        self.ensure_track_strip(track)?;
        let seconds_per_tick = self.transport.seconds_per_tick_at(start_tick as f64);
        let length_tick = (source.seconds() / seconds_per_tick).ceil().max(1.0) as Tick;
        self.add_audio_clip_source(
            track,
            start_tick,
            TimelineClipSpec {
                path: path.to_path_buf(),
                source,
                length_tick,
                offset_frames: 0,
                gain: 1.0,
            },
        )
    }

    /// Place already decoded samples on the timeline. The project loader uses
    /// this path so a saved clip does not decode its file again.
    pub fn add_audio_clip_source(
        &mut self,
        track: u32,
        start_tick: Tick,
        spec: TimelineClipSpec,
    ) -> Result<u64, ProjectError> {
        if start_tick < 0 {
            return Err(ProjectError::Transport(
                "audio clip start must not be negative".to_string(),
            ));
        }
        if spec.length_tick < 1 {
            return Err(ProjectError::Transport(
                "audio clip length must be at least one tick".to_string(),
            ));
        }
        if spec.offset_frames > spec.source.frames() {
            return Err(ProjectError::Transport(
                "audio clip offset is past the source".to_string(),
            ));
        }
        if !spec.gain.is_finite() || spec.gain < 0.0 {
            return Err(ProjectError::Transport(
                "audio clip gain is invalid".to_string(),
            ));
        }
        self.ensure_track_strip(track)?;
        let id = self.next_audio_clip_id;
        self.next_audio_clip_id = self.next_audio_clip_id.saturating_add(1);
        self.end_tick = self
            .end_tick
            .max(start_tick.saturating_add(spec.length_tick));
        self.audio_clips.push(TimelineAudioClip {
            id,
            track,
            start_tick,
            length_tick: spec.length_tick,
            offset_frames: spec.offset_frames,
            gain: spec.gain,
            source: spec.source,
            path: spec.path,
        });
        Ok(id)
    }

    /// Audio clips on the playlist timeline, in placement order.
    pub fn timeline_audio_clips(&self) -> &[TimelineAudioClip] {
        &self.audio_clips
    }

    /// Replace every timeline audio clip. Playback keeps running and the next
    /// block reads the new clip placement.
    pub fn replace_audio_clips(
        &mut self,
        clips: Vec<(u32, Tick, TimelineClipSpec)>,
    ) -> Result<(), ProjectError> {
        self.audio_clips.clear();
        for (track, start, spec) in clips {
            self.add_audio_clip_source(track, start, spec)?;
        }
        Ok(())
    }

    /// Which timeline the session plays.
    pub const fn play_mode(&self) -> PlaybackMode {
        self.mode
    }

    /// Select Song mode or one pattern. Pattern mode tiles the pattern four
    /// times from tick zero, so it plays without an arrangement clip.
    pub fn set_play_mode(
        &mut self,
        bank: &PatternBank,
        mode: PlaybackMode,
    ) -> Result<(), ProjectError> {
        if self.running {
            return Err(ProjectError::Transport(
                "stop before changing the play mode".to_string(),
            ));
        }
        match mode {
            PlaybackMode::Song => {
                let arrangement = self.arrangement.clone();
                self.reload_timeline(bank, &arrangement)
            }
            PlaybackMode::Pattern(id) => {
                let pattern = bank
                    .get(id)
                    .ok_or_else(|| ProjectError::Transport(format!("unknown pattern {id}")))?;
                let end_tick = pattern
                    .length
                    .checked_mul(4)
                    .ok_or_else(|| ProjectError::Transport("pattern is too long".to_string()))?;
                let mut notes = Vec::new();
                for pass in 0..4 {
                    let offset = pattern.length.saturating_mul(pass);
                    for note in pattern.notes.iter() {
                        if note.muted {
                            continue;
                        }
                        notes.push(SessionNote {
                            tick: note.start.saturating_add(offset),
                            length: note.length,
                            track: note.track.unwrap_or(0),
                            pattern: id,
                            key: note.key,
                            velocity: note.velocity,
                            pan: note.pan,
                            pitch: note.pitch,
                            slide: note.slide,
                            porta: note.porta,
                        });
                    }
                }
                notes.sort_by_key(|note| note.tick);
                self.notes = notes;
                self.end_tick = end_tick.max(1);
                self.mode = mode;
                self.reset_engine();
                Ok(())
            }
        }
    }

    /// Replace the pattern bank and arrangement before playback. Clip edits
    /// made after a session starts use this method to rebuild the note
    /// schedule and the song end.
    pub fn reload_timeline(
        &mut self,
        bank: &PatternBank,
        arrangement: &Arrangement,
    ) -> Result<(), ProjectError> {
        let was_running = self.running;
        self.arrangement = arrangement.clone();
        self.mode = PlaybackMode::Song;
        let end_tick = arrangement
            .clips()
            .iter()
            .map(|clip| clip.end())
            .max()
            .unwrap_or(4 * BAR_TICKS)
            .max(1);
        self.notes = arrangement
            .events(bank, 0, end_tick)
            .map_err(|error| ProjectError::Transport(error.to_string()))?
            .into_iter()
            .map(|event| SessionNote {
                tick: event.tick,
                length: event.length,
                track: event.track,
                pattern: event.pattern,
                key: event.key,
                velocity: event.velocity,
                pan: event.pan,
                pitch: event.pitch,
                slide: event.slide,
                porta: event.porta,
            })
            .collect();
        self.end_tick = end_tick;
        self.reset_engine();
        if was_running {
            let start = self.transport.position_tick();
            if self.transport.loop_points().is_enabled() {
                let end = self.transport.loop_points().end();
                if start < end {
                    self.schedule_range(start, end, 0, None)?;
                }
                self.schedule_pass(1)?;
            } else {
                self.schedule_range(start, self.end_tick.max(start.saturating_add(1)), 0, None)?;
            }
        }
        Ok(())
    }

    /// Keys in the current note schedule. A live edit replaces this schedule
    /// from the current playhead, so it plays in the current loop pass.
    pub fn scheduled_note_keys(&self) -> impl Iterator<Item = u8> + '_ {
        self.notes.iter().map(|note| note.key)
    }

    /// Install the track ids and automation clips. Parameter 0 is track gain
    /// (linear 0..=4) and parameter 1 is pan (-1..=1). Values apply to the
    /// audio-clip channel strip at the start of each block.
    pub fn set_automation(
        &mut self,
        track_ids: Vec<u32>,
        automations: Vec<AutomationClip>,
    ) -> Result<(), ProjectError> {
        if self.automation_bases.len() != track_ids.len() {
            self.automation_bases = (0..track_ids.len())
                .map(|track| {
                    self.channel_strips
                        .get(track)
                        .and_then(Option::as_ref)
                        .map(|strip| (strip.gain_db(), strip.pan()))
                })
                .collect();
        }
        self.track_ids = track_ids;
        self.automations = automations;
        Ok(())
    }

    fn apply_automation(&mut self, tick: Tick) -> Result<(), ProjectError> {
        for (track, track_id) in self.track_ids.iter().copied().enumerate() {
            let base = self
                .automation_bases
                .get(track)
                .copied()
                .flatten()
                .or_else(|| {
                    let strip = self.channel_strips.get(track)?.as_ref()?;
                    let base = (strip.gain_db(), strip.pan());
                    if let Some(slot) = self.automation_bases.get_mut(track) {
                        *slot = Some(base);
                    }
                    Some(base)
                });
            let Some((base_gain, base_pan)) = base else {
                continue;
            };
            let Some(strip) = self.channel_strips.get_mut(track).and_then(Option::as_mut) else {
                continue;
            };
            let mut gain_db = base_gain;
            let mut pan = base_pan;
            let mut gain = None;
            let mut pan_value = None;
            for clip in self
                .automations
                .iter()
                .filter(|clip| clip.track == track_id && tick >= clip.start && tick < clip.end())
            {
                match clip.target.parameter {
                    0 => gain = Some(clip.value_at(tick)),
                    1 => pan_value = Some(clip.value_at(tick)),
                    _ => {}
                }
            }
            if let Some(value) = gain {
                let value = if value.is_finite() {
                    value.clamp(0.0, 4.0)
                } else {
                    0.0
                };
                gain_db = if value <= 0.0 {
                    -96.0_f32
                } else {
                    (20.0 * value.log10()) as f32
                };
            }
            if let Some(value) = pan_value {
                pan = value.clamp(-1.0, 1.0) as f32;
            }
            strip
                .set_gain_db(gain_db)
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
            strip
                .set_pan(pan)
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
        }
        Ok(())
    }

    /// Install the project markers and regions for transport navigation.
    pub fn set_navigation(&mut self, mut markers: Vec<Marker>, regions: Vec<Region>) {
        markers.sort_by_key(|marker| marker.tick);
        self.markers = markers;
        self.regions = regions;
    }

    /// Move to a tick while stopped. The engine queue is rebuilt from there.
    pub fn seek_tick(&mut self, tick: Tick) -> Result<(), ProjectError> {
        if self.running {
            return Err(ProjectError::Transport("stop before seeking".to_string()));
        }
        if tick < 0 {
            return Err(ProjectError::Transport("seek tick is negative".to_string()));
        }
        self.transport.set_position(tick)?;
        self.reset_engine();
        Ok(())
    }

    /// Move to the next marker after the playhead.
    pub fn goto_next_marker(&mut self) -> Result<Option<Tick>, ProjectError> {
        let current = self.transport.position_tick();
        let Some(tick) = self
            .markers
            .iter()
            .find(|marker| marker.tick > current)
            .map(|marker| marker.tick)
        else {
            return Ok(None);
        };
        self.seek_tick(tick)?;
        Ok(Some(tick))
    }

    /// Move to the previous marker before the playhead.
    pub fn goto_previous_marker(&mut self) -> Result<Option<Tick>, ProjectError> {
        let current = self.transport.position_tick();
        let Some(tick) = self
            .markers
            .iter()
            .rev()
            .find(|marker| marker.tick < current)
            .map(|marker| marker.tick)
        else {
            return Ok(None);
        };
        self.seek_tick(tick)?;
        Ok(Some(tick))
    }

    /// Move to a region start by sorted index.
    pub fn goto_region(&mut self, index: usize) -> Result<Tick, ProjectError> {
        let start = self
            .regions
            .get(index)
            .map(|region| region.start)
            .ok_or_else(|| ProjectError::Transport(format!("region {index} is missing")))?;
        self.seek_tick(start)?;
        Ok(start)
    }

    /// Set the fader, pan, mute and solo of one track. The mixer strip is
    /// built on first use. The setting applies to every audio clip on the
    /// track before it reaches the master.
    pub fn set_track_strip(
        &mut self,
        track: u32,
        settings: TrackStripSettings,
    ) -> Result<(), ProjectError> {
        self.ensure_track_strip(track)?;
        let strip = self.channel_strips[track as usize]
            .as_mut()
            .ok_or_else(|| ProjectError::Transport("track strip is missing".to_string()))?;
        settings.apply(strip)
    }

    fn ensure_track_strip(&mut self, track: u32) -> Result<(), ProjectError> {
        let track = track as usize;
        let config = self.engine.config();
        while self.channel_strips.len() <= track {
            self.channel_strips.push(None);
            self.track_blocks.push(None);
            self.track_meters.push((0.0, 0.0));
            self.send_banks.push(None);
            self.send_levels.push([0.0; 5]);
        }
        if self.channel_strips[track].is_none() {
            let strip = match self.strip_chains.remove(&(track as u32)) {
                Some(chain) => ChannelStrip::new_with_inserts(
                    format!("track {track}"),
                    config.channels,
                    config.block_frames,
                    chain,
                ),
                None => ChannelStrip::new(
                    format!("track {track}"),
                    config.channels,
                    config.block_frames,
                ),
            }
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
            let block = AudioBlock::new(config.channels, config.block_frames)
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
            self.channel_strips[track] = Some(strip);
            self.track_blocks[track] = Some(block);
        }
        Ok(())
    }

    /// Peak and RMS of one track's last rendered block. The value is zero
    /// until the track has an audio clip and a rendered block.
    pub fn track_meter(&self, track: u32) -> Option<(f32, f32)> {
        self.track_meters.get(track as usize).copied()
    }

    /// Peak and RMS of the last rendered master block.
    pub const fn master_meter(&self) -> (f32, f32) {
        self.master_meter
    }

    /// Mono mix of the last rendered master block, up to 256 samples, for
    /// the toolbar oscilloscope.
    pub fn scope_samples(&self) -> &[f32] {
        &self.scope
    }

    /// Set the output gain in dB, -96..=12.
    pub fn set_master_gain_db(&mut self, gain_db: f32) -> Result<(), ProjectError> {
        if !gain_db.is_finite() || !(-96.0..=12.0).contains(&gain_db) {
            return Err(ProjectError::Transport(format!(
                "master gain {gain_db} is outside -96..=12 dB"
            )));
        }
        self.master_gain_db = gain_db;
        Ok(())
    }

    /// Output gain in dB.
    pub const fn master_gain_db(&self) -> f32 {
        self.master_gain_db
    }

    /// Number of plugin inserts loaded from project references.
    pub const fn loaded_plugin_count(&self) -> usize {
        self.loaded_plugins
    }

    /// Enable or bypass the master limiter and set its output ceiling in dB.
    pub fn set_master_limiter(
        &mut self,
        enabled: bool,
        ceiling_db: f32,
    ) -> Result<(), ProjectError> {
        if !ceiling_db.is_finite() || !(-30.0..=0.0).contains(&ceiling_db) {
            return Err(ProjectError::Transport(format!(
                "limiter ceiling {ceiling_db} is outside -30..=0 dB"
            )));
        }
        let params = LimiterParams {
            threshold_db: ceiling_db,
            ceiling_db,
            ..LimiterParams::default()
        };
        self.master_limiter
            .set_params(params)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        self.limiter_enabled = enabled;
        self.limiter_ceiling_db = ceiling_db;
        Ok(())
    }

    /// True when the master limiter is in the path.
    pub const fn master_limiter_enabled(&self) -> bool {
        self.limiter_enabled
    }

    /// Master limiter ceiling in dB.
    pub const fn master_limiter_ceiling_db(&self) -> f32 {
        self.limiter_ceiling_db
    }

    /// Current limiter gain reduction in dB, a negative number.
    pub fn master_gain_reduction_db(&self) -> f32 {
        self.master_limiter.gain_reduction_db()
    }

    /// Set one of the five send levels on a track. The send taps the track
    /// before its fader and feeds the matching aux return bus.
    pub fn set_send_level(
        &mut self,
        track: u32,
        slot: usize,
        level: f32,
    ) -> Result<(), ProjectError> {
        if slot >= 5 {
            return Err(ProjectError::Transport(format!(
                "send slot {slot} is outside 0..=4"
            )));
        }
        if !level.is_finite() || !(0.0..=1.0).contains(&level) {
            return Err(ProjectError::Transport(format!(
                "send level {level} is outside 0..=1"
            )));
        }
        self.ensure_track_strip(track)?;
        self.send_levels[track as usize][slot] = level;
        if self.send_banks[track as usize].is_none() {
            let mut bank = SendBank::new();
            for (bus, level) in self.send_levels[track as usize].iter().enumerate() {
                let send = Send::new(bus, *level, true)
                    .map_err(|error| ProjectError::Transport(error.to_string()))?;
                bank.add(send)
                    .map_err(|error| ProjectError::Transport(error.to_string()))?;
            }
            self.send_banks[track as usize] = Some(bank);
        }
        let bank = self.send_banks[track as usize]
            .as_mut()
            .ok_or_else(|| ProjectError::Transport("send bank is missing".to_string()))?;
        bank.set(
            slot,
            Send::new(slot, level, true)
                .map_err(|error| ProjectError::Transport(error.to_string()))?,
        )
        .map_err(|error| ProjectError::Transport(error.to_string()))
    }

    /// One send level on a track.
    pub fn send_level(&self, track: u32, slot: usize) -> Option<f32> {
        self.send_levels
            .get(track as usize)
            .and_then(|levels| levels.get(slot))
            .copied()
    }

    /// Peak and RMS of one aux return, before it sums into the master.
    pub fn aux_return_meter(&self, bus: usize) -> Option<(f32, f32)> {
        self.aux_meters.get(bus).copied()
    }

    /// Run `f` on a typed stock effect in a live insert slot.
    pub fn with_insert_effect_mut<T: Processor + 'static, R>(
        &mut self,
        track: u32,
        slot: usize,
        f: impl FnOnce(&mut T) -> R,
    ) -> Option<R> {
        let effect = self
            .channel_strips
            .get_mut(track as usize)?
            .as_mut()?
            .inserts_mut()
            .slot_mut(slot)?
            .effect_mut();
        effect.external_mut::<T>().map(f)
    }

    /// Current fader gain of one track strip, in dB.
    pub fn track_gain_db(&self, track: u32) -> Option<f32> {
        self.channel_strips
            .get(track as usize)?
            .as_ref()
            .map(ChannelStrip::gain_db)
    }

    fn strip_vst3_mut(
        &mut self,
        track: u32,
        slot: usize,
    ) -> Option<&mut rustdaw_plugins::Vst3Instance> {
        self.channel_strips
            .get_mut(track as usize)?
            .as_mut()?
            .inserts_mut()
            .slot_mut(slot)?
            .effect_mut()
            .external_mut()
    }

    /// Load one project plugin into a live strip chain. Playback keeps running
    /// and the new insert processes the next block.
    pub fn add_project_plugin(
        &mut self,
        track: u32,
        plugin: &PluginReferenceData,
    ) -> Result<usize, ProjectError> {
        self.ensure_track_strip(track)?;
        let config = self.engine.config();
        let effect = load_session_effect(
            plugin,
            config.sample_rate,
            config.channels,
            config.block_frames,
        )
        .ok_or_else(|| ProjectError::Transport(format!("cannot load plugin {}", plugin.name)))?;
        let index = plugin.insert.map_or(usize::MAX, usize::from);
        let slot = self.channel_strips[track as usize]
            .as_mut()
            .ok_or_else(|| ProjectError::Transport("track strip is missing".to_string()))?
            .inserts_mut()
            .insert(index, effect)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        self.loaded_plugins = self.loaded_plugins.saturating_add(1);
        self.begin_swap_fade();
        Ok(slot)
    }

    /// Remove one hosted insert from a live strip chain. Playback keeps
    /// running and the later slots shift down.
    pub fn remove_insert(&mut self, track: u32, slot: usize) -> bool {
        let Some(strip) = self
            .channel_strips
            .get_mut(track as usize)
            .and_then(Option::as_mut)
        else {
            return false;
        };
        if strip.inserts_mut().remove(slot).is_some() {
            self.loaded_plugins = self.loaded_plugins.saturating_sub(1);
            self.begin_swap_fade();
            true
        } else {
            false
        }
    }

    /// Start a short fade-in after a live insert change. The chain switches at
    /// a block boundary, so the ramp keeps the step out of the output.
    fn begin_swap_fade(&mut self) {
        let total = (self.engine.config().sample_rate as usize / 200).max(1);
        self.swap_fade_total = total;
        self.swap_fade_remaining = total;
    }

    fn apply_swap_fade(&mut self, output: &mut AudioBlock) {
        if self.swap_fade_remaining == 0 {
            return;
        }
        let total = self.swap_fade_total.max(1);
        for frame in 0..output.frames() {
            if self.swap_fade_remaining == 0 {
                break;
            }
            let factor = (total - self.swap_fade_remaining + 1) as f32 / total as f32;
            for channel in 0..output.channels() {
                output.channel_mut(channel)[frame] *= factor;
            }
            self.swap_fade_remaining -= 1;
        }
    }

    /// Open the vendor editor for the live VST3 insert, so edits reach the
    /// same instance that processes playback and offline export.
    #[cfg(windows)]
    pub fn open_insert_editor(
        &mut self,
        track: u32,
        slot: usize,
        title: &str,
    ) -> Result<(), ProjectError> {
        self.editor_window = None;
        let plugin = self
            .channel_strips
            .get(track as usize)
            .and_then(Option::as_ref)
            .and_then(|strip| strip.inserts().slot(slot))
            .and_then(|slot| {
                slot.effect()
                    .external_ref::<rustdaw_plugins::Vst3Instance>()
            })
            .ok_or_else(|| ProjectError::Transport("no VST3 insert in that slot".to_string()))?;
        let window = rustdaw_plugins::Vst3EditorWindow::open_titled(plugin, title)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        self.editor_window = Some(window);
        Ok(())
    }

    /// True while a vendor editor window is open.
    #[cfg(windows)]
    pub const fn insert_editor_open(&self) -> bool {
        self.editor_window.is_some()
    }

    /// Pump the live vendor editor. Returns true when it just closed.
    #[cfg(windows)]
    pub fn pump_insert_editor(&mut self) -> bool {
        let closed = {
            let Some(window) = self.editor_window.as_mut() else {
                return false;
            };
            window.pump_pending();
            !window.is_open()
        };
        if closed {
            self.editor_window = None;
        }
        closed
    }

    /// Set a normalized parameter on a loaded VST3 strip insert.
    pub fn set_plugin_parameter(
        &mut self,
        track: u32,
        slot: usize,
        parameter: u32,
        value: f64,
    ) -> Result<(), ProjectError> {
        self.ensure_track_strip(track)?;
        let plugin = self
            .strip_vst3_mut(track, slot)
            .ok_or_else(|| ProjectError::Transport("no VST3 insert in that slot".to_string()))?;
        plugin
            .set_parameter(parameter, value)
            .map_err(|error| ProjectError::Transport(error.to_string()))
    }

    /// Parameters of a loaded VST3 strip insert, in controller order.
    pub fn plugin_parameters(
        &self,
        track: u32,
        slot: usize,
    ) -> Vec<rustdaw_plugins::Vst3ParamInfo> {
        let Some(strip) = self
            .channel_strips
            .get(track as usize)
            .and_then(Option::as_ref)
        else {
            return Vec::new();
        };
        strip
            .inserts()
            .slot(slot)
            .and_then(|slot| {
                slot.effect()
                    .external_ref::<rustdaw_plugins::Vst3Instance>()
            })
            .map_or_else(Vec::new, |plugin| plugin.parameters().to_vec())
    }

    /// Read a normalized parameter from a loaded VST3 strip insert.
    pub fn plugin_parameter(&self, track: u32, slot: usize, parameter: u32) -> Option<f64> {
        let strip = self.channel_strips.get(track as usize)?.as_ref()?;
        let plugin = strip
            .inserts()
            .slot(slot)?
            .effect()
            .external_ref::<rustdaw_plugins::Vst3Instance>()?;
        plugin.parameter(parameter)
    }

    /// Save the VST3 state blob from a strip insert.
    pub fn plugin_state(&self, track: u32, slot: usize) -> Option<Vec<u8>> {
        let strip = self.channel_strips.get(track as usize)?.as_ref()?;
        let plugin = strip
            .inserts()
            .slot(slot)?
            .effect()
            .external_ref::<rustdaw_plugins::Vst3Instance>()?;
        plugin.save_plugin_state().ok()
    }

    /// Restore a VST3 state blob on a strip insert.
    pub fn set_plugin_state(
        &mut self,
        track: u32,
        slot: usize,
        state: &[u8],
    ) -> Result<(), ProjectError> {
        self.ensure_track_strip(track)?;
        let plugin = self
            .strip_vst3_mut(track, slot)
            .ok_or_else(|| ProjectError::Transport("no VST3 insert in that slot".to_string()))?;
        plugin
            .load_plugin_state(state)
            .map_err(|error| ProjectError::Transport(error.to_string()))
    }

    /// Audio takes captured by the session, oldest first.
    pub fn audio_takes(&self) -> &[Take] {
        self.audio.takes()
    }

    /// MIDI takes captured by the session, oldest first.
    pub fn midi_takes(&self) -> &[Vec<Note>] {
        self.midi.takes()
    }

    /// Takes captured from the live MIDI input, oldest first.
    pub fn live_midi_takes(&self) -> &[LiveMidiTake] {
        &self.live_takes
    }

    /// True while the session holds an open take.
    pub const fn is_recording(&self) -> bool {
        self.recording
    }

    /// Render one device block. The callback calls this on the audio thread.
    pub fn render(&mut self, output: &mut AudioBlock) -> Result<(), ProjectError> {
        output.clear();
        let stop_epoch = self.stop_epoch.load(Ordering::Acquire);
        if stop_epoch != self.seen_stop {
            self.seen_stop = stop_epoch;
            if self.running {
                self.stop_now()?;
            }
        }
        let state = self.state.load(Ordering::Acquire);
        if state == STATE_PAUSED {
            if self.running {
                self.stop_recording()?;
                self.running = false;
                self.transport.pause();
            }
            return Ok(());
        }
        let wanted = state != STATE_STOPPED;
        if !wanted {
            if self.running {
                self.stop_now()?;
            }
            return Ok(());
        }
        if !self.running {
            self.start()?;
        }
        let want_record = state == STATE_RECORDING;
        if want_record && !self.recording {
            self.begin_recording(true)?;
        } else if !want_record && self.recording {
            self.stop_recording()?;
        }
        self.accept_live_midi()?;
        let block_start = self.engine.clock().position();
        let block = self.transport.advance(output.frames());
        self.engine
            .render_next(output)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        output.clear();
        self.apply_automation(block.start_tick as Tick)?;
        self.mix_audio_clips(output, &block, block_start)?;
        if self.recording {
            self.audio
                .process(&[(0, output)])
                .map_err(|error| ProjectError::Record(error.to_string()))?;
            self.record_midi_block(block_start, block_start + output.frames() as u64)?;
        }
        self.mix_clicks(output, &block)?;
        if self.master_gain_db != 0.0 {
            let gain = 10.0_f32.powf(self.master_gain_db / 20.0);
            for channel in 0..output.channels() {
                for sample in output.channel_mut(channel) {
                    *sample *= gain;
                }
            }
        }
        if self.limiter_enabled {
            let context =
                BlockContext::new(self.transport.sample_rate(), output.frames(), block_start);
            let (limiter, input) = (&mut self.master_limiter, &mut self.limiter_block);
            input
                .copy_from(output)
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
            let source = [&*input];
            limiter
                .process(&context, Inputs::direct(&source), output)
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
        }
        self.apply_swap_fade(output);
        self.master_meter = block_meter(output);
        self.scope.fill(0.0);
        let channels = output.channels().max(1);
        for (index, slot) in self.scope.iter_mut().enumerate().take(output.frames()) {
            let mut sum = 0.0_f32;
            for channel in 0..channels {
                sum += output.channel(channel)[index];
            }
            *slot = sum / channels as f32;
        }
        if block.loop_wrap.is_some() {
            self.pass = self.pass.saturating_add(1);
            self.schedule_pass(self.pass + 1)?;
        }
        Ok(())
    }

    /// Move queued MIDI notes into the engine at the current sample.
    ///
    /// The events come from the MIDI thread through a bounded channel, so the
    /// render thread never waits for the driver. A repeated note-on closes the
    /// old voice first. Controllers and pitch bend are parsed but not routed
    /// yet.
    fn accept_live_midi(&mut self) -> Result<(), ProjectError> {
        let now = self.engine.clock().position();
        let tick = self.transport.tick_at_sample_floor(now);
        let track = self.live_track;
        while let Ok(event) = self.midi_events.try_recv() {
            let key = usize::from(event.key());
            if self.recording {
                self.live_events.push(RecordedMidiEvent {
                    tick,
                    channel: event.channel,
                    kind: event.kind,
                    data1: event.data1,
                    data2: event.data2,
                });
            }
            match event.kind {
                LiveMidiKind::NoteOn => {
                    if let Some(id) = self.live_notes[key].take() {
                        self.engine
                            .schedule_note(now, live_note_off(event.key(), id, track))
                            .map_err(|error| ProjectError::Transport(error.to_string()))?;
                    }
                    let id = self.next_note_id;
                    self.next_note_id = self.next_note_id.saturating_add(1);
                    self.engine
                        .schedule_note(now, live_note_on(&event, id, track))
                        .map_err(|error| ProjectError::Transport(error.to_string()))?;
                    self.live_notes[key] = Some(id);
                    self.live_note_channel[key] = event.channel;
                }
                LiveMidiKind::NoteOff => {
                    if let Some(id) = self.live_notes[key].take() {
                        self.engine
                            .schedule_note(now, live_note_off(event.key(), id, track))
                            .map_err(|error| ProjectError::Transport(error.to_string()))?;
                    }
                }
                LiveMidiKind::ControlChange | LiveMidiKind::PitchBend => {}
            }
        }
        Ok(())
    }

    fn stop_now(&mut self) -> Result<(), ProjectError> {
        self.stop_recording()?;
        self.running = false;
        self.transport.stop();
        self.reset_engine();
        Ok(())
    }

    fn begin_recording(&mut self, resume: bool) -> Result<(), ProjectError> {
        self.transport.record();
        let sample = self.engine.clock().position() as i64;
        self.audio
            .start(sample)
            .map_err(|error| ProjectError::Record(error.to_string()))?;
        self.midi.start();
        let range = if self.transport.loop_points().is_enabled() {
            Some((
                self.transport.loop_points().start(),
                self.transport.loop_points().end(),
            ))
        } else {
            None
        };
        self.midi
            .set_loop(range)
            .map_err(|error| ProjectError::Record(error.to_string()))?;
        self.record_events.clear();
        self.live_events.clear();
        self.recording = true;
        if resume {
            self.queue_current_pass();
        }
        Ok(())
    }

    fn stop_recording(&mut self) -> Result<(), ProjectError> {
        if !self.recording {
            return Ok(());
        }
        let end = self.engine.clock().position() as i64;
        if self.audio.recording() {
            self.audio
                .stop(end)
                .map_err(|error| ProjectError::Record(error.to_string()))?;
        }
        self.midi
            .stop(self.transport.position_tick())
            .map_err(|error| ProjectError::Record(error.to_string()))?;
        if self.transport.is_recording() {
            self.transport.play();
        }
        let stop_tick = self.transport.position_tick();
        for (key, note) in self.live_notes.iter().enumerate() {
            if note.is_some() {
                self.live_events.push(RecordedMidiEvent {
                    tick: stop_tick,
                    channel: self.live_note_channel[key],
                    kind: LiveMidiKind::NoteOff,
                    data1: key as u8,
                    data2: 0,
                });
            }
        }
        if !self.live_events.is_empty() {
            let events = std::mem::take(&mut self.live_events);
            self.live_takes.push(LiveMidiTake { events });
        }
        self.record_events.clear();
        self.recording = false;
        Ok(())
    }

    /// Queue the MIDI notes that the engine already scheduled for the rest of
    /// the current pass and for the next pass. This is the punch-in path when
    /// record starts during playback.
    fn queue_current_pass(&mut self) {
        if self.transport.loop_points().is_enabled() {
            let start = self.transport.loop_points().start();
            let end = self.transport.loop_points().end();
            let loop_start_sample = self.transport.sample_at_tick(start);
            let loop_length_sample = self
                .transport
                .sample_at_tick(end)
                .saturating_sub(loop_start_sample);
            let pass_start =
                loop_start_sample.saturating_add(self.pass.saturating_mul(loop_length_sample));
            let offset = i64::try_from(self.pass)
                .unwrap_or(i64::MAX)
                .saturating_mul(self.transport.loop_points().length());
            let current = self.transport.position_tick();
            self.queue_record_range(current, end, offset, Some((pass_start, loop_start_sample)));
            self.queue_record_range(
                start,
                end,
                offset.saturating_add(self.transport.loop_points().length()),
                Some((
                    pass_start.saturating_add(loop_length_sample),
                    loop_start_sample,
                )),
            );
        } else {
            let current = self.transport.position_tick();
            self.queue_record_range(
                current,
                self.end_tick.max(current.saturating_add(1)),
                0,
                None,
            );
        }
    }

    fn record_midi_block(&mut self, start: u64, end: u64) -> Result<(), ProjectError> {
        let mut count = 0;
        while count < self.record_events.len() && self.record_events[count].at < end {
            let event = self.record_events[count];
            if event.at >= start {
                if event.off {
                    self.midi
                        .note_off(event.tick, event.key)
                        .map_err(|error| ProjectError::Record(error.to_string()))?;
                } else {
                    self.midi
                        .note_on(event.tick, event.key, event.velocity)
                        .map_err(|error| ProjectError::Record(error.to_string()))?;
                }
            }
            count += 1;
        }
        self.record_events.drain(..count);
        Ok(())
    }

    fn start(&mut self) -> Result<(), ProjectError> {
        self.running = true;
        let record = self.state.load(Ordering::Acquire) == STATE_RECORDING;
        if self.transport.loop_points().is_enabled()
            && self.transport.position_tick() >= self.transport.loop_points().end()
        {
            self.transport
                .set_position(self.transport.loop_points().start())?;
        }
        if record {
            self.transport.record();
        } else {
            self.transport.play();
        }
        self.reset_engine();
        self.pass = 0;
        if record {
            self.begin_recording(false)?;
        }
        if self.transport.loop_points().is_enabled() {
            let loop_end = self.transport.loop_points().end();
            let start = self.transport.position_tick();
            self.schedule_range(start, loop_end, 0, None)?;
            self.schedule_pass(1)?;
        } else {
            let start = self.transport.position_tick();
            self.schedule_range(start, self.end_tick.max(start + 1), 0, None)?;
        }
        Ok(())
    }

    fn reset_engine(&mut self) {
        let sample = self
            .transport
            .sample_at_tick(self.transport.position_tick());
        self.engine.seek_playback(sample);
        self.click.reset();
        self.next_note_id = 1;
        self.pass = 0;
        self.live_notes = [None; 128];
        self.live_note_channel = [0; 128];
    }

    /// Put one loop pass in the engine queue. Pass zero is the first, partial
    /// pass from the play position. A later pass is offset by a whole loop.
    fn schedule_pass(&mut self, pass: u64) -> Result<(), ProjectError> {
        if !self.transport.loop_points().is_enabled() {
            return Ok(());
        }
        let start = self.transport.loop_points().start();
        let end = self.transport.loop_points().end();
        let offset = i64::try_from(pass)
            .ok()
            .and_then(|pass| pass.checked_mul(self.transport.loop_points().length()))
            .ok_or_else(|| ProjectError::Transport("loop pass is too long".to_string()))?;
        let loop_start_sample = self.transport.sample_at_tick(start);
        let loop_length_sample = self
            .transport
            .sample_at_tick(end)
            .saturating_sub(loop_start_sample);
        let pass_start = loop_start_sample.saturating_add(pass.saturating_mul(loop_length_sample));
        self.schedule_range(start, end, offset, Some((pass_start, loop_start_sample)))
    }

    /// Schedule notes whose start lies in `start..end`. A loop pass uses the
    /// sample distance from the loop start and repeats that distance, so a
    /// tempo change after the loop cannot stretch a later pass.
    fn schedule_range(
        &mut self,
        start: Tick,
        end: Tick,
        offset: Tick,
        relative: Option<(u64, u64)>,
    ) -> Result<(), ProjectError> {
        if end <= start {
            return Ok(());
        }
        for note in self
            .notes
            .iter()
            .filter(|note| note.tick >= start && note.tick < end)
        {
            let (on_tick, _, on_sample, off_sample) = self.note_span(note, end, offset, relative);
            let event = NoteEvent {
                kind: NoteEventKind::On,
                tick: on_tick,
                track: note.track,
                pattern: note.pattern,
                key: note.key,
                velocity: note.velocity,
                pan: note.pan,
                pitch: note.pitch,
                slide: note.slide,
                porta: note.porta,
                note_id: self.next_note_id,
            };
            self.next_note_id = self.next_note_id.saturating_add(1);
            self.engine
                .schedule_note(on_sample, event)
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
            self.engine
                .schedule_note(
                    off_sample,
                    NoteEvent {
                        kind: NoteEventKind::Off,
                        velocity: 0,
                        ..event
                    },
                )
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
        }
        if self.recording {
            self.queue_record_range(start, end, offset, relative);
        }
        Ok(())
    }

    /// Tick and sample times for one note in a scheduled range.
    fn note_span(
        &self,
        note: &SessionNote,
        end: Tick,
        offset: Tick,
        relative: Option<(u64, u64)>,
    ) -> (Tick, Tick, u64, u64) {
        let content_end = note.tick.saturating_add(note.length).min(end);
        let on_tick = note.tick.saturating_add(offset);
        let off_tick = content_end.saturating_add(offset);
        let (on_sample, off_sample) = match relative {
            Some((pass_start, loop_start)) => {
                let on = pass_start
                    + self
                        .transport
                        .sample_at_tick(note.tick)
                        .saturating_sub(loop_start);
                let off = pass_start
                    + self
                        .transport
                        .sample_at_tick(content_end)
                        .saturating_sub(loop_start);
                (on, off.max(on + 1))
            }
            None => {
                let on = self.transport.sample_at_tick(on_tick);
                let off = self.transport.sample_at_tick(content_end);
                (on, off.max(on + 1))
            }
        };
        (on_tick, off_tick, on_sample, off_sample)
    }

    /// Queue MIDI record events for one scheduled range without touching the
    /// engine queue. The events fire at the block that reaches their sample.
    fn queue_record_range(
        &mut self,
        start: Tick,
        end: Tick,
        offset: Tick,
        relative: Option<(u64, u64)>,
    ) {
        if end <= start {
            return;
        }
        for note in self
            .notes
            .iter()
            .filter(|note| note.tick >= start && note.tick < end)
        {
            let (on_tick, off_tick, on_sample, off_sample) =
                self.note_span(note, end, offset, relative);
            self.record_events.push(RecordEvent {
                at: on_sample,
                off: false,
                tick: on_tick,
                key: note.key,
                velocity: note.velocity,
            });
            self.record_events.push(RecordEvent {
                at: off_sample,
                off: true,
                tick: off_tick,
                key: note.key,
                velocity: 0,
            });
        }
        self.record_events.sort_by_key(|event| event.at);
    }

    /// Mix timeline audio clips into per-track blocks, then run each track's
    /// channel strip before the master. The source position follows the
    /// transport tick, including a loop wrap inside the block, so a clip stays
    /// on its playlist position at any tempo.
    fn mix_audio_clips(
        &mut self,
        output: &mut AudioBlock,
        block: &TransportBlock,
        start_sample: u64,
    ) -> Result<(), ProjectError> {
        let rate = f64::from(self.transport.sample_rate());
        let seconds_per_tick = self.transport.seconds_per_tick_at(block.start_tick);
        let frames_per_tick = (rate * seconds_per_tick).max(1.0);
        let wrap = block.loop_wrap;
        let output_channels = output.channels();
        let frames = output.frames();
        {
            let Self {
                engine,
                track_blocks,
                ..
            } = self;
            for (track, block) in track_blocks.iter_mut().enumerate() {
                let Some(block) = block.as_mut() else {
                    continue;
                };
                if let Some(pattern) = engine.channel_block(track) {
                    block
                        .copy_from(pattern)
                        .map_err(|error| ProjectError::Transport(error.to_string()))?;
                } else {
                    block.clear();
                }
            }
        }
        for frame in 0..frames {
            let tick = match wrap {
                Some(wrap) if frame >= wrap.frame_offset as usize => {
                    wrap.tick as f64 + (frame - wrap.frame_offset as usize) as f64 / frames_per_tick
                }
                _ => block.start_tick + frame as f64 / frames_per_tick,
            };
            for clip in &self.audio_clips {
                let end = clip.start_tick as f64 + clip.length_tick as f64;
                if tick < clip.start_tick as f64 || tick >= end {
                    continue;
                }
                let Some(track) = self
                    .track_blocks
                    .get_mut(clip.track as usize)
                    .and_then(Option::as_mut)
                else {
                    continue;
                };
                let position = ((tick - clip.start_tick as f64) * frames_per_tick).round() as usize;
                let position = position.saturating_add(clip.offset_frames);
                if position >= clip.source.frames() {
                    continue;
                }
                for channel in 0..output_channels {
                    track.channel_mut(channel)[frame] +=
                        clip.source
                            .channel_sample(channel, output_channels, position)
                            * clip.gain;
                }
            }
        }
        let any_solo = self
            .channel_strips
            .iter()
            .flatten()
            .any(ChannelStrip::is_soloed);
        let context = BlockContext::new(self.engine.config().sample_rate, frames, start_sample);
        for bus in &mut self.aux_buses {
            bus.clear();
        }
        let Self {
            channel_strips,
            track_blocks,
            track_meters,
            send_banks,
            aux_buses,
            aux_meters,
            strip_block,
            ..
        } = self;
        for (track, strip) in channel_strips.iter_mut().enumerate() {
            let (Some(strip), Some(track_block)) = (
                strip.as_mut(),
                track_blocks.get(track).and_then(Option::as_ref),
            ) else {
                continue;
            };
            strip.set_any_solo(any_solo);
            strip_block.clear();
            let source = [track_block];
            strip
                .process(&context, Inputs::direct(&source), strip_block)
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
            if let Some(slot) = track_meters.get_mut(track) {
                *slot = block_meter(strip_block);
            }
            if let Some(bank) = send_banks.get(track).and_then(Option::as_ref) {
                bank.route(track_block, strip_block, aux_buses)
                    .map_err(|error| ProjectError::Transport(error.to_string()))?;
            }
            output
                .add_from(strip_block)
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
        }
        for (index, bus) in aux_buses.iter().enumerate() {
            bus.render(output)
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
            if let Some(meter) = aux_meters.get_mut(index) {
                *meter = block_meter(bus.input());
            }
        }
        Ok(())
    }

    fn mix_clicks(
        &mut self,
        output: &mut AudioBlock,
        block: &TransportBlock,
    ) -> Result<(), ProjectError> {
        if !self.transport.metronome().is_enabled() {
            return Ok(());
        }
        let pre_end = if block.loop_wrap.is_some() {
            self.transport.loop_points().end() as f64
        } else {
            block.end_tick
        };
        self.queue_clicks(block.start_tick, pre_end, 0);
        if let Some(wrap) = block.loop_wrap {
            self.queue_clicks(wrap.tick as f64, block.end_tick, wrap.frame_offset);
        }
        self.click
            .render(output)
            .map_err(|error| ProjectError::Transport(error.to_string()))
    }

    fn queue_clicks(&mut self, from: f64, to: f64, base: u64) {
        if to <= from {
            return;
        }
        let from_tick = from.floor() as Tick;
        let to_tick = to.ceil() as Tick;
        let transport = &self.transport;
        let metronome = *transport.metronome();
        let time_sig = transport.time_signature();
        let seconds_per_tick = transport.seconds_per_tick_at(from);
        let rate = f64::from(transport.sample_rate());
        let latency = self.latency as i64;
        let click_voice = &mut self.click;
        metronome.for_each_click(time_sig, from_tick, to_tick, |click| {
            let offset = base as i64
                + ((click.tick as f64 - from) * seconds_per_tick * rate).round() as i64
                + latency;
            if offset < 0 {
                return;
            }
            click_voice.queue(click, offset as usize, metronome.gain(click.accent));
        });
    }
}

/// One loaded instrument and the arrangement track it serves.
pub type ProjectInstrument = (u32, Box<dyn Instrument>);

/// Load one instrument per track. A VST3 reference with a track but no insert
/// slot wins. A track `sample_kit` then builds a DrumMachine from its pad
/// files; a built-in name such as `drums` or `808` fills the other tracks. A
/// module that fails to load is skipped, so the session falls back to its sine
/// voice. A sample-kit error is returned because a missing pad is not a safe
/// silent fallback.
pub fn project_instruments(
    project: &Project,
    sample_rate: u32,
    channels: usize,
    frames: usize,
) -> Result<Vec<ProjectInstrument>, ProjectError> {
    let mut instruments: Vec<(u32, Box<dyn Instrument>)> = Vec::new();
    let mut hosted_tracks = std::collections::BTreeSet::new();
    for plugin in project.plugins() {
        let Some(track) = plugin.track else {
            continue;
        };
        if plugin.insert.is_some() || !plugin.kind.eq_ignore_ascii_case("vst3") {
            continue;
        }
        let Some(index) = project.tracks().iter().position(|saved| saved.id == track) else {
            continue;
        };
        let path = Path::new(&plugin.path);
        let Ok(mut instrument) = Vst3Instrument::load(path, sample_rate, frames, channels) else {
            continue;
        };
        if !plugin.state.is_empty()
            && instrument
                .plugin_mut()
                .load_plugin_state(&plugin.state)
                .is_err()
        {
            continue;
        }
        hosted_tracks.insert(index as u32);
        instruments.push((index as u32, Box::new(instrument)));
    }
    for (index, track) in project.tracks().iter().enumerate() {
        if hosted_tracks.contains(&(index as u32)) {
            continue;
        }
        let instrument = if let Some(kit) = &track.sample_kit {
            Some(kit.build(sample_rate)?)
        } else {
            crate::builtin::builtin_instrument(&track.instrument, sample_rate)?
        };
        if let Some(instrument) = instrument {
            instruments.push((index as u32, instrument));
        }
    }
    Ok(instruments)
}

/// Load one insert chain per track. The chain lives on the channel strip and
/// processes pattern instrument output and timeline audio clips together. A
/// module that cannot load is skipped.
pub fn project_plugin_chains(
    project: &Project,
    sample_rate: u32,
    channels: usize,
    frames: usize,
) -> Result<Vec<(u32, InsertChain)>, ProjectError> {
    let mut by_track: BTreeMap<u32, Vec<&PluginReferenceData>> = BTreeMap::new();
    for plugin in project.plugins() {
        if let (Some(track), Some(_)) = (plugin.track, plugin.insert) {
            let Some(index) = project.tracks().iter().position(|saved| saved.id == track) else {
                continue;
            };
            by_track.entry(index as u32).or_default().push(plugin);
        }
    }
    let mut chains = Vec::new();
    for (track, mut plugins) in by_track {
        plugins.sort_by_key(|plugin| plugin.insert.unwrap_or(0));
        let mut chain = InsertChain::new(format!("track {track} inserts"), channels, frames)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        for plugin in plugins {
            if let Some(effect) = load_session_effect(plugin, sample_rate, channels, frames) {
                let _ = chain.add(effect);
            }
        }
        if !chain.is_empty() {
            chains.push((track, chain));
        }
    }
    Ok(chains)
}

fn load_session_effect(
    plugin: &PluginReferenceData,
    sample_rate: u32,
    channels: usize,
    frames: usize,
) -> Option<InsertEffect> {
    let path = Path::new(&plugin.path);
    match plugin.kind.to_ascii_lowercase().as_str() {
        "vst3" => {
            let mut instance =
                Vst3Instance::load_with(path, f64::from(sample_rate), frames).ok()?;
            if instance.channels() != channels {
                return None;
            }
            if !plugin.state.is_empty() {
                instance.load_plugin_state(&plugin.state).ok()?;
            }
            Some(InsertEffect::external(instance))
        }
        "clap" => ClapProcessor::load(path, sample_rate, frames, channels)
            .ok()
            .map(InsertEffect::external),
        "stock" => stock_effect(&plugin.path, sample_rate),
        _ => None,
    }
}

/// Build one stock effect clone by its key. Unknown keys return `None`.
/// Each clone keeps its concrete type so the UI can edit it in place.
fn stock_effect(name: &str, sample_rate: u32) -> Option<InsertEffect> {
    Some(match name.to_ascii_lowercase().as_str() {
        "gross_beat" | "gross beat" => {
            InsertEffect::external(rustdaw_stock::GrossBeat::new(sample_rate).ok()?)
        }
        "soundgoodizer" => {
            InsertEffect::external(rustdaw_stock::Soundgoodizer::new(sample_rate).ok()?)
        }
        "maximus" => InsertEffect::external(rustdaw_stock::Maximus::new(sample_rate).ok()?),
        "parametric_eq2" | "parametric eq 2" => {
            InsertEffect::external(rustdaw_stock::ParametricEq2::new(sample_rate).ok()?)
        }
        "fruity_limiter" | "fruity limiter" => {
            InsertEffect::external(rustdaw_stock::FruityLimiter::new(sample_rate).ok()?)
        }
        _ => return None,
    })
}

fn live_note_on(event: &LiveMidiEvent, id: u64, track: u32) -> NoteEvent {
    NoteEvent {
        kind: NoteEventKind::On,
        tick: 0,
        track,
        pattern: 0,
        key: event.key(),
        velocity: event.velocity(),
        pan: 0,
        pitch: 0.0,
        slide: false,
        porta: false,
        note_id: id,
    }
}

fn live_note_off(key: u8, id: u64, track: u32) -> NoteEvent {
    NoteEvent {
        kind: NoteEventKind::Off,
        tick: 0,
        track,
        pattern: 0,
        key,
        velocity: 0,
        pan: 0,
        pitch: 0.0,
        slide: false,
        porta: false,
        note_id: id,
    }
}

/// Peak and RMS of one planar block.
fn block_meter(block: &AudioBlock) -> (f32, f32) {
    let mut peak = 0.0_f32;
    let mut sum = 0.0_f64;
    let mut count = 0_usize;
    for channel in 0..block.channels() {
        for &sample in block.channel(channel) {
            peak = peak.max(sample.abs());
            sum += f64::from(sample) * f64::from(sample);
            count += 1;
        }
    }
    let rms = if count == 0 {
        0.0
    } else {
        (sum / count as f64).sqrt() as f32
    };
    (peak, rms)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Project;
    use rustdaw_engine::graph::Constant;
    use rustdaw_engine::{DeviceConfig, Lane, LaneSet, SineInstrument};
    use rustdaw_mixer::InsertedInstrument;
    use rustdaw_playlist::automation::{AutomationMode, AutomationPoint, AutomationTarget};
    use rustdaw_playlist::automation_editor::AutomationEditor;
    use rustdaw_sequencer::note::Note;
    use rustdaw_sequencer::pattern::Clip;

    const RATE: u32 = 48_000;
    const FRAMES: usize = 512;

    fn config() -> DeviceConfig {
        DeviceConfig::new(RATE, 1, FRAMES).unwrap()
    }

    fn make_session(with_note: bool) -> PlaybackSession {
        make_session_with_tempo(with_note, TempoMap::new(120.0).unwrap())
    }

    fn make_stereo_session() -> PlaybackSession {
        let config = DeviceConfig::new(RATE, 2, FRAMES).unwrap();
        let mut lanes = LaneSet::new(2, FRAMES).unwrap();
        let mut lane = Lane::new("silent", 2, FRAMES).unwrap();
        lane.add(Constant::new(0.0)).unwrap();
        lanes.add(lane).unwrap();
        let engine = Engine::new(config, lanes, 1).unwrap();
        PlaybackSession::new(
            engine,
            PatternBank::new(),
            Arrangement::new(1).unwrap(),
            TempoMap::new(120.0).unwrap(),
        )
        .unwrap()
    }

    fn constant_wav(value: f32) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(format!(
            "rustdaw-strip-{}-{}-{value}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let audio = crate::RenderedAudio {
            sample_rate: RATE,
            channels: 1,
            frames: 2_000,
            samples: vec![value; 2_000],
        };
        crate::write_wav(&path, &audio, crate::WavDepth::Float32).unwrap();
        path
    }

    fn make_session_with_tempo(with_note: bool, tempo: TempoMap) -> PlaybackSession {
        let mut lanes = LaneSet::new(1, FRAMES).unwrap();
        let mut lane = Lane::new("silent", 1, FRAMES).unwrap();
        lane.add(Constant::new(0.0)).unwrap();
        lanes.add(lane).unwrap();
        let mut engine = Engine::new(config(), lanes, 1).unwrap();
        engine
            .set_channel_instrument(0, SineInstrument::new(RATE).unwrap())
            .unwrap();
        let mut bank = PatternBank::new();
        let mut arrangement = Arrangement::new(1).unwrap();
        if with_note {
            let id = bank.create("loop", 1).unwrap();
            bank.get_mut(id)
                .unwrap()
                .notes
                .add(Note::new(60, 0, 24).unwrap())
                .unwrap();
            bank.get_mut(id)
                .unwrap()
                .notes
                .add(Note::new(64, 16, 4).unwrap())
                .unwrap();
            arrangement
                .add_clip(Clip::new(id, 0, 0, 48, 0).unwrap())
                .unwrap();
        }
        PlaybackSession::new(engine, bank, arrangement, tempo).unwrap()
    }

    fn peak(block: &AudioBlock) -> f32 {
        block
            .channel(0)
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    }

    fn zero_crossings(block: &AudioBlock) -> usize {
        block
            .channel(0)
            .windows(2)
            .filter(|pair| pair[0].signum() != pair[1].signum())
            .count()
    }

    #[test]
    fn stopped_is_silent_and_play_and_stop_gate_the_engine() {
        let mut session = make_session(true);
        let handle = session.handle();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        assert_eq!(peak(&block), 0.0);

        handle.play();
        let mut heard = 0.0_f32;
        for _ in 0..4 {
            session.render(&mut block).unwrap();
            heard = heard.max(peak(&block));
        }
        assert!(heard > 0.01);

        handle.stop();
        session.render(&mut block).unwrap();
        assert_eq!(peak(&block), 0.0);
        assert!(!session.transport().is_running());
        assert_eq!(session.transport().position_tick(), 0);

        handle.play();
        session.render(&mut block).unwrap();
        assert!(peak(&block) > 0.01);
    }

    #[test]
    fn a_live_edit_reloads_the_running_schedule() {
        let mut session = make_session(true);
        session.set_loop(0, 48).unwrap();
        session.handle().play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        for _ in 0..4 {
            session.render(&mut block).unwrap();
        }
        let mut bank = PatternBank::new();
        let id = bank.create("edit", 1).unwrap();
        bank.get_mut(id)
            .unwrap()
            .notes
            .add(Note::new(72, 0, 24).unwrap())
            .unwrap();
        let mut arrangement = Arrangement::new(1).unwrap();
        arrangement
            .add_clip(Clip::new(id, 0, 0, 48, 0).unwrap())
            .unwrap();
        session.reload_timeline(&bank, &arrangement).unwrap();
        assert!(session.transport().is_running());
        assert!(session.scheduled_note_keys().any(|key| key == 72));
        let mut heard = 0.0_f32;
        for _ in 0..32 {
            session.render(&mut block).unwrap();
            heard = heard.max(peak(&block));
        }
        assert!(heard > 0.001, "the edited loop stayed silent");
    }

    #[test]
    fn a_live_note_edit_plays_in_the_current_loop() {
        let mut session = make_session(true);
        session.set_loop(0, 48).unwrap();
        session.handle().play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        for _ in 0..4 {
            session.render(&mut block).unwrap();
        }
        let before = session.transport().position_tick();
        assert!(before > 0);
        let mut bank = PatternBank::new();
        let id = bank.create("edit", 1).unwrap();
        bank.get_mut(id)
            .unwrap()
            .notes
            .add(Note::new(72, 24, 24).unwrap())
            .unwrap();
        let mut arrangement = Arrangement::new(1).unwrap();
        arrangement
            .add_clip(Clip::new(id, 0, 0, 48, 0).unwrap())
            .unwrap();
        session.reload_timeline(&bank, &arrangement).unwrap();
        assert!(session.transport().position_tick() >= before);
        let mut crossings = 0;
        for _ in 0..14 {
            session.render(&mut block).unwrap();
            crossings = crossings.max(zero_crossings(&block));
        }
        assert!(
            crossings >= 8,
            "the edited note did not play in the current loop: {crossings} crossings"
        );
    }

    #[test]
    fn the_master_limiter_clamps_loud_audio_to_the_ceiling() {
        let path = constant_wav(0.5);
        let mut session = make_stereo_session();
        session.add_audio_clip(0, 0, &path).unwrap();
        session
            .set_track_strip(
                0,
                TrackStripSettings {
                    gain_db: 12.0,
                    pan: 0,
                    mute: false,
                    solo: false,
                },
            )
            .unwrap();
        session.set_master_limiter(true, -6.0).unwrap();
        session.handle().play();
        let mut block = AudioBlock::new(2, FRAMES).unwrap();
        let mut limited = 0.0_f32;
        for _ in 0..16 {
            session.render(&mut block).unwrap();
            limited = limited.max(block_meter(&block).0);
        }
        assert!(limited <= 0.51, "limiter left {limited} above -6 dB");
        assert!(
            limited > 0.4,
            "limiter reduced the signal too far: {limited}"
        );

        let mut open = make_stereo_session();
        open.add_audio_clip(0, 0, &path).unwrap();
        open.set_track_strip(
            0,
            TrackStripSettings {
                gain_db: 12.0,
                pan: 0,
                mute: false,
                solo: false,
            },
        )
        .unwrap();
        open.set_master_limiter(false, -6.0).unwrap();
        open.handle().play();
        let mut unlimited = 0.0_f32;
        for _ in 0..4 {
            open.render(&mut block).unwrap();
            unlimited = unlimited.max(block_meter(&block).0);
        }
        assert!(unlimited > 1.0, "bypassed limiter changed the level");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn an_external_vst3_channel_instrument_reaches_the_output() {
        let path = std::path::PathBuf::from(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT.vst3",
        );
        if !path.is_dir() {
            eprintln!("Surge XT is not installed; skipping");
            return;
        }
        let config = DeviceConfig::new(RATE, 2, FRAMES).unwrap();
        let mut lanes = LaneSet::new(2, FRAMES).unwrap();
        let mut lane = Lane::new("silent", 2, FRAMES).unwrap();
        lane.add(Constant::new(0.0)).unwrap();
        lanes.add(lane).unwrap();
        let mut engine = Engine::new(config, lanes, 1).unwrap();
        let instrument = rustdaw_plugins::Vst3Instrument::load(&path, RATE, FRAMES, 2).unwrap();
        let mut chain = InsertChain::new("channel 0", 2, FRAMES).unwrap();
        chain
            .add(InsertEffect::limiter(
                rustdaw_effects::Limiter::new(RATE).unwrap(),
            ))
            .unwrap();
        engine
            .set_channel_instrument(0, InsertedInstrument::new(RATE, instrument, chain).unwrap())
            .unwrap();
        let mut session = PlaybackSession::new(
            engine,
            PatternBank::new(),
            Arrangement::new(1).unwrap(),
            TempoMap::new(120.0).unwrap(),
        )
        .unwrap();
        let midi = session.midi_sender();
        session.handle().play();
        let mut block = AudioBlock::new(2, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        midi.send(LiveMidiEvent {
            channel: 0,
            kind: LiveMidiKind::NoteOn,
            data1: 60,
            data2: 100,
        })
        .unwrap();
        let mut peak = 0.0_f32;
        for _ in 0..20 {
            session.render(&mut block).unwrap();
            peak = peak.max(block_meter(&block).0);
        }
        assert!(peak > 0.01, "the VST3 instrument was silent: {peak}");
    }

    #[test]
    fn pattern_notes_run_through_the_track_strip_and_sends() {
        let mut session = make_session(true);
        session
            .set_track_strip(
                0,
                TrackStripSettings {
                    gain_db: -96.0,
                    ..TrackStripSettings::default()
                },
            )
            .unwrap();
        session.handle().play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        let mut dry = 0.0_f32;
        for _ in 0..4 {
            session.render(&mut block).unwrap();
            dry = dry.max(peak(&block));
        }
        assert_eq!(dry, 0.0, "the pattern bypassed the track fader");
        session.set_send_level(0, 0, 0.5).unwrap();
        let mut aux = 0.0_f32;
        for _ in 0..4 {
            session.render(&mut block).unwrap();
            aux = aux.max(session.aux_return_meter(0).unwrap().0);
        }
        assert!(aux > 0.0, "the pattern did not reach the send bus");
    }

    #[test]
    fn a_track_plugin_insert_processes_pattern_notes_with_one_instance() {
        let surge = std::path::PathBuf::from(
            r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
        );
        if !surge.is_dir() {
            eprintln!("Surge XT Effects is not installed; skipping");
            return;
        }
        let mut project = Project::new("Strip routing", 120.0).unwrap();
        let id = project.bank_mut().create("tone", 1).unwrap();
        project
            .bank_mut()
            .get_mut(id)
            .unwrap()
            .notes
            .add(Note::new(60, 0, 96).unwrap())
            .unwrap();
        project
            .arrangement_mut()
            .add_clip(Clip::new(id, 0, 0, 192, 0).unwrap())
            .unwrap();
        project
            .add_plugin(crate::PluginReferenceData {
                id: 1,
                name: "Surge XT Effects".to_string(),
                kind: "vst3".to_string(),
                path: surge.display().to_string(),
                track: Some(1),
                insert: Some(0),
                state: Vec::new(),
            })
            .unwrap();
        let config = DeviceConfig::new(RATE, 2, FRAMES).unwrap();
        let mut session = crate::build_project_session(&project, config).unwrap();
        assert_eq!(
            session.loaded_plugin_count(),
            1,
            "one plugin instance serves both pattern notes and clips"
        );
        session.handle().play();
        let mut block = AudioBlock::new(2, FRAMES).unwrap();
        let mut heard = 0.0_f32;
        for _ in 0..20 {
            session.render(&mut block).unwrap();
            heard = heard.max(block_meter(&block).0);
        }
        assert!(
            heard > 1e-4,
            "the inserted VST3 silenced pattern notes: {heard}"
        );
        session
            .set_track_strip(
                0,
                TrackStripSettings {
                    gain_db: -96.0,
                    ..TrackStripSettings::default()
                },
            )
            .unwrap();
        session.set_send_level(0, 0, 0.5).unwrap();
        let mut aux = 0.0_f32;
        for _ in 0..20 {
            session.render(&mut block).unwrap();
            aux = aux.max(session.aux_return_meter(0).unwrap().0);
        }
        assert!(aux > 0.0, "the pattern send bypassed the track strip");
        assert_eq!(session.loaded_plugin_count(), 1);
    }

    #[test]
    fn a_send_feeds_an_aux_return_bus() {
        let path = constant_wav(0.5);
        let mut session = make_stereo_session();
        session.add_audio_clip(0, 0, &path).unwrap();
        session
            .set_track_strip(
                0,
                TrackStripSettings {
                    gain_db: -96.0,
                    pan: 0,
                    mute: false,
                    solo: false,
                },
            )
            .unwrap();
        session.set_send_level(0, 0, 0.5).unwrap();
        session.handle().play();
        let mut block = AudioBlock::new(2, FRAMES).unwrap();
        let mut return_peak = 0.0_f32;
        for _ in 0..4 {
            session.render(&mut block).unwrap();
            return_peak = return_peak.max(session.aux_return_meter(0).unwrap().0);
        }
        assert!(return_peak > 0.0, "the aux return stayed silent");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_metronome_mixes_a_click_after_the_engine_block() {
        let mut session = make_session(false);
        let handle = session.handle();
        session.metronome_mut().set_enabled(true);
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        assert!(peak(&block) > 0.1);

        let mut quiet = make_session(false);
        quiet.metronome_mut().set_enabled(false);
        let quiet_handle = quiet.handle();
        quiet_handle.play();
        quiet.render(&mut block).unwrap();
        assert_eq!(peak(&block), 0.0);
    }

    #[test]
    fn notes_rearm_after_a_loop_wrap() {
        let mut session = make_session(true);
        session.set_loop(0, 48).unwrap();
        let handle = session.handle();
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        let mut late = 0.0_f32;
        for index in 0..30 {
            session.render(&mut block).unwrap();
            if index >= 24 {
                late = late.max(peak(&block));
            }
        }
        assert!(late > 0.01, "the second loop pass was silent");
        assert!(session.pass >= 1);
    }

    #[test]
    fn stop_then_play_between_blocks_returns_to_launch() {
        let mut session = make_session(true);
        let handle = session.handle();
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        for _ in 0..20 {
            session.render(&mut block).unwrap();
        }
        assert!(session.transport().position_tick() > 5);
        assert_eq!(peak(&block), 0.0);

        handle.stop();
        handle.play();
        session.render(&mut block).unwrap();
        assert!(session.transport().position_tick() < 5);
        assert!(peak(&block) > 0.01);
    }

    #[test]
    fn a_tempo_change_after_the_loop_does_not_stretch_later_passes() {
        let mut tempo = TempoMap::new(120.0).unwrap();
        tempo.add(96, 60.0).unwrap();
        let mut session = make_session_with_tempo(true, tempo);
        session.set_loop(0, 48).unwrap();
        let handle = session.handle();
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        let mut late = 0.0_f32;
        for index in 0..60 {
            session.render(&mut block).unwrap();
            if index >= 48 {
                late = late.max(peak(&block));
            }
        }
        assert!(late > 0.01, "a later loop pass was silent");
    }

    #[test]
    fn record_captures_an_audio_take_and_a_midi_take() {
        let mut session = make_session(true);
        let handle = session.handle();
        handle.record();
        assert!(handle.is_recording());
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        for _ in 0..7 {
            session.render(&mut block).unwrap();
        }
        assert!(session.is_recording());
        assert!(session.transport().is_recording());
        handle.stop();
        session.render(&mut block).unwrap();
        assert!(!session.is_recording());
        assert!(!session.transport().is_recording());

        let audio = session.audio_takes();
        assert_eq!(audio.len(), 1);
        assert_eq!(audio[0].format().bit_depth, BitDepth::F32);
        assert_eq!(audio[0].frames(), 7 * FRAMES);
        assert!(audio[0].peak() > 0.01);
        assert_eq!(audio[0].start_sample(), 0);
        assert_eq!(audio[0].end_sample(), Some((7 * FRAMES) as i64));

        let midi = session.midi_takes();
        assert_eq!(midi.len(), 1);
        assert_eq!(midi[0].len(), 1);
        assert_eq!(midi[0][0].key, 60);
        assert_eq!(midi[0][0].start, 0);
        assert_eq!(midi[0][0].length, 14);
    }

    #[test]
    fn record_during_playback_captures_the_rest_of_the_pass() {
        let mut session = make_session(true);
        let handle = session.handle();
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        for _ in 0..4 {
            session.render(&mut block).unwrap();
        }
        handle.record();
        session.render(&mut block).unwrap();
        assert!(session.is_recording());
        assert!(session.transport().is_recording());
        for _ in 0..7 {
            session.render(&mut block).unwrap();
        }
        handle.stop();
        session.render(&mut block).unwrap();

        let audio = session.audio_takes();
        assert_eq!(audio.len(), 1);
        assert_eq!(audio[0].start_sample(), (4 * FRAMES) as i64);
        assert_eq!(audio[0].frames(), 8 * FRAMES);
        assert_eq!(audio[0].end_sample(), Some((12 * FRAMES) as i64));

        let midi = session.midi_takes();
        assert_eq!(midi.len(), 1);
        assert_eq!(midi[0].len(), 1);
        assert_eq!(midi[0][0].key, 64);
        assert_eq!(midi[0][0].start, 16);
        assert_eq!(midi[0][0].length, 4);
    }

    #[test]
    fn a_project_applies_its_time_signature_map() {
        let mut project = Project::new("sig", 120.0).unwrap();
        project.set_time_signature(0, 7, 8).unwrap();
        project.set_time_signature(384, 3, 4).unwrap();
        let mut session = make_session(false);
        project.apply_to_session(&mut session).unwrap();
        assert_eq!(session.transport().bar_ticks_at(0), 336);
        assert_eq!(session.transport().bar_ticks_at(384), 288);
    }

    #[test]
    fn gain_automation_moves_the_audio_clip_fader() {
        let path = std::env::temp_dir().join(format!(
            "rustdaw-automation-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let audio = crate::RenderedAudio {
            sample_rate: RATE,
            channels: 1,
            frames: 48_000,
            samples: vec![0.5; 48_000],
        };
        crate::write_wav(&path, &audio, crate::WavDepth::Float32).unwrap();

        let mut project = Project::new("automation", 120.0).unwrap();
        let mut automation = AutomationClip::new(
            1,
            AutomationTarget::new(0, "Gain").unwrap(),
            0,
            24,
            0,
            AutomationMode::Envelope,
        )
        .unwrap();
        automation
            .add_point(AutomationPoint::new(0, 1.0).unwrap())
            .unwrap();
        automation
            .add_point(AutomationPoint::new(23, 0.0).unwrap())
            .unwrap();
        project.add_automation(automation).unwrap();

        let mut session = make_session(false);
        project.apply_to_session(&mut session).unwrap();
        session.add_audio_clip(0, 0, &path).unwrap();
        session.handle().play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        let mut first = 0.0;
        let mut later = 0.0;
        let mut restored = 0.0;
        for index in 0..100 {
            session.render(&mut block).unwrap();
            if index == 0 {
                first = peak(&block);
            }
            if index == 8 {
                later = peak(&block);
            }
            if index == 60 {
                restored = peak(&block);
            }
        }
        println!("automation first {first}, later {later}, restored {restored}");
        assert!(later < first * 0.9, "the fader did not follow the envelope");
        assert!(
            restored > first * 0.9,
            "the fader did not return after the envelope"
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn pause_holds_the_playhead_and_resume_continues() {
        let mut session = make_session(true);
        let handle = session.handle();
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        for _ in 0..4 {
            session.render(&mut block).unwrap();
        }
        let position = session.transport().position_tick();
        assert!(position > 0);
        handle.pause();
        session.render(&mut block).unwrap();
        assert_eq!(session.transport().position_tick(), position);
        assert!(!session.transport().is_running());
        handle.play();
        session.render(&mut block).unwrap();
        assert!(session.transport().position_tick() > position);
    }

    #[test]
    fn master_gain_scales_the_rendered_output() {
        let mut session = make_session(true);
        session.set_master_gain_db(-96.0).unwrap();
        assert_eq!(session.master_gain_db(), -96.0);
        session.handle().play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        assert!(peak(&block) < 0.001, "the master gain did not attenuate");
        assert_eq!(
            session.set_master_gain_db(13.0),
            Err(ProjectError::Transport(
                "master gain 13 is outside -96..=12 dB".to_string()
            ))
        );
    }

    #[test]
    fn track_and_master_meters_follow_a_rendered_audio_clip() {
        let path = std::env::temp_dir().join(format!(
            "rustdaw-meter-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let audio = crate::RenderedAudio {
            sample_rate: RATE,
            channels: 1,
            frames: 48_000,
            samples: vec![0.5; 48_000],
        };
        crate::write_wav(&path, &audio, crate::WavDepth::Float32).unwrap();
        let mut session = make_session(false);
        session.add_audio_clip(0, 0, &path).unwrap();
        session.handle().play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        let (track_peak, track_rms) = session.track_meter(0).unwrap();
        let (master_peak, master_rms) = session.master_meter();
        assert!(track_peak > 0.1, "the track meter stayed silent");
        assert!(track_rms > 0.1, "the track RMS stayed silent");
        assert!(master_peak >= track_peak, "the master lost the clip");
        assert!(master_rms > 0.1, "the master RMS stayed silent");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_drawn_automation_curve_moves_the_mixer_gain() {
        let path = std::env::temp_dir().join(format!(
            "rustdaw-curve-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let audio = crate::RenderedAudio {
            sample_rate: RATE,
            channels: 1,
            frames: 48_000,
            samples: vec![0.5; 48_000],
        };
        crate::write_wav(&path, &audio, crate::WavDepth::Float32).unwrap();

        let mut project = Project::new("curve", 120.0).unwrap();
        let automation = rustdaw_playlist::automation::AutomationClip::new(
            1,
            AutomationTarget::new(0, "Volume").unwrap(),
            0,
            96,
            0,
            AutomationMode::Envelope,
        )
        .unwrap();
        // The playlist view adds points from clicks. Both clicks snap to the
        // sixteenth grid before the clip reaches the session.
        let mut editor = AutomationEditor::new(automation);
        editor.add_point(0, 1.0).unwrap();
        editor.add_point(20, 0.0).unwrap();
        project.add_automation(editor.finish()).unwrap();

        let mut session = make_session(false);
        project.apply_to_session(&mut session).unwrap();
        session.add_audio_clip(0, 0, &path).unwrap();
        session.handle().play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        let mut first = 0.0;
        let mut later = 0.0;
        let mut restored = 0.0;
        for index in 0..100 {
            session.render(&mut block).unwrap();
            if index == 0 {
                first = peak(&block);
            }
            if index == 8 {
                later = peak(&block);
            }
            if index == 60 {
                restored = peak(&block);
            }
        }
        println!("drawn curve first {first}, later {later}, restored {restored}");
        assert!(first > 0.1, "the clip did not sound at the curve start");
        assert!(
            later < first * 0.9,
            "the mixer gain did not follow the drawn curve"
        );
        assert!(
            restored > first * 0.9,
            "the gain did not return after the curve"
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn pattern_mode_plays_without_an_arrangement_clip() {
        let mut bank = PatternBank::new();
        let id = bank.create("pattern", 1).unwrap();
        bank.get_mut(id)
            .unwrap()
            .notes
            .add(Note::new(60, 0, 24).unwrap())
            .unwrap();
        let mut session = make_session(false);
        session
            .set_play_mode(&bank, PlaybackMode::Pattern(id))
            .unwrap();
        assert_eq!(session.play_mode(), PlaybackMode::Pattern(id));
        session.handle().play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        assert!(peak(&block) > 0.01, "pattern mode was silent");
        session.handle().stop();
        session.render(&mut block).unwrap();

        session.set_play_mode(&bank, PlaybackMode::Song).unwrap();
        assert_eq!(session.play_mode(), PlaybackMode::Song);
        assert!(session
            .set_play_mode(&bank, PlaybackMode::Pattern(99))
            .is_err());
    }

    #[test]
    fn a_clip_edit_reloads_the_live_schedule() {
        let mut project = Project::new("edit", 120.0).unwrap();
        let id = project.bank_mut().create("clip", 1).unwrap();
        project
            .bank_mut()
            .get_mut(id)
            .unwrap()
            .notes
            .add(Note::new(60, 0, 24).unwrap())
            .unwrap();
        project
            .arrangement_mut()
            .add_clip(Clip::new(id, 0, 0, 96, 0).unwrap())
            .unwrap();
        project.move_clip(0, 0, 48).unwrap();

        let mut session = make_session(false);
        project.apply_to_session(&mut session).unwrap();
        let handle = session.handle();
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        let mut first_audible = None;
        for index in 0..80 {
            session.render(&mut block).unwrap();
            if peak(&block) > 0.01 && first_audible.is_none() {
                first_audible = Some(index);
            }
        }
        let first_audible = first_audible.expect("the moved clip never sounded");
        assert!(
            first_audible >= 20,
            "the clip started too early: {first_audible}"
        );

        session.handle().stop();
        session.render(&mut block).unwrap();
        project.split_clip(0, 72).unwrap();
        project.duplicate_clip(1, 0, 144).unwrap();
        project.merge_clips(1, 2).unwrap();
        project.apply_to_session(&mut session).unwrap();
    }

    #[test]
    fn markers_and_regions_move_the_session_playhead() {
        let mut project = Project::new("nav", 120.0).unwrap();
        project.add_marker(rustdaw_playlist::Marker::new(96, "Verse", 1).unwrap());
        project.add_marker(rustdaw_playlist::Marker::new(384, "Chorus", 2).unwrap());
        project.add_region(rustdaw_playlist::Region::new(192, 288, "Break", 3).unwrap());
        let mut session = make_session(false);
        project.apply_to_session(&mut session).unwrap();

        assert_eq!(session.goto_next_marker().unwrap(), Some(96));
        assert_eq!(session.transport().position_tick(), 96);
        assert_eq!(session.goto_next_marker().unwrap(), Some(384));
        assert_eq!(session.goto_previous_marker().unwrap(), Some(96));
        assert_eq!(session.goto_region(0).unwrap(), 192);
        assert_eq!(session.transport().position_tick(), 192);
        assert!(session.goto_region(9).is_err());

        session.handle().play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        assert!(session.seek_tick(0).is_err());
    }

    #[test]
    fn the_session_carries_the_time_signature_map() {
        let mut session = make_session(false);
        let mut time_sig = TimeSigMap::default();
        time_sig
            .set(0, rustdaw_playlist::TimeSignature::new(7, 8).unwrap())
            .unwrap();
        time_sig
            .set(384, rustdaw_playlist::TimeSignature::new(3, 4).unwrap())
            .unwrap();
        session.set_time_signature_map(time_sig).unwrap();
        assert_eq!(session.transport().bar_ticks_at(0), 336);
        assert_eq!(session.transport().bar_ticks_at(384), 288);
        let handle = session.handle();
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        assert!(session
            .set_time_signature_map(TimeSigMap::default())
            .is_err());
    }

    #[test]
    fn a_loop_change_is_refused_while_running() {
        let mut session = make_session(false);
        assert!(session.set_loop(0, 96).is_ok());
        let handle = session.handle();
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        assert!(session.set_loop(0, 48).is_err());
        assert!(session.set_loop_enabled(false).is_err());
    }

    #[test]
    fn an_audio_clip_plays_at_its_timeline_position() {
        let path = std::env::temp_dir().join(format!(
            "rustdaw-session-clip-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let audio = crate::RenderedAudio {
            sample_rate: RATE,
            channels: 1,
            frames: RATE as usize / 4,
            samples: (0..RATE as usize / 4)
                .map(|frame| {
                    (std::f32::consts::TAU * 440.0 * frame as f32 / RATE as f32).sin() * 0.5
                })
                .collect(),
        };
        crate::write_wav(&path, &audio, crate::WavDepth::Float32).unwrap();

        let mut session = make_session(false);
        let id = session.add_audio_clip(0, 0, &path).unwrap();
        assert_eq!(id, 1);
        assert_eq!(session.timeline_audio_clips().len(), 1);
        assert_eq!(session.timeline_audio_clips()[0].track, 0);
        assert_eq!(session.timeline_audio_clips()[0].length_tick, 48);
        assert_eq!(session.timeline_audio_clips()[0].source.channels(), 1);
        let expected = session.timeline_audio_clips()[0].source.channel(0)[..FRAMES].to_vec();

        let handle = session.handle();
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        for (frame, expected) in expected.iter().enumerate() {
            assert!(
                (block.channel(0)[frame] - expected).abs() < 1e-3,
                "frame {frame}: {} != {expected}",
                block.channel(0)[frame]
            );
        }

        for _ in 0..24 {
            session.render(&mut block).unwrap();
        }
        assert_eq!(peak(&block), 0.0, "the clip did not end with its source");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn an_audio_clip_respects_its_start_tick() {
        let path = std::env::temp_dir().join(format!(
            "rustdaw-session-delay-{}-{}.wav",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let audio = crate::RenderedAudio {
            sample_rate: RATE,
            channels: 1,
            frames: 2_000,
            samples: vec![0.5; 2_000],
        };
        crate::write_wav(&path, &audio, crate::WavDepth::Float32).unwrap();

        let mut session = make_session(false);
        session.add_audio_clip(0, 4, &path).unwrap();
        let handle = session.handle();
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        let mut samples = Vec::new();
        for _ in 0..5 {
            session.render(&mut block).unwrap();
            samples.extend_from_slice(block.channel(0));
        }
        assert!(samples[..999].iter().all(|sample| *sample == 0.0));
        assert!((samples[1_000] - 0.5).abs() < 1e-3);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn an_audio_clip_runs_through_its_track_strip() {
        let path = constant_wav(0.5);

        let mut muted = make_stereo_session();
        muted.add_audio_clip(1, 0, &path).unwrap();
        muted
            .set_track_strip(
                1,
                TrackStripSettings {
                    mute: true,
                    ..TrackStripSettings::default()
                },
            )
            .unwrap();
        muted.handle().play();
        let mut block = AudioBlock::new(2, FRAMES).unwrap();
        muted.render(&mut block).unwrap();
        assert_eq!(peak(&block), 0.0, "a muted track strip leaked the clip");

        let mut panned = make_stereo_session();
        panned.add_audio_clip(1, 0, &path).unwrap();
        panned
            .set_track_strip(
                1,
                TrackStripSettings {
                    pan: 64,
                    ..TrackStripSettings::default()
                },
            )
            .unwrap();
        panned.handle().play();
        panned.render(&mut block).unwrap();
        assert_eq!(block.channel(0)[0], 0.0, "hard right kept the left channel");
        assert!((block.channel(1)[0] - 0.5).abs() < 1e-3);

        let mut gained = make_stereo_session();
        gained.add_audio_clip(1, 0, &path).unwrap();
        gained
            .set_track_strip(
                1,
                TrackStripSettings {
                    gain_db: -6.0,
                    ..TrackStripSettings::default()
                },
            )
            .unwrap();
        gained.handle().play();
        gained.render(&mut block).unwrap();
        let expected = 0.5 * 10.0_f32.powf(-6.0 / 20.0);
        assert!((block.channel(0)[0] - expected).abs() < 1e-3);
        assert!(gained
            .set_track_strip(
                1,
                TrackStripSettings {
                    pan: 65,
                    ..TrackStripSettings::default()
                }
            )
            .is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_live_midi_note_reaches_the_instrument() {
        let mut session = make_session(false);
        let sender = session.midi_sender();
        let handle = session.handle();
        handle.play();
        sender
            .send(LiveMidiEvent {
                channel: 5,
                kind: LiveMidiKind::NoteOn,
                data1: 60,
                data2: 100,
            })
            .unwrap();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        let peak = block
            .channel(0)
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        assert!(peak > 0.01, "the live note was silent: {peak}");

        sender
            .send(LiveMidiEvent {
                channel: 5,
                kind: LiveMidiKind::NoteOff,
                data1: 60,
                data2: 0,
            })
            .unwrap();
        for _ in 0..4 {
            session.render(&mut block).unwrap();
        }
        let tail = block
            .channel(0)
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        assert!(tail < 0.01, "the live note did not stop: {tail}");
    }

    #[test]
    fn typed_stock_effect_edit_reaches_the_live_insert() {
        let mut session = make_stereo_session();
        session
            .add_project_plugin(
                0,
                &PluginReferenceData {
                    id: 1,
                    name: "Parametric EQ 2".to_string(),
                    kind: "stock".to_string(),
                    path: "parametric_eq2".to_string(),
                    track: Some(0),
                    insert: Some(0),
                    state: Vec::new(),
                },
            )
            .unwrap();
        let gain = session.with_insert_effect_mut::<rustdaw_stock::ParametricEq2, _>(0, 0, |eq| {
            eq.set_gain(0, 9.0).unwrap();
            eq.band(0).unwrap().gain_db
        });
        assert_eq!(gain, Some(9.0));
        assert!(session
            .with_insert_effect_mut::<rustdaw_stock::Maximus, _>(0, 0, |_| ())
            .is_none());
    }
}
