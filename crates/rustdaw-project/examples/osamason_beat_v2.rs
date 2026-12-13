//! Build the 147 BPM E-minor Osamason beat from free, real samples.
//!
//! Usage:
//! `cargo run -p rustdaw-project --example osamason_beat_v2 -- [samples] [project] [wav]`
//!
//! The defaults are the user's RustDAW folders:
//! - samples: `C:\Users\user\RustDAW\samples`
//! - project: `projects/osamason-beat-v2.json`
//! - wav: `C:\Users\user\RustDAW\exports\osamason-beat-v2.wav`
//!
//! Run `python tools/prepare_trap_samples.py` first. It tunes the free CRATE
//! 808 source to E, C, G and D and makes the pitch slides and synth stabs.
//! The drum hits are free CRATE and MusicRadar samples. The pluck and pad are
//! built-in RustDAW instruments; the synth stab is a real sampled layer.

use std::error::Error;
use std::path::{Path, PathBuf};

use rustdaw_project::{ExportOptions, MixerChannelData, Project, RenderedAudio, WavDepth};
use rustdaw_sequencer::note::Note;
use rustdaw_sequencer::pattern::{Clip, Pattern};
use rustdaw_sequencer::{Tick, BAR_TICKS, PPQ};

const BPM: f64 = 147.0;
const BARS: Tick = 8;
const SONG_TICKS: Tick = BARS * BAR_TICKS;
const BAR: Tick = BAR_TICKS;
const BEAT: Tick = PPQ;
const SIXTEENTH: Tick = PPQ / 4;

const BASS: u32 = 0;
const KICK: u32 = 1;
const SNARE: u32 = 2;
const CLAP: u32 = 3;
const HATS: u32 = 4;
const PERCS: u32 = 5;
const PLUCK: u32 = 6;
const PAD: u32 = 7;
const STAB: u32 = 8;

type BeatResult<T> = Result<T, Box<dyn Error>>;

fn main() -> BeatResult<()> {
    let mut args = std::env::args().skip(1);
    let samples = PathBuf::from(
        args.next()
            .unwrap_or_else(|| r"C:\Users\user\RustDAW\samples".to_string()),
    );
    let project_path = args
        .next()
        .unwrap_or_else(|| "projects/osamason-beat-v2.json".to_string());
    let wav_path = args
        .next()
        .unwrap_or_else(|| r"C:\Users\user\RustDAW\exports\osamason-beat-v2.wav".to_string());
    let project = build_beat(&samples)?;
    create_parent(&project_path)?;
    create_parent(&wav_path)?;
    project.save(&project_path)?;
    let mut audio = rustdaw_project::render_project(
        &project,
        ExportOptions {
            sample_rate: project.sample_rate(),
            channels: 2,
            block_frames: 512,
            start_tick: 0,
            end_tick: SONG_TICKS,
            tail_ms: 2_500,
            normalize: false,
        },
        Vec::new(),
    )?;
    fade_tail(&mut audio, 30);
    rustdaw_project::write_wav(Path::new(&wav_path), &audio, WavDepth::Int24)?;
    println!(
        "project: {project_path} ({} tracks, {} patterns, {} audio clips)",
        project.tracks().len(),
        project.bank().len(),
        project.audio_clips().len()
    );
    println!(
        "wav: {wav_path} ({:.2} s, peak {:.3}, rms {:.3})",
        audio.seconds(),
        audio.peak(),
        rms(&audio)
    );
    Ok(())
}

fn rms(audio: &RenderedAudio) -> f64 {
    let sum = audio
        .samples
        .iter()
        .map(|sample| f64::from(*sample) * f64::from(*sample))
        .sum::<f64>();
    (sum / audio.samples.len().max(1) as f64).sqrt()
}

fn fade_tail(audio: &mut RenderedAudio, milliseconds: usize) {
    let fade = (audio.sample_rate as usize * milliseconds / 1_000).min(audio.frames);
    if fade == 0 {
        return;
    }
    let start = audio.frames - fade;
    for channel in 0..audio.channels {
        let base = channel * audio.frames;
        for index in 0..fade {
            let gain = 1.0 - (index + 1) as f32 / fade as f32;
            audio.samples[base + start + index] *= gain;
        }
    }
}

fn create_parent(path: &str) -> BeatResult<()> {
    if let Some(parent) = Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    Ok(())
}

