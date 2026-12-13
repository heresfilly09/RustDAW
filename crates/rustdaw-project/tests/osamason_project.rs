//! The committed Osamason beat must load and render through built-in sounds.

use std::path::Path;

use rustdaw_project::{render_project, ExportOptions, Project};
use rustdaw_sequencer::BAR_TICKS;

#[test]
fn the_beat_project_loads_and_the_drop_adds_low_end() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../projects/osamason-beat.json");
    let project = Project::load(&path).expect("committed beat project");
    assert_eq!(project.name(), "Osamason Beat");
    assert_eq!(
        project.tempo().points().first().map(|point| point.bpm),
        Some(147.0)
    );
    assert_eq!(project.time_signature().signature_at(0).numerator(), 4);
    assert!(project.loop_points().is_enabled());
    assert_eq!(project.loop_points().end(), 8 * BAR_TICKS);
    assert_eq!(project.bank().len(), 4);
    assert_eq!(project.arrangement().clips().len(), 4);
    assert_eq!(project.tracks().len(), 4);
    assert_eq!(
        project
            .tracks()
            .iter()
            .map(|track| track.instrument.as_str())
            .collect::<Vec<_>>(),
        ["drums", "808", "fm", "pad"]
    );

    let options = ExportOptions {
        sample_rate: 48_000,
        channels: 2,
        block_frames: 512,
        start_tick: 0,
        end_tick: 2 * BAR_TICKS,
        tail_ms: 0,
        normalize: false,
    };
    let intro = render_project(&project, options, Vec::new()).expect("intro render");
    assert!(
        intro.seconds() > 0.9,
        "intro rendered {:.3} s",
        intro.seconds()
    );
    assert!(intro.peak() > 0.01, "intro rendered silence");
    assert!(intro.samples.iter().all(|sample| sample.is_finite()));

    let drop = render_project(
        &project,
        ExportOptions {
            start_tick: 2 * BAR_TICKS,
            end_tick: 4 * BAR_TICKS,
            ..options
        },
        Vec::new(),
    )
    .expect("drop render");
    assert!(
        drop.peak() > intro.peak(),
        "the drop is not louder than the intro"
    );
    assert!(
        low_band_rms(&drop) > 2.0 * low_band_rms(&intro),
        "the 808 did not add low end to the drop"
    );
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
    (sum / count as f64).sqrt()
}
