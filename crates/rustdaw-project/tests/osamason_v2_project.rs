//! The committed 147 BPM E-minor sampled beat must keep its arrangement.
//!
//! This reads the JSON directly instead of `Project::load`: the project
//! references samples outside the repository, and `Project::load` decodes
//! every audio clip. The test stays portable and still checks the musical
//! rules, the sample provenance and the timeline geometry.

use std::fs;
use std::path::Path;

use rustdaw_project::{render_project, ExportOptions, Project};
use serde_json::Value;

const BAR: i64 = 384;
const BARS: i64 = 8;
const SONG_TICKS: i64 = BARS * BAR;

#[test]
fn the_sampled_beat_has_the_expected_arrangement() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/osamason-beat-v2.json");
    let text = fs::read_to_string(path).expect("committed sampled beat");
    let project: Value = serde_json::from_str(&text).expect("valid project JSON");

    assert_eq!(project["format"].as_str(), Some("rustdaw-project"));
    assert_eq!(project["version"].as_u64(), Some(3));
    assert_eq!(project["name"].as_str(), Some("Osamason Beat V2"));
    assert_eq!(project["sample_rate"].as_u64(), Some(48_000));
    assert_eq!(
        project["tempo"][0]["bpm"].as_f64(),
        Some(147.0),
        "the beat must stay at 147 BPM"
    );
    assert_eq!(project["time_signatures"][0]["numerator"].as_u64(), Some(4));
    assert_eq!(
        project["time_signatures"][0]["denominator"].as_u64(),
        Some(4)
    );
    assert_eq!(project["loop_points"]["enabled"].as_bool(), Some(true));
    assert_eq!(project["loop_points"]["start"].as_i64(), Some(0));
    assert_eq!(project["loop_points"]["end"].as_i64(), Some(SONG_TICKS));

    let names = project["tracks"]
        .as_array()
        .expect("tracks")
        .iter()
        .map(|track| track["name"].as_str().expect("track name"))
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        ["808", "Kick", "Snare", "Clap", "Hats", "Percs", "Pluck", "Pad", "Stab"]
    );
    let instruments = project["tracks"]
        .as_array()
        .expect("tracks")
        .iter()
        .map(|track| track["instrument"].as_str().expect("instrument"))
        .collect::<Vec<_>>();
    assert_eq!(
        instruments,
        ["sine", "sine", "sine", "sine", "sine", "sine", "fm", "pad", "sine"]
    );
    assert_eq!(project["mixer"]["channels"].as_array().unwrap().len(), 9);
    assert_eq!(
        project["mixer"]["master"]["limiter_enabled"].as_bool(),
        Some(true)
    );
    assert!(
        project["mixer"]["master"]["limiter_ceiling_db"]
            .as_f64()
            .unwrap()
            <= -0.1
    );

    let clips = project["clips"].as_array().expect("pattern clips");
    assert_eq!(clips.len(), 2);
    assert_eq!(clips[0]["track"].as_u64(), Some(6));
    assert_eq!(clips[1]["track"].as_u64(), Some(7));
    for clip in clips {
        assert_eq!(clip["start"].as_i64(), Some(0));
        assert_eq!(clip["length"].as_i64(), Some(SONG_TICKS));
    }

    let audio = project["audio_clips"].as_array().expect("audio clips");
    assert_eq!(audio.len(), 220);
    for clip in audio {
        let start = clip["start"].as_i64().expect("clip start");
        assert!(
            (0..SONG_TICKS).contains(&start),
            "audio clip starts outside the 8 bars: {start}"
        );
        let track = clip["track"].as_u64().expect("clip track");
        assert!(track < 9, "audio clip uses an unknown track: {track}");
        let path = clip["path"].as_str().expect("clip path");
        assert!(
            path.contains(r"samples\") || path.contains("samples/"),
            "audio clip is not from the sample library: {path}"
        );
        assert!(
            !path.contains("FL Studio") && !path.contains("Image-Line"),
            "factory FL content must not be copied into the project: {path}"
        );
    }

    let on_track = |track: u64| {
        audio
            .iter()
            .filter(|clip| clip["track"].as_u64() == Some(track))
            .collect::<Vec<_>>()
    };
    let bass = on_track(0);
    assert_eq!(bass.len(), 20);
    assert_eq!(
        bass.iter()
            .filter(|clip| clip["path"].as_str().unwrap().contains("slide-"))
            .count(),
        4,
        "the beat needs one pitch slide into each chord change"
    );
    for slide in bass
        .iter()
        .filter(|clip| clip["path"].as_str().unwrap().contains("slide-"))
    {
        assert_eq!(
            slide["start"].as_i64().unwrap() % BAR,
            288,
            "the slide must lead into the next bar"
        );
    }
    for root in ["e", "c", "g", "d"] {
        assert!(
            bass.iter().any(|clip| clip["path"]
                .as_str()
                .unwrap()
                .ends_with(&format!("tuned-808-{root}.wav"))),
            "the 808 never plays the {root} root"
        );
    }
    for name in [
        "slide-e-c.wav",
        "slide-c-g.wav",
        "slide-g-d.wav",
        "slide-d-e.wav",
    ] {
        assert!(
            bass.iter()
                .any(|clip| clip["path"].as_str().unwrap().ends_with(name)),
            "the beat is missing {name}"
        );
    }

    assert_eq!(on_track(1).len(), 18, "kick count");
    let snare = on_track(2);
    assert_eq!(snare.len(), 20);
    assert_eq!(
        snare
            .iter()
            .filter(|clip| matches!(clip["start"].as_i64().unwrap() % BAR, 96 | 288))
            .count(),
        16,
        "the snare must hit beats 2 and 4 in every bar"
    );
    let clap = on_track(3);
    assert_eq!(clap.len(), 16);
    assert_eq!(
        clap.iter()
            .filter(|clip| matches!(clip["start"].as_i64().unwrap() % BAR, 99 | 291))
            .count(),
        16,
        "the clap must layer beats 2 and 4 in every bar"
    );
    let hats = on_track(4);
    assert_eq!(hats.len(), 122, "hat count, including the rolls");
    for bar in [3_i64, 7] {
        let roll = hats
            .iter()
            .filter(|clip| {
                let tick = clip["start"].as_i64().unwrap();
                let position = tick - bar * BAR;
                (288..384).contains(&position) && (position - 288) % 8 == 0
            })
            .count();
        assert!(
            roll >= 12,
            "bar {} has no 12-step hat roll: {roll}",
            bar + 1
        );
    }
    let mut hat_gains = hats
        .iter()
        .map(|clip| clip["gain"].as_f64().unwrap().to_bits())
        .collect::<Vec<_>>();
    hat_gains.sort_unstable();
    hat_gains.dedup();
    assert!(
        hat_gains.len() >= 8,
        "the hats have too little velocity variation: {} levels",
        hat_gains.len()
    );
    assert_eq!(on_track(5).len(), 16, "perc count");
    assert_eq!(on_track(6).len(), 0);
    assert_eq!(on_track(7).len(), 0);
    assert_eq!(on_track(8).len(), 8, "one sampled stab per bar");

    let pattern = |name: &str| {
        project["patterns"]
            .as_array()
            .unwrap()
            .iter()
            .find(|pattern| pattern["name"].as_str() == Some(name))
            .unwrap_or_else(|| panic!("missing pattern {name}"))
    };
    let pluck = pattern("Pluck");
    assert_eq!(pluck["length"].as_i64(), Some(SONG_TICKS));
    let notes = pluck["notes"].as_array().expect("pluck notes");
    assert_eq!(notes.len(), 64);
    let e_minor = [0_u64, 2, 4, 6, 7, 9, 11];
    for note in notes {
        let key = note["key"].as_u64().expect("note key");
        assert!(
            e_minor.contains(&(key % 12)),
            "the melody left E natural minor at key {key}"
        );
    }
    assert!(notes
        .iter()
        .any(|note| note["key"].as_u64().unwrap() % 12 == 4));
    assert!(notes
        .iter()
        .any(|note| note["key"].as_u64().unwrap() % 12 == 0));

    let pad = pattern("Pad");
    assert_eq!(pad["length"].as_i64(), Some(SONG_TICKS));
    let pad_notes = pad["notes"].as_array().expect("pad notes");
    assert_eq!(pad_notes.len(), 16);
    for note in pad_notes {
        let key = note["key"].as_u64().expect("pad key");
        assert!(e_minor.contains(&(key % 12)));
    }
}

#[test]
#[ignore = "needs the local samples folder outside the repository"]
fn the_saved_project_loads_and_renders_with_local_samples() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/osamason-beat-v2.json");
    let project = Project::load(path).expect("saved project with local samples");
    assert_eq!(project.audio_clips().len(), 220);
    assert_eq!(project.tracks().len(), 9);
    let audio = render_project(
        &project,
        ExportOptions {
            sample_rate: 48_000,
            channels: 2,
            block_frames: 512,
            start_tick: 0,
            end_tick: BAR,
            tail_ms: 0,
            normalize: false,
        },
        Vec::new(),
    )
    .expect("one-bar render from the saved project");
    assert!(audio.peak() > 0.01, "the saved project rendered silence");
}