fn build_beat(samples: &Path) -> BeatResult<Project> {
    let mut project = Project::new("Osamason Beat V2", BPM)?;
    project.set_sample_rate(48_000)?;
    project.set_time_signature(0, 4, 4)?;
    project.set_position_tick(0)?;

    let lanes: [(&str, &str, f32, i8); 9] = [
        ("808", "sine", -8.0, 0),
        ("Kick", "sine", -4.0, 0),
        ("Snare", "sine", 1.0, 0),
        ("Clap", "sine", 2.0, 0),
        ("Hats", "sine", 1.0, 8),
        ("Percs", "sine", -1.0, -12),
        ("Pluck", "fm", 0.0, 0),
        ("Pad", "pad", -4.0, 0),
        ("Stab", "sine", -6.0, 18),
    ];
    for (index, (name, instrument, gain, pan)) in lanes.into_iter().enumerate() {
        let track_index = if index == 0 {
            0
        } else {
            project.add_track(name)?
        };
        let track = project.track_mut(track_index).expect("configured track");
        track.name = name.to_string();
        track.instrument = instrument.to_string();
        track.gain_db = gain;
        track.pan = pan;
    }
    for id in 2..=9 {
        project.mixer_mut().channels.push(MixerChannelData {
            track: id,
            sends: [0.0; 5],
        });
    }
    let master = &mut project.mixer_mut().master;
    master.gain_db = 0.0;
    master.limiter_enabled = true;
    master.limiter_ceiling_db = -0.1;

    let pluck = project.bank_mut().create("Pluck", BARS as u32)?;
    build_pluck(project.bank_mut().get_mut(pluck).expect("pluck pattern"))?;
    let pad = project.bank_mut().create("Pad", BARS as u32)?;
    build_pad(project.bank_mut().get_mut(pad).expect("pad pattern"))?;
    project
        .arrangement_mut()
        .add_clip(Clip::new(pluck, PLUCK, 0, SONG_TICKS, 0)?)?;
    project
        .arrangement_mut()
        .add_clip(Clip::new(pad, PAD, 0, SONG_TICKS, 0)?)?;

    for bar in 0..BARS {
        let start = bar * BAR;
        let chord = chord_name(bar / 2);
        let path = |relative: &str| samples.join(relative);
        let bass = path(&format!("808s/tuned-808-{chord}.wav"));
        add_hit(&mut project, BASS, &bass, start, 0.95)?;
        add_hit(&mut project, BASS, &bass, start + 168, 0.80)?;
        if bar % 2 == 1 {
            let next = chord_name((bar + 1) / 2);
            let slide = path(&format!("808s/slide-{chord}-{next}.wav"));
            add_hit(&mut project, BASS, &slide, start + 288, 0.80)?;
        }

        let kick = if bar % 2 == 0 {
            path("kicks/kick-boom-click.wav")
        } else {
            path("kicks/kick-punch-beater.wav")
        };
        add_hit(&mut project, KICK, &kick, start, 0.95)?;
        add_hit(&mut project, KICK, &kick, start + 168, 0.80)?;
        if bar == 3 || bar == 7 {
            add_hit(&mut project, KICK, &kick, start + 288, 0.72)?;
        }

        let snare = if bar % 2 == 0 {
            path("snares/snare.wav")
        } else {
            path("snares/musicradar-Snare_01.wav")
        };
        let clap = path("snares/clap.wav");
        add_hit(&mut project, SNARE, &snare, start + BEAT, 0.95)?;
        add_hit(&mut project, SNARE, &snare, start + 3 * BEAT, 0.95)?;
        add_hit(&mut project, CLAP, &clap, start + BEAT + 3, 0.55)?;
        add_hit(&mut project, CLAP, &clap, start + 3 * BEAT + 3, 0.55)?;
        if bar % 2 == 1 {
            add_hit(&mut project, SNARE, &snare, start + 240, 0.32)?;
        }

        let hat = if bar % 2 == 0 {
            path("hihats/hat-closed.wav")
        } else {
            path("hihats/musicradar-ClosedHat_01.wav")
        };
        let alt_hat = path("hihats/hat-loose.wav");
        if bar < 4 {
            for step in 0..8 {
                let gain = if step % 4 == 0 { 0.70 } else { 0.44 };
                let sample = if step % 2 == 0 { &hat } else { &alt_hat };
                add_hit(&mut project, HATS, sample, start + step as Tick * 48, gain)?;
            }
        } else {
            for step in 0..16 {
                let gain = if step % 4 == 0 {
                    0.76
                } else if step % 2 == 0 {
                    0.50
                } else {
                    0.32
                };
                let sample = if step % 2 == 0 { &hat } else { &alt_hat };
                add_hit(
                    &mut project,
                    HATS,
                    sample,
                    start + step as Tick * SIXTEENTH,
                    gain,
                )?;
            }
        }
        if bar == 1 || bar == 5 {
            add_hit(
                &mut project,
                HATS,
                &path("hihats/open-hat.wav"),
                start + 336,
                0.38,
            )?;
        }
        if bar == 3 || bar == 7 {
            for hit in 0..12 {
                add_hit(
                    &mut project,
                    HATS,
                    &hat,
                    start + 288 + hit as Tick * 8,
                    0.26 + hit as f32 * 0.035,
                )?;
            }
        }

        if bar % 2 == 0 {
            add_hit(
                &mut project,
                PERCS,
                &path("percs/musicradar-Rimshot_01.wav"),
                start + 48,
                0.40,
            )?;
        }
        if matches!(bar, 1 | 3 | 5) {
            for offset in [120, 216, 312] {
                add_hit(
                    &mut project,
                    PERCS,
                    &path("percs/shaker.wav"),
                    start + offset,
                    0.30,
                )?;
            }
        }
        add_hit(
            &mut project,
            STAB,
            &path(&format!("synths/tuned-stab-{chord}.wav")),
            start,
            0.35,
        )?;
    }
    add_hit(
        &mut project,
        PERCS,
        &samples.join("percs/cymbal-modal.wav"),
        4 * BAR,
        0.28,
    )?;
    add_hit(
        &mut project,
        PERCS,
        &samples.join("percs/musicradar-Tom_01.wav"),
        7 * BAR + 336,
        0.50,
    )?;
    add_hit(
        &mut project,
        PERCS,
        &samples.join("percs/musicradar-Tom_01.wav"),
        7 * BAR + 360,
        0.65,
    )?;

    project.loop_points_mut().set(0, SONG_TICKS)?;
    project.loop_points_mut().set_enabled(true)?;
    Ok(project)
}

