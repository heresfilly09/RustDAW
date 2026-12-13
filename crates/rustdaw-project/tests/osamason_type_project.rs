//! The committed Osamason-type beat must load, sit in D minor and render loud.

use std::path::Path;

use rustdaw_project::{render_project, ExportOptions, Project};
use rustdaw_sequencer::pattern::Pattern;
use rustdaw_sequencer::{BAR_TICKS, PPQ};

const BARS: i64 = 48;

#[test]
fn the_type_beat_follows_the_rules_and_renders_loud() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/osamason-type-beat.json");
    let project = Project::load(&path).expect("committed type beat project");

    assert_eq!(project.name(), "Osamason Type Beat");
    assert_eq!(
        project.tempo().points().first().map(|point| point.bpm),
        Some(155.0)
    );
    assert_eq!(project.time_signature().signature_at(0).numerator(), 4);
    assert!(project.loop_points().is_enabled());
    assert_eq!(project.loop_points().end(), BARS * BAR_TICKS);

    assert_eq!(project.tracks().len(), 9);
    assert_eq!(
        project
            .tracks()
            .iter()
            .map(|track| track.name.as_str())
            .collect::<Vec<_>>(),
        [
            "Kick",
            "Snare",
            "Hats",
            "808",
            "Pluck",
            "Pluck Octave",
            "Pluck Echo",
            "Arp",
            "Pad"
        ]
    );
    assert_eq!(
        project
            .tracks()
            .iter()
            .map(|track| track.instrument.as_str())
            .collect::<Vec<_>>(),
        ["drums", "drums", "drums", "808", "fm", "fm", "fm", "fm", "pad"]
    );
    assert_eq!(project.mixer().channels.len(), 9);
    assert!(project.mixer().master.limiter_enabled);
    assert!(project.mixer().master.gain_db >= 1.0);
    assert!(project.mixer().master.limiter_ceiling_db <= -0.1);
    assert_eq!(project.arrangement().clips().len(), 9);

    let pluck = pattern(&project, "Pluck");
    let d_minor = [2, 4, 5, 7, 9, 10, 0];
    assert!(
        pluck
            .notes
            .iter()
            .all(|note| d_minor.contains(&(note.key % 12))),
        "the melody left D natural minor"
    );
    assert!(pluck.notes.iter().any(|note| note.key % 12 == 2));
    let octave = pattern(&project, "Pluck Octave");
    assert!(
        octave
            .notes
            .iter()
            .all(|note| d_minor.contains(&(note.key % 12))),
        "the octave layer left D natural minor"
    );
    assert!(octave
        .notes
        .iter()
        .all(|note| in_drop(note.start / BAR_TICKS)));

    let snare = pattern(&project, "Snare");
    assert!(
        snare
            .notes
            .iter()
            .filter(|note| note.start % (PPQ / 4) != 0)
            .count()
            >= 8,
        "the snares do not sit off the grid"
    );

    let bass = pattern(&project, "808");
    for key in [26_u8, 29, 31, 33] {
        assert!(
            bass.notes.iter().any(|note| note.key == key),
            "the 808 never plays key {key}"
        );
    }
    assert!(
        bass.notes.iter().any(|note| note.slide),
        "the 808 has no slide"
    );

    let options = ExportOptions {
        sample_rate: 48_000,
        channels: 2,
        block_frames: 512,
        start_tick: 0,
        end_tick: 4 * BAR_TICKS,
        tail_ms: 0,
        normalize: false,
    };
    let intro = render_project(&project, options, Vec::new()).expect("intro render");
    assert!(intro.peak() > 0.01, "the intro rendered silence");

    let drop = render_project(
        &project,
        ExportOptions {
            start_tick: 4 * BAR_TICKS,
            end_tick: 12 * BAR_TICKS,
            ..options
        },
        Vec::new(),
    )
    .expect("drop render");
    assert!(drop.samples.iter().all(|sample| sample.is_finite()));
    assert!(
        drop.peak() <= 1.0,
        "the master limiter let {} through",
        drop.peak()
    );
    assert!(
        drop.peak() >= 0.8,
        "the drop is not loud: peak {:.3}",
        drop.peak()
    );
    assert!(
        rms(&drop) > 0.08,
        "the drop is not loud: rms {:.3}",
        rms(&drop)
    );
    let crest = f64::from(drop.peak()) / rms(&drop);
    assert!(
        crest > 2.5,
        "the master limiter crushed the mix: crest {crest:.2}"
    );
    assert!(
        crest < 12.0,
        "the mix is too dynamic for the style: crest {crest:.2}"
    );
    assert!(
        rms(&drop) > 1.5 * rms(&intro),
        "the drop did not get fuller: {:.3} vs {:.3}",
        rms(&drop),
        rms(&intro)
    );
    assert!(
        high_mid_rms(&drop) > high_mid_rms(&intro),
        "the drop has no more high mids than the intro"
    );
    assert!(
        low_band_rms(&drop) > 1.5 * low_band_rms(&intro),
        "the drop did not add low end"
    );
    assert!(
        low_band_rms(&drop) < 0.8 * rms(&drop),
        "sub energy dominates the drop"
    );
}

fn pattern<'a>(project: &'a Project, name: &str) -> &'a Pattern {
    project
        .bank()
        .patterns()
        .iter()
        .find(|pattern| pattern.name == name)
        .unwrap_or_else(|| panic!("missing pattern {name}"))
}

fn rms(audio: &rustdaw_project::RenderedAudio) -> f64 {
    let sum = audio
        .samples
        .iter()
        .map(|sample| f64::from(*sample) * f64::from(*sample))
        .sum::<f64>();
    (sum / audio.samples.len().max(1) as f64).sqrt()
}

fn high_mid_rms(audio: &rustdaw_project::RenderedAudio) -> f64 {
    let alpha = (-2.0 * std::f32::consts::PI * 2_000.0 / 48_000.0).exp();
    let mut low = 0.0_f32;
    let mut sum = 0.0_f64;
    let mut count = 0_usize;
    for &sample in audio.channel(0) {
        low += alpha * (sample - low);
        let high = sample - low;
        sum += f64::from(high) * f64::from(high);
        count += 1;
    }
    (sum / count.max(1) as f64).sqrt()
}

fn in_drop(bar: i64) -> bool {
    (4..20).contains(&bar) || (24..44).contains(&bar)
}

fn low_band_rms(audio: &rustdaw_project::RenderedAudio) -> f64 {
    let mut low = 0.0_f32;
    let mut sum = 0.0_f64;
    let mut count = 0_usize;
    for &sample in audio.channel(0) {
        low += 0.02 * (sample - low);
        sum += f64::from(low) * f64::from(low);
        count += 1;
    }
    (sum / count.max(1) as f64).sqrt()
}
