//! Build the 155 BPM D-minor Osamason-type beat and render it to WAV.
//!
//! Usage:
//! `cargo run -p rustdaw-project --example osamason_type_beat -- <project.json> <beat.wav>`
//!
//! The project uses only built-in instruments: the trap drum kit, the tuned
//! 808, the FM pluck and the subtractive pad. The pluck has three layers: the
//! main line, an octave sparkle and a delayed echo. The kick and 808 samples
//! are already soft-clipped in the preset, and the hot track gains drive the
//! master limiter for the overblown sound.

use std::error::Error;
use std::path::Path;

use rustdaw_project::{ExportOptions, MixerChannelData, Project, RenderedAudio, WavDepth};
use rustdaw_sequencer::note::Note;
use rustdaw_sequencer::pattern::{Clip, Pattern};
use rustdaw_sequencer::{Tick, BAR_TICKS, PPQ};

const BPM: f64 = 155.0;
const BARS: Tick = 48;
const SONG_TICKS: Tick = BARS * BAR_TICKS;
const BAR: Tick = BAR_TICKS;
const SIXTEENTH: Tick = PPQ / 4;

const KICK: u32 = 0;
const SNARE: u32 = 1;
const HATS: u32 = 2;
const BASS: u32 = 3;
const PLUCK: u32 = 4;
const PLUCK_OCTAVE: u32 = 5;
const PLUCK_ECHO: u32 = 6;
const ARP: u32 = 7;
const PAD: u32 = 8;

type BeatResult<T> = Result<T, Box<dyn Error>>;

