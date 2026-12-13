//! Build the Osamason-style trap beat project and render it to WAV.
//!
//! Usage:
//! `cargo run -p rustdaw-project --example osamason_beat -- <project.json> <beat.wav>`
//!
//! The project uses only built-in instruments: the trap drum kit, the tuned
//! 808, the FM pluck and the subtractive pad. The track instrument names are
//! saved in the project, so the editor and the exporter build the same sounds.

use std::error::Error;
use std::path::Path;

use rustdaw_project::{ExportOptions, MixerChannelData, Project, RenderedAudio, WavDepth};
use rustdaw_sequencer::note::Note;
use rustdaw_sequencer::pattern::{Clip, Pattern};
use rustdaw_sequencer::{Tick, BAR_TICKS, PPQ};

/// Song length.
const BARS: Tick = 8;
const SONG_TICKS: Tick = BARS * BAR_TICKS;
const SIXTEENTH: Tick = PPQ / 4;

type BeatResult<T> = Result<T, Box<dyn Error>>;

fn main() -> BeatResult<()> {
    let mut args = std::env::args().skip(1);
    let project_path = args
        .next()
        .unwrap_or_else(|| "projects/osamason-beat.json".to_string());
    let wav_path = args
        .next()
        .unwrap_or_else(|| "exports/osamason-beat.wav".to_string());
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
            normalize: true,
        },
        Vec::new(),
    )?;
    fade_tail(&mut audio, 30);
    rustdaw_project::write_wav(Path::new(&wav_path), &audio, WavDepth::Int24)?;
    println!(
        "project: {project_path} ({} patterns, {} clips)",
        project.bank().len(),
        project.arrangement().clips().len()
    );
    println!(
        "wav: {wav_path} ({:.2} s, peak {:.3})",
        audio.seconds(),
        audio.peak()
    );
    Ok(())
}

/// Fade the end so the file does not click when a player stops at the last
/// sample.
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

/// Build the 147 BPM, E minor, eight-bar loop.
fn build_beat() -> BeatResult<Project> {
    let mut project = Project::new("Osamason Beat", 147.0)?;
    project.set_sample_rate(48_000)?;
    project.set_time_signature(0, 4, 4)?;
    project.set_position_tick(0)?;

    project.track_mut(0).expect("first track").name = "Drums".to_string();
    project.track_mut(0).expect("first track").instrument = "drums".to_string();
    project.track_mut(0).expect("first track").gain_db = -2.0;
    for (name, instrument, gain, pan) in [
        ("808 Bass", "808", -1.0, 0_i8),
        ("Lead", "fm", -5.0, 6),
        ("Pad", "pad", -10.0, -6),
    ] {
        let index = project.add_track(name)?;
        let track = project.track_mut(index).expect("added track");
        track.instrument = instrument.to_string();
        track.gain_db = gain;
        track.pan = pan;
    }
    for track in 2..=4 {
        project.mixer_mut().channels.push(MixerChannelData {
            track,
            sends: [0.0; 5],
        });
    }

    let drums = project.bank_mut().create("Trap Drums", BARS as u32)?;
    build_drums(project.bank_mut().get_mut(drums).expect("drum pattern"))?;
    let bass = project.bank_mut().create("808 Bass", BARS as u32)?;
    build_bass(project.bank_mut().get_mut(bass).expect("bass pattern"))?;
    let lead = project.bank_mut().create("Lead", BARS as u32)?;
    build_lead(project.bank_mut().get_mut(lead).expect("lead pattern"))?;
    let pad = project.bank_mut().create("Pad", BARS as u32)?;
    build_pad(project.bank_mut().get_mut(pad).expect("pad pattern"))?;

    for (pattern, track) in [(drums, 0), (bass, 1), (lead, 2), (pad, 3)] {
        project
            .arrangement_mut()
            .add_clip(Clip::new(pattern, track, 0, SONG_TICKS, 0)?)?;
    }
    project.loop_points_mut().set(0, SONG_TICKS)?;
    project.loop_points_mut().set_enabled(true)?;
    Ok(project)
}

