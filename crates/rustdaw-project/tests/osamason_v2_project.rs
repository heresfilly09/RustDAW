use std::collections::HashSet;
use std::path::Path;

use rustdaw_project::{render_project, write_wav, ExportOptions, Project, RenderedAudio, WavDepth};
use serde_json::Value;

const BAR: i64 = 384;
const FULL_START: i64 = 2 * BAR;
const SONG: i64 = 8 * BAR;

fn project_json() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/osamason-beat-v2.json");
    let text = std::fs::read_to_string(path).expect("read the v2 project");
    serde_json::from_str(&text).expect("v2 project json")
}

fn pattern<'a>(project: &'a Value, name: &str) -> &'a Value {
    project["patterns"]
        .as_array()
        .expect("patterns")
        .iter()
        .find(|pattern| pattern["name"] == name)
        .unwrap_or_else(|| panic!("pattern {name}"))
}

fn notes<'a>(project: &'a Value, name: &str) -> Vec<&'a Value> {
    pattern(project, name)["notes"]
        .as_array()
        .expect("notes")
        .iter()
        .collect()
}

fn track<'a>(project: &'a Value, name: &str) -> &'a Value {
    project["tracks"]
        .as_array()
        .expect("tracks")
        .iter()
        .find(|track| track["name"] == name)
        .unwrap_or_else(|| panic!("track {name}"))
}

fn start(note: &Value) -> i64 {
    note["start"].as_i64().expect("note start")
}

fn key(note: &Value) -> u8 {
    note["key"].as_u64().expect("note key") as u8
}

fn file_name(path: &str) -> &str {
    Path::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .expect("sample file name")
}

fn root_for_bar(bar: i64) -> u8 {
    match bar {
        2 | 3 => 28,
        4 | 5 => 24,
        6 | 7 => 31,
        _ => panic!("bar {bar} has no 808 root"),
    }
}

fn kit<'a>(project: &'a Value, track_name: &str) -> &'a Value {
    let kit = &track(project, track_name)["sample_kit"];
    assert!(kit.is_object(), "{track_name} has a sample kit");
    kit
}

fn pad_files(project: &Value, track_name: &str) -> HashSet<String> {
    kit(project, track_name)["pads"]
        .as_array()
        .expect("pads")
        .iter()
        .map(|pad| file_name(pad["path"].as_str().expect("pad path")).to_string())
        .collect()
}

