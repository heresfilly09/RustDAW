//! Build the 147 BPM E-minor Osamason beat with real sample kits.
//!
//! Usage:
//! `cargo run -p rustdaw-project --example osamason_beat_v2 -- [samples] [project] [wav]`
//!
//! The defaults are the user's RustDAW folders:
//! - samples: `C:\Users\user\RustDAW\samples`
//! - project: `projects/osamason-beat-v2.json`
//! - wav: `C:\Users\user\RustDAW\exports\osamason-beat-v2.wav`
//!
//! The 808, kick, snare, clap, hats and rim are loaded into DrumMachine sample
//! kits. The melody is the built-in dark FM pluck. The audio files stay outside
//! the repository; the project stores their paths.

use std::error::Error;
use std::path::{Path, PathBuf};

use rustdaw_project::{
    ExportOptions, MixerChannelData, Project, RenderedAudio, SampleKit, SamplePad, WavDepth,
};
use rustdaw_sequencer::note::Note;
use rustdaw_sequencer::pattern::{Clip, Pattern};
use rustdaw_sequencer::{Tick, BAR_TICKS, PPQ};

const BPM: f64 = 147.0;
const BARS: Tick = 8;
const SONG_TICKS: Tick = BARS * BAR_TICKS;
const BAR: Tick = BAR_TICKS;
const BEAT: Tick = PPQ;
const SIXTEENTH: Tick = PPQ / 4;
const INTRO_BARS: Tick = 2;

const BASS: u32 = 0;
const KICK: u32 = 1;
const SNARE: u32 = 2;
const CLAP: u32 = 3;
const HATS: u32 = 4;
const PERCS: u32 = 5;
const PLUCK: u32 = 6;

const E1: u8 = 28;
const C1: u8 = 24;
const G1: u8 = 31;
const SLIDE: u8 = 40;
const KICK_NOTE: u8 = 36;
const SNARE_NOTE: u8 = 38;
const CLAP_NOTE: u8 = 39;
const CLOSED_HAT: u8 = 42;
const OPEN_HAT: u8 = 46;
const RIM: u8 = 37;

// D5, B4, G4, E4: the descending E-minor figure.
const MELODY: [u8; 8] = [74, 71, 67, 64, 71, 67, 64, 67];

type BeatResult<T> = Result<T, Box<dyn Error>>;
type PatternBuilder = fn(&mut Pattern) -> BeatResult<()>;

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

    let lanes: [(&str, &str, f32, i8); 7] = [
        ("808", "sampler", -8.5, 0),
        ("Kick", "sampler", 0.0, 0),
        ("Snare", "sampler", 1.0, 0),
        ("Clap", "sampler", 0.0, 0),
        ("Hats", "sampler", 1.0, 8),
        ("Percs", "sampler", 4.0, -10),
        ("Pluck", "fm", 0.0, 0),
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
    for id in 2..=7 {
        project.mixer_mut().channels.push(MixerChannelData {
            track: id,
            sends: [0.0; 5],
        });
    }
    let master = &mut project.mixer_mut().master;
    master.gain_db = 0.0;
    master.limiter_enabled = true;
    master.limiter_ceiling_db = -0.1;

    set_kit(
        &mut project,
        BASS,
        SampleKit {
            name: "808".to_string(),
            gain: 1.0,
            pads: vec![
                pad(samples, "808s/tuned-808-e.wav", E1, 0.95, 0, 2, 0.0)?,
                pad(samples, "808s/tuned-808-c.wav", C1, 0.95, 0, 2, 0.0)?,
                pad(samples, "808s/tuned-808-g.wav", G1, 0.95, 0, 2, 0.0)?,
                pad(samples, "808s/808-c-slide.wav", SLIDE, 0.88, 0, 2, 0.45)?,
            ],
        },
    );
    set_kit(
        &mut project,
        KICK,
        SampleKit {
            name: "Kick".to_string(),
            gain: 1.0,
            pads: vec![pad(
                samples,
                "kicks/808 Kick.wav",
                KICK_NOTE,
                0.95,
                0,
                0,
                0.35,
            )?],
        },
    );
    set_kit(
        &mut project,
        SNARE,
        SampleKit {
            name: "Snare".to_string(),
            gain: 1.0,
            pads: vec![pad(
                samples,
                "snares/Smigen Snare 1.wav",
                SNARE_NOTE,
                0.95,
                0,
                0,
                0.55,
            )?],
        },
    );
    set_kit(
        &mut project,
        CLAP,
        SampleKit {
            name: "Clap".to_string(),
            gain: 1.0,
            pads: vec![pad(
                samples,
                "claps/Grv Snareclap 16.wav",
                CLAP_NOTE,
                0.75,
                0,
                0,
                0.0,
            )?],
        },
    );
    set_kit(
        &mut project,
        HATS,
        SampleKit {
            name: "Hats".to_string(),
            gain: 1.0,
            pads: vec![
                pad(samples, "hihats/hat-closed.wav", CLOSED_HAT, 0.7, 0, 1, 0.0)?,
                pad(samples, "hihats/808 OH.wav", OPEN_HAT, 0.55, 0, 1, 0.0)?,
            ],
        },
    );
    set_kit(
        &mut project,
        PERCS,
        SampleKit {
            name: "Percs".to_string(),
            gain: 1.0,
            pads: vec![pad(
                samples,
                "percs/musicradar-Rimshot_01.wav",
                RIM,
                0.65,
                -8,
                0,
                0.25,
            )?],
        },
    );

    let patterns: [(&str, u32, PatternBuilder); 7] = [
        ("808", BASS, build_808),
        ("Kick", KICK, build_kick),
        ("Snare", SNARE, build_snare),
        ("Clap", CLAP, build_clap),
        ("Hats", HATS, build_hats),
        ("Percs", PERCS, build_percs),
        ("Pluck", PLUCK, build_pluck),
    ];
    for (name, track, builder) in patterns {
        let id = project.bank_mut().create(name, BARS as u32)?;
        builder(project.bank_mut().get_mut(id).expect("new pattern"))?;
        project
            .arrangement_mut()
            .add_clip(Clip::new(id, track, 0, SONG_TICKS, 0)?)?;
    }

    project.loop_points_mut().set(0, SONG_TICKS)?;
    project.loop_points_mut().set_enabled(true)?;
    Ok(project)
}