/// Kick on beat 1 and the "and" of beat 2, snare on 2 and 4, and a 16th hat
/// grid with triplet fills. Bars 1-2 carry only hats.
fn build_drums(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in 0..BARS {
        let start = bar * BAR_TICKS;
        let full = bar >= 2;
        if full {
            put(pattern, 36, start, 24, 120, 0.0, false)?;
            put(pattern, 36, start + 144, 24, 110, 0.0, false)?;
            put(pattern, 38, start + 96, 24, 112, 0.0, false)?;
            put(pattern, 38, start + 288, 24, 112, 0.0, false)?;
        }
        // Every fourth bar (4 and 8) and the last two bars get a roll fill.
        let roll = bar == 3 || bar >= 6;
        for step in 0..16 {
            if roll && step >= 12 {
                continue;
            }
            let velocity = if step % 2 == 0 { 100 } else { 62 };
            put(
                pattern,
                42,
                start + step * SIXTEENTH,
                12,
                velocity,
                0.0,
                false,
            )?;
        }
        if roll {
            // A 32nd-note triplet roll over the last beat.
            for hit in 0..12 {
                let velocity = 54 + (hit as u8) * 4;
                put(pattern, 42, start + 288 + hit * 8, 8, velocity, 0.0, false)?;
            }
        }
        // Open hat on the "and" of beat 4, now and then.
        if matches!(bar, 1 | 4 | 6) {
            put(pattern, 46, start + 336, 24, 84, 0.0, false)?;
        }
        // Rim shot on offbeats every other bar, from the drop.
        if bar >= 2 && bar % 2 == 0 {
            put(pattern, 39, start + 48, 12, 72, 0.0, false)?;
            put(pattern, 39, start + 240, 12, 66, 0.0, false)?;
        }
        if bar >= 6 {
            put(pattern, 39, start + 168, 12, 70, 0.0, false)?;
            put(pattern, 39, start + 312, 12, 76, 0.0, false)?;
        }
    }
    Ok(())
}

/// The 808 follows the kick: two long hits per bar, with slide flags between
/// the roots. The pads are tuned to E1, B0 and G0.
fn build_bass(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in 2..BARS {
        let start = bar * BAR_TICKS;
        let (first, second) = match bar {
            2 | 5 => (28, 23),
            3 | 7 => (28, 19),
            4 => (23, 19),
            6 => (19, 23),
            _ => (28, 23),
        };
        put(pattern, first, start, 144, 116, 0.0, false)?;
        put(pattern, second, start + 144, 144, 106, 0.0, true)?;
    }
    Ok(())
}

/// A dark E minor pluck: E4-G4-B4-D5 descending, 8th-note grid with rests and
/// a second syncopated bar. Every note alternates a few cents of detune.
fn build_lead(pattern: &mut Pattern) -> BeatResult<()> {
    let first_bar = [64_u8, 67, 71, 74, 74, 71, 67, 64];
    let second_bar = [64_u8, 71, 67, 74, 71, 67];
    for pair in 0..4 {
        let start = pair * 2 * BAR_TICKS;
        for (index, key) in first_bar.into_iter().enumerate() {
            let tick = start + index as Tick * 48;
            let next = first_bar.get(index + 1).copied().unwrap_or(key);
            let pitch = if index % 2 == 0 { -6.0 } else { 6.0 };
            put(
                pattern,
                key,
                tick,
                36,
                if index % 2 == 0 { 100 } else { 82 },
                pitch,
                next < key,
            )?;
        }
        let second_start = start + BAR_TICKS;
        for (index, key) in second_bar.into_iter().enumerate() {
            let offsets = [0, 72, 96, 168, 192, 264];
            let tick = second_start + offsets[index];
            let pitch = if index % 2 == 0 { 5.0 } else { -5.0 };
            put(
                pattern,
                key,
                tick,
                36,
                if index % 2 == 0 { 96 } else { 78 },
                pitch,
                index > 0,
            )?;
        }
    }
    Ok(())
}

/// One sustained E minor chord (E3-G3-B3) every two bars, from bar 3.
fn build_pad(pattern: &mut Pattern) -> BeatResult<()> {
    for bar in [2, 4, 6] {
        let start = bar * BAR_TICKS;
        for (index, key) in [52_u8, 55, 59].into_iter().enumerate() {
            let pitch = if index % 2 == 0 { -3.0 } else { 3.0 };
            put(pattern, key, start, BAR_TICKS * 2, 38, pitch, false)?;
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