#[test]
fn the_v2_project_uses_the_new_sample_kits_and_arrangement() {
    let project = project_json();
    assert_eq!(project["tempo"][0]["tick"].as_i64(), Some(0));
    assert_eq!(project["tempo"][0]["bpm"].as_f64(), Some(147.0));
    assert_eq!(project["time_signatures"][0]["numerator"].as_u64(), Some(4));
    assert_eq!(
        project["time_signatures"][0]["denominator"].as_u64(),
        Some(4)
    );
    assert_eq!(project["sample_rate"].as_u64(), Some(48_000));
    assert_eq!(project["tracks"].as_array().unwrap().len(), 7);
    assert_eq!(project["patterns"].as_array().unwrap().len(), 7);
    assert_eq!(project["clips"].as_array().unwrap().len(), 7);
    assert!(project["audio_clips"].as_array().unwrap().is_empty());
    assert_eq!(project["loop_points"]["start"].as_i64(), Some(0));
    assert_eq!(project["loop_points"]["end"].as_i64(), Some(SONG));
    assert_eq!(project["loop_points"]["enabled"].as_bool(), Some(true));
    assert_eq!(project["mixer"]["channels"].as_array().unwrap().len(), 7);

    let names = ["808", "Kick", "Snare", "Clap", "Hats", "Percs", "Pluck"];
    for (index, name) in names.iter().enumerate() {
        let track = track(&project, name);
        assert_eq!(track["id"].as_u64(), Some(index as u64 + 1));
        let instrument = if *name == "Pluck" { "fm" } else { "sampler" };
        assert_eq!(track["instrument"].as_str(), Some(instrument));
        assert_eq!(track["sample_kit"].is_object(), *name != "Pluck");
    }

    let bass = pad_files(&project, "808");
    assert_eq!(bass.len(), 4);
    for file in [
        "tuned-808-e.wav",
        "tuned-808-c.wav",
        "tuned-808-g.wav",
        "808-c-slide.wav",
    ] {
        assert!(bass.contains(file), "808 kit needs {file}");
    }
    assert_eq!(
        pad_files(&project, "Kick"),
        HashSet::from(["808 Kick.wav".to_string()])
    );
    assert_eq!(
        pad_files(&project, "Snare"),
        HashSet::from(["Smigen Snare 1.wav".to_string()])
    );
    assert_eq!(
        pad_files(&project, "Clap"),
        HashSet::from(["Grv Snareclap 16.wav".to_string()])
    );
    assert_eq!(
        pad_files(&project, "Hats"),
        HashSet::from(["hat-closed.wav".to_string(), "808 OH.wav".to_string()])
    );
    assert_eq!(
        pad_files(&project, "Percs"),
        HashSet::from(["musicradar-Rimshot_01.wav".to_string()])
    );
    for name in ["808", "Kick", "Snare", "Clap", "Hats", "Percs"] {
        for pad in kit(&project, name)["pads"].as_array().unwrap() {
            let path = pad["path"].as_str().unwrap();
            assert!(
                path.replace('\\', "/").contains("/samples/"),
                "{name} pad is outside samples: {path}"
            );
        }
    }

    for clip in project["clips"].as_array().unwrap() {
        assert_eq!(clip["start"].as_i64(), Some(0));
        assert_eq!(clip["length"].as_i64(), Some(SONG));
        assert_eq!(clip["offset"].as_i64(), Some(0));
        assert!(clip["track"].as_u64().unwrap() < 7);
        assert!(clip["pattern"].as_u64().unwrap() >= 1);
    }

    let bass = notes(&project, "808");
    assert_eq!(bass.len(), 15);
    let mut bass_ticks = Vec::new();
    for note in &bass {
        let at = start(note);
        assert!(at >= FULL_START);
        let bar = at / BAR;
        let in_bar = at % BAR;
        match in_bar {
            0 | 168 => {
                assert_eq!(key(note), root_for_bar(bar));
                bass_ticks.push(at);
            }
            288 => {
                assert_eq!(key(note), 40, "transition slide");
                assert!(matches!(bar, 3 | 5 | 7));
                bass_ticks.push(at);
            }
            _ => panic!("unexpected 808 tick {at}"),
        }
    }
    let kick = notes(&project, "Kick");
    assert_eq!(kick.len(), 15);
    let mut kick_ticks = Vec::new();
    for note in &kick {
        assert_eq!(key(note), 36);
        assert!(start(note) >= FULL_START);
        kick_ticks.push(start(note));
    }
    bass_ticks.sort_unstable();
    kick_ticks.sort_unstable();
    assert_eq!(bass_ticks, kick_ticks, "808 roots follow the kick");

    for name in ["Snare", "Clap"] {
        let hits = notes(&project, name);
        assert_eq!(hits.len(), 12, "{name} hit count");
        let mut ticks = Vec::new();
        for note in hits {
            let at = start(note);
            assert!(at >= FULL_START);
            assert!(
                matches!(at % BAR, 96 | 288),
                "{name} is off beats 2 and 4: {at}"
            );
            ticks.push(at);
        }
        let mut expected = Vec::new();
        for bar in 2..8 {
            expected.push(bar * BAR + 96);
            expected.push(bar * BAR + 288);
        }
        assert_eq!(ticks, expected, "{name} placement");
    }

    let hats = notes(&project, "Hats");
    assert_eq!(hats.len(), 144);
    assert_eq!(
        hats.iter().filter(|note| start(note) < FULL_START).count(),
        32,
        "two intro bars of 16th hats"
    );
    let open = hats
        .iter()
        .filter(|note| key(note) == 46)
        .map(|note| start(note))
        .collect::<Vec<_>>();
    assert_eq!(open, vec![2 * BAR + 360, 4 * BAR + 360, 6 * BAR + 360]);
    for bar in [3_i64, 7] {
        let fill = hats
            .iter()
            .filter(|note| {
                let at = start(note);
                at >= bar * BAR + 288 && at < (bar + 1) * BAR
            })
            .map(|note| start(note))
            .collect::<Vec<_>>();
        assert_eq!(fill.len(), 12, "bar {} triplet fill", bar + 1);
        for (index, at) in fill.into_iter().enumerate() {
            assert_eq!(at, bar * BAR + 288 + index as i64 * 8);
        }
    }
    let hat_velocities = hats
        .iter()
        .filter(|note| start(note) < FULL_START)
        .map(|note| note["velocity"].as_u64().unwrap())
        .collect::<HashSet<_>>();
    assert!(hat_velocities.len() > 1, "intro velocities vary");

    for note in notes(&project, "Percs") {
        assert_eq!(key(note), 37);
        assert!(start(note) >= FULL_START);
        assert!(matches!(start(note) % BAR, 48 | 240));
    }

    let melody = notes(&project, "Pluck");
    assert_eq!(melody.len(), 64);
    let allowed = HashSet::from([64_u8, 67, 71, 74]);
    for note in &melody {
        assert!(allowed.contains(&key(note)));
    }
    let intro_keys = melody
        .iter()
        .filter(|note| start(note) < FULL_START)
        .map(|note| key(note))
        .collect::<Vec<_>>();
    assert_eq!(
        intro_keys,
        vec![74, 71, 67, 64, 71, 67, 64, 67, 74, 71, 67, 64, 71, 67, 64, 67]
    );
    assert!(melody
        .iter()
        .filter(|note| start(note) < FULL_START)
        .all(|note| note["velocity"].as_u64().unwrap() < 80));
}