fn add_hit(
    project: &mut Project,
    track: u32,
    path: &Path,
    tick: Tick,
    gain: f32,
) -> BeatResult<()> {
    let id = project.add_audio_clip(track, tick, path)?;
    project
        .audio_clip_mut(id)
        .expect("the clip was just added")
        .gain = gain;
    Ok(())
}

fn chord_name(index: Tick) -> &'static str {
    match index % 4 {
        0 => "e",
        1 => "c",
        2 => "g",
        _ => "d",
    }
}

/// One bar per chord. The motifs are repeated for two bars per chord.
fn build_pluck(pattern: &mut Pattern) -> BeatResult<()> {
    let motifs = [
        [76_u8, 79, 83, 86, 83, 81, 79, 78],
        [76, 79, 84, 83, 79, 76, 74, 76],
        [74, 79, 83, 86, 83, 81, 79, 74],
        [74, 78, 81, 86, 81, 78, 76, 74],
    ];
    for bar in 0..BARS {
        let start = bar * BAR;
        let motif = motifs[(bar / 2) as usize % motifs.len()];
        for (index, key) in motif.into_iter().enumerate() {
            let mut key = key;
            if bar % 2 == 1 && index == 7 {
                key += 12;
            }
            put(
                pattern,
                key,
                start + index as Tick * 48,
                36,
                if index % 4 == 0 { 104 } else { 86 },
                if index % 2 == 0 { -6.0 } else { 6.0 },
                false,
            )?;
        }
    }
    Ok(())
}

fn build_pad(pattern: &mut Pattern) -> BeatResult<()> {
    let chords = [
        [52_u8, 55, 59, 64],
        [48, 52, 55, 60],
        [55, 59, 62, 67],
        [50, 54, 57, 62],
    ];
    for (block, chord) in chords.iter().enumerate() {
        let start = block as Tick * 2 * BAR;
        for (index, key) in chord.iter().copied().enumerate() {
            put(
                pattern,
                key,
                start,
                2 * BAR - 1,
                if index == 3 { 24 } else { 42 },
                if index % 2 == 0 { -3.0 } else { 3.0 },
                false,
            )?;
        }
    }
    Ok(())
}

fn put(
    pattern: &mut Pattern,
    key: u8,
    tick: Tick,
    length: Tick,
    velocity: u8,
    pitch: f32,
    slide: bool,
) -> BeatResult<()> {
    let mut note = Note::new(key, tick, length)?.with_velocity(velocity)?;
    note.pitch = pitch;
    note.slide = slide;
    note.porta = slide;
    pattern.notes.add(note)?;
    Ok(())
}