fn main() -> BeatResult<()> {
    let mut args = std::env::args().skip(1);
    let project_path = args
        .next()
        .unwrap_or_else(|| "projects/osamason-type-beat.json".to_string());
    let wav_path = args
        .next()
        .unwrap_or_else(|| "exports/osamason-type-beat.wav".to_string());
    let project = build_beat()?;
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
            tail_ms: 3_500,
            normalize: false,
        },
        Vec::new(),
    )?;
    fade_tail(&mut audio, 30);
    rustdaw_project::write_wav(Path::new(&wav_path), &audio, WavDepth::Int24)?;
    println!(
        "project: {project_path} ({} patterns, {} clips, {} bars at {BPM:.0} BPM)",
        project.bank().len(),
        project.arrangement().clips().len(),
        BARS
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

/// Build the 48-bar beat: 4 intro bars, 16 drop bars, a 4-bar break, 20
/// changed drop bars and a 4-bar outro.
fn build_beat() -> BeatResult<Project> {
    let mut project = Project::new("Osamason Type Beat", BPM)?;
    project.set_sample_rate(48_000)?;
    project.set_time_signature(0, 4, 4)?;
    project.set_position_tick(0)?;

    let lanes: [(&str, &str, f32, i8); 9] = [
        ("Kick", "drums", 0.0, 0),
        ("Snare", "drums", 8.0, 0),
        ("Hats", "drums", 4.0, 8),
        ("808", "808", -3.0, 0),
        ("Pluck", "fm", 3.0, 0),
        ("Pluck Octave", "fm", -7.0, -30),
        ("Pluck Echo", "fm", -12.0, 30),
        ("Arp", "fm", -9.0, 14),
        ("Pad", "pad", -8.0, 0),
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
    master.gain_db = 2.0;
    master.limiter_enabled = true;
    master.limiter_ceiling_db = -0.1;

    let kick = project.bank_mut().create("Kick", BARS as u32)?;
    build_kick(project.bank_mut().get_mut(kick).expect("kick pattern"))?;
    let snare = project.bank_mut().create("Snare", BARS as u32)?;
    build_snare(project.bank_mut().get_mut(snare).expect("snare pattern"))?;
    let hats = project.bank_mut().create("Hats", BARS as u32)?;
    build_hats(project.bank_mut().get_mut(hats).expect("hat pattern"))?;
    let bass = project.bank_mut().create("808", BARS as u32)?;
    build_808(project.bank_mut().get_mut(bass).expect("808 pattern"))?;
    let pluck = project.bank_mut().create("Pluck", BARS as u32)?;
    build_pluck(project.bank_mut().get_mut(pluck).expect("pluck pattern"))?;
    let octave = project.bank_mut().create("Pluck Octave", BARS as u32)?;
    build_pluck_octave(project.bank_mut().get_mut(octave).expect("octave pattern"))?;
    let arp = project.bank_mut().create("Arp", BARS as u32)?;
    build_arp(project.bank_mut().get_mut(arp).expect("arp pattern"))?;
    let pad = project.bank_mut().create("Pad", BARS as u32)?;
    build_pad(project.bank_mut().get_mut(pad).expect("pad pattern"))?;

    for (pattern, track, start, length) in [
        (kick, KICK, 0, SONG_TICKS),
        (snare, SNARE, 0, SONG_TICKS),
        (hats, HATS, 0, SONG_TICKS),
        (bass, BASS, 0, SONG_TICKS),
        (pluck, PLUCK, 0, SONG_TICKS),
        (octave, PLUCK_OCTAVE, 0, SONG_TICKS),
        (pluck, PLUCK_ECHO, SIXTEENTH * 2, SONG_TICKS - SIXTEENTH * 2),
        (arp, ARP, 0, SONG_TICKS),
        (pad, PAD, 0, SONG_TICKS),
    ] {
        project
            .arrangement_mut()
            .add_clip(Clip::new(pattern, track, start, length, 0)?)?;
    }
    project.loop_points_mut().set(0, SONG_TICKS)?;
    project.loop_points_mut().set_enabled(true)?;
    Ok(project)
}

fn in_drop(bar: Tick) -> bool {
    (4..20).contains(&bar) || (24..44).contains(&bar)
}

/// The four-chord loop. The 808 uses F under Bb so the bass stays close to D.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Chord {
    Dm,
    Bb,
    Gm,
    Am,
}

impl Chord {
    const fn root(self) -> u8 {
        match self {
            Self::Dm => 26,
            Self::Bb => 29,
            Self::Gm => 31,
            Self::Am => 33,
        }
    }

    const fn pad(self) -> [u8; 4] {
        match self {
            Self::Dm => [50, 53, 57, 62],
            Self::Bb => [46, 50, 53, 58],
            Self::Gm => [43, 46, 50, 55],
            Self::Am => [45, 48, 52, 57],
        }
    }

    const fn motif(self) -> [u8; 8] {
        match self {
            Self::Dm => [74, 77, 81, 84, 81, 79, 77, 76],
            Self::Bb => [74, 77, 82, 81, 79, 77, 74, 72],
            Self::Gm => [74, 79, 82, 81, 79, 77, 74, 70],
            Self::Am => [76, 81, 84, 81, 79, 76, 72, 69],
        }
    }

    const fn arp(self) -> [u8; 4] {
        match self {
            Self::Dm => [62, 65, 69, 72],
            Self::Bb => [58, 62, 65, 69],
            Self::Gm => [55, 58, 62, 65],
            Self::Am => [57, 60, 64, 67],
        }
    }
}

fn chord_at(bar: Tick) -> Chord {
    match bar {
        0..=1 => Chord::Dm,
        2..=3 => Chord::Bb,
        4..=19 => match (bar - 4) / 4 {
            0 => Chord::Dm,
            1 => Chord::Bb,
            2 => Chord::Gm,
            _ => Chord::Am,
        },
        20..=21 => Chord::Dm,
        22..=23 => Chord::Bb,
        24..=43 => match (bar - 24) / 4 {
            0 => Chord::Dm,
            1 => Chord::Bb,
            2 => Chord::Gm,
            3 => Chord::Am,
            _ => Chord::Dm,
        },
        _ => Chord::Dm,
    }
}

/// Kick on the one and the late-two, with a pickup at the end of each phrase.
fn build_kick(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in 0..BARS {
        if !in_drop(bar) {
            continue;
        }
        let start = bar * BAR;
        put(pattern, 36, start, 30, 124, 0.0, false)?;
        put(pattern, 36, start + 168, 30, 102, 0.0, false)?;
        if bar % 4 == 3 {
            put(pattern, 36, start + 288, 22, 96, 0.0, false)?;
        }
    }
    put(pattern, 36, 44 * BAR, 48, 118, 0.0, false)?;
    Ok(())
}

/// The main snare sits five ticks late, the ghosts sit eleven ticks late, and
/// every fourth bar ends in a snare fill.
fn build_snare(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in 0..BARS {
        if !in_drop(bar) {
            continue;
        }
        let start = bar * BAR;
        put(pattern, 38, start + 192 + 5, 30, 114, 0.0, false)?;
        if bar % 2 == 0 {
            put(pattern, 38, start + 96 + 11, 20, 42, 0.0, false)?;
        } else {
            put(pattern, 39, start + 48 + 8, 18, 50, 0.0, false)?;
        }
        if bar % 4 == 3 && bar != 43 {
            let mut velocity = 64;
            for hit in 0..4 {
                let offset = if hit % 2 == 0 { 3 } else { 6 };
                put(
                    pattern,
                    38,
                    start + 288 + hit as Tick * SIXTEENTH + offset,
                    18,
                    velocity,
                    0.0,
                    false,
                )?;
                velocity += 12;
            }
        }
    }
    for hit in 0..8 {
        put(
            pattern,
            38,
            43 * BAR + 288 + hit as Tick * 12 + 4,
            10,
            50 + hit as u8 * 6,
            0.0,
            false,
        )?;
    }
    put(pattern, 39, 3 * BAR + 336, 18, 44, 0.0, false)?;
    put(pattern, 39, 23 * BAR + 240, 18, 46, 0.0, false)?;
    Ok(())
}

/// Swung eighths in the first drop, sixteenths in the second, and 32nd or
/// triplet rolls on the last beat of each phrase.
fn build_hats(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in 0..BARS {
        if !(2..44).contains(&bar) || (20..24).contains(&bar) {
            continue;
        }
        let intro = bar < 4;
        let start = bar * BAR;
        if bar >= 24 {
            for step in 0..16 {
                let velocity = if step % 4 == 0 {
                    90
                } else if step % 2 == 0 {
                    62
                } else {
                    44
                };
                put(
                    pattern,
                    42,
                    start + step as Tick * SIXTEENTH,
                    12,
                    velocity,
                    0.0,
                    false,
                )?;
            }
        } else {
            for step in 0..8 {
                let swing = if step % 2 == 0 { 0 } else { 4 };
                let velocity = if step % 4 == 0 { 86 } else { 56 };
                put(
                    pattern,
                    42,
                    start + step as Tick * 48 + swing,
                    12,
                    if intro { velocity / 2 } else { velocity },
                    0.0,
                    false,
                )?;
            }
        }
        if bar % 4 == 3 {
            if bar % 8 == 7 {
                for hit in 0..6 {
                    put(
                        pattern,
                        42,
                        start + 288 + hit as Tick * 16,
                        10,
                        58 + hit as u8 * 8,
                        0.0,
                        false,
                    )?;
                }
            } else {
                for hit in 0..12 {
                    put(
                        pattern,
                        42,
                        start + 288 + hit as Tick * 8,
                        8,
                        44 + hit as u8 * 4,
                        0.0,
                        false,
                    )?;
                }
            }
        }
        if bar % 4 == 1 {
            put(pattern, 46, start + 336, 30, 74, 0.0, false)?;
        }
        if bar % 8 == 5 {
            put(pattern, 46, start + 168, 30, 66, 0.0, false)?;
        }
    }
    Ok(())
}

/// Two long 808 hits per bar. The last bar of each chord slides into the next
/// root, and the break keeps a long D and F under the pad.
fn build_808(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in 0..BARS {
        if !in_drop(bar) {
            continue;
        }
        let start = bar * BAR;
        let chord = chord_at(bar);
        put(pattern, chord.root(), start, 156, 118, 0.0, false)?;
        if bar % 4 == 3 {
            let next = chord_at(bar + 1);
            put(pattern, next.root(), start + 168, 156, 104, 0.0, true)?;
            put(pattern, next.root(), start + 288, 96, 98, 0.0, true)?;
        } else {
            put(pattern, chord.root(), start + 168, 156, 102, 0.0, false)?;
        }
    }
    put(pattern, 26, 20 * BAR, 2 * BAR, 108, 0.0, false)?;
    put(pattern, 29, 22 * BAR, 2 * BAR, 100, 0.0, true)?;
    put(pattern, 26, 44 * BAR, 4 * BAR, 116, 0.0, true)?;
    Ok(())
}

/// One bar of pluck per chord, with a sparse intro, a short break, an octave
/// lift in the second drop and a final long D.
fn build_pluck(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in 0..BARS {
        let intro = bar < 4;
        let break_bar = (20..24).contains(&bar);
        let drop_b = (24..44).contains(&bar);
        if (intro && bar < 2) || bar >= 46 {
            continue;
        }
        let start = bar * BAR;
        let motif = chord_at(bar).motif();
        let count = if intro || break_bar || bar >= 44 {
            4
        } else {
            8
        };
        for (index, base) in motif.into_iter().take(count).enumerate() {
            let key = if drop_b && bar % 8 == 5 && index == 6 {
                base + 12
            } else {
                base
            };
            let velocity = if intro {
                60
            } else if break_bar {
                72
            } else if bar >= 44 {
                68
            } else {
                104
            };
            let pitch = if index % 2 == 0 { -8.0 } else { 7.0 };
            put(
                pattern,
                key,
                start + index as Tick * 48,
                36,
                velocity,
                pitch,
                false,
            )?;
        }
        if drop_b && bar % 4 == 1 {
            put(pattern, motif[0] + 12, start + 360, 24, 48, -18.0, true)?;
        }
    }
    put(pattern, 74, 46 * BAR, 2 * BAR, 76, -4.0, false)?;
    Ok(())
}

/// The octave sparkle layer: every other melody note one octave up, only in
/// the two drops.
fn build_pluck_octave(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in 0..BARS {
        if !in_drop(bar) {
            continue;
        }
        let start = bar * BAR;
        let motif = chord_at(bar).motif();
        for index in (0..8).step_by(2) {
            put(
                pattern,
                motif[index] + 12,
                start + index as Tick * 48,
                24,
                44,
                if index % 4 == 0 { -5.0 } else { 5.0 },
                false,
            )?;
        }
    }
    Ok(())
}

/// A quiet sixteenth arpeggio through the second drop.
fn build_arp(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in 24..44 {
        let start = bar * BAR;
        let arp = chord_at(bar).arp();
        for step in 0..16 {
            let velocity = if step % 4 == 0 { 46 } else { 36 };
            put(
                pattern,
                arp[step % 4],
                start + step as Tick * SIXTEENTH,
                20,
                velocity,
                if step % 2 == 0 { -6.0 } else { 6.0 },
                false,
            )?;
        }
    }
    Ok(())
}

/// One sustained chord every two bars.
fn build_pad(pattern: &mut Pattern) -> BeatResult<()> {
    for block in 0..BARS / 2 {
        let bar = block * 2;
        let start = bar * BAR;
        for (index, key) in chord_at(bar).pad().into_iter().enumerate() {
            let velocity = if index == 3 { 26 } else { 46 };
            let pitch = if index % 2 == 0 { -3.0 } else { 3.0 };
            put(pattern, key, start, 2 * BAR - 1, velocity, pitch, false)?;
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