fn temp_path(extension: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "rustdaw-v2-test-{}-{}.{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        extension
    ))
}

#[test]
fn sample_kits_render_the_full_arrangement_without_local_files() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/osamason-beat-v2.json");
    let mut project = Project::load(path).expect("load the v2 project");
    let fixture = temp_path("wav");
    let frames = 9_600;
    let samples = (0..frames)
        .map(|frame| (std::f32::consts::TAU * 220.0 * frame as f32 / 48_000.0).sin() * 0.5)
        .collect();
    write_wav(
        &fixture,
        &RenderedAudio {
            sample_rate: 48_000,
            channels: 1,
            frames,
            samples,
        },
        WavDepth::Int16,
    )
    .expect("write the sample fixture");
    for index in 0..project.tracks().len() {
        if let Some(track) = project.track_mut(index) {
            if let Some(kit) = &mut track.sample_kit {
                for pad in &mut kit.pads {
                    pad.path = fixture.to_string_lossy().into_owned();
                }
            }
        }
    }
    let audio = render_project(
        &project,
        ExportOptions {
            sample_rate: 48_000,
            channels: 2,
            block_frames: 512,
            start_tick: 0,
            end_tick: SONG,
            tail_ms: 2_500,
            normalize: false,
        },
        Vec::new(),
    )
    .expect("render the sample-backed project");
    assert!(audio.seconds() >= 15.0);
    assert!(audio.peak() > 0.2);
    std::fs::remove_file(fixture).expect("remove the sample fixture");
}

#[test]
#[ignore = "renders local samples from C:\\Users\\user\\RustDAW\\samples"]
fn the_saved_project_renders_from_the_local_samples() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/osamason-beat-v2.json");
    let project = Project::load(path).expect("load the v2 project");
    assert_eq!(project.tracks().len(), 7);
    assert!(project.audio_clips().is_empty());
    let audio = render_project(
        &project,
        ExportOptions {
            sample_rate: 48_000,
            channels: 2,
            block_frames: 512,
            start_tick: 0,
            end_tick: SONG,
            tail_ms: 2_500,
            normalize: false,
        },
        Vec::new(),
    )
    .expect("render the local sample kits");
    assert!(audio.seconds() >= 15.0);
    assert!(audio.peak() > 0.2);
}