fn set_kit(project: &mut Project, track: u32, kit: SampleKit) {
    project
        .track_mut(track as usize)
        .expect("sample track")
        .sample_kit = Some(kit);
}

#[allow(clippy::too_many_arguments)]
fn pad(
    samples: &Path,
    relative: &str,
    note: u8,
    gain: f32,
    pan: i8,
    choke: u8,
    decay: f32,
) -> BeatResult<SamplePad> {
    Ok(SamplePad {
        path: samples.join(relative).to_string_lossy().into_owned(),
        note,
        gain,
        pan,
        tune_cents: 0.0,
        decay,
        choke,
    })
}

fn build_808(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in INTRO_BARS..BARS {
        let root = match bar {
            2 | 3 => E1,
            4 | 5 => C1,
            _ => G1,
        };
        let start = bar * BAR;
        put(pattern, root, start, 36, 118)?;
        put(pattern, root, start + 168, 36, 100)?;
        if matches!(bar, 3 | 5 | 7) {
            put(pattern, SLIDE, start + 288, 36, 108)?;
        }
    }
    Ok(())
}

fn build_kick(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in INTRO_BARS..BARS {
        let start = bar * BAR;
        put(pattern, KICK_NOTE, start, 24, 120)?;
        put(pattern, KICK_NOTE, start + 168, 24, 100)?;
        if matches!(bar, 3 | 5 | 7) {
            put(pattern, KICK_NOTE, start + 288, 24, 96)?;
        }
    }
    Ok(())
}

fn build_snare(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in INTRO_BARS..BARS {
        let start = bar * BAR;
        put(pattern, SNARE_NOTE, start + BEAT, 24, 118)?;
        put(pattern, SNARE_NOTE, start + 3 * BEAT, 24, 112)?;
    }
    Ok(())
}

fn build_clap(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in INTRO_BARS..BARS {
        let start = bar * BAR;
        put(pattern, CLAP_NOTE, start + BEAT, 24, 92)?;
        put(pattern, CLAP_NOTE, start + 3 * BEAT, 24, 88)?;
    }
    Ok(())
}

fn build_hats(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in 0..BARS {
        let start = bar * BAR;
        let intro = bar < INTRO_BARS;
        let fill = matches!(bar, 3 | 7);
        let open = matches!(bar, 2 | 4 | 6);
        let steps = if fill {
            12
        } else if open {
            15
        } else {
            16
        };
        for step in 0..steps {
            let velocity = if intro {
                [72, 34, 48, 28][step as usize % 4]
            } else {
                [112, 46, 74, 38][step as usize % 4]
            };
            put(
                pattern,
                CLOSED_HAT,
                start + step as Tick * SIXTEENTH,
                12,
                velocity,
            )?;
        }
        if open {
            put(pattern, OPEN_HAT, start + 360, 24, 70)?;
        }
        if fill {
            for hit in 0..12 {
                put(
                    pattern,
                    CLOSED_HAT,
                    start + 288 + hit as Tick * 8,
                    8,
                    58 + hit as u8 * 5,
                )?;
            }
        }
    }
    Ok(())
}

fn build_percs(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in INTRO_BARS..BARS {
        let start = bar * BAR;
        put(pattern, RIM, start + 48, 12, 66)?;
        put(pattern, RIM, start + 240, 12, 54)?;
    }
    Ok(())
}

fn build_pluck(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in 0..BARS {
        let velocity = if bar < INTRO_BARS { 72 } else { 100 };
        for (index, key) in MELODY.into_iter().enumerate() {
            put(pattern, key, bar * BAR + index as Tick * 48, 36, velocity)?;
        }
    }
    Ok(())
}

fn put(pattern: &mut Pattern, key: u8, tick: Tick, length: Tick, velocity: u8) -> BeatResult<()> {
    let note = Note::new(key, tick, length)?.with_velocity(velocity)?;
    pattern.notes.add(note)?;
    Ok(())
}
