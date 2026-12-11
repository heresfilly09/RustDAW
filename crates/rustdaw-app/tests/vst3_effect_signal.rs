//! Prove that Surge XT Effects changes the signal, not only that it is loud.
//!
//! The live test taps a real device and can pass on a dry signal. This test
//! compares the plugin output with the same input block.

use std::path::PathBuf;

use rustdaw_engine::AudioBlock;
use rustdaw_plugins::process::ProcessContext;
use rustdaw_plugins::Vst3Instance;

fn surge_effects() -> PathBuf {
    PathBuf::from(r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3")
}

fn peak(block: &AudioBlock) -> f32 {
    (0..block.channels())
        .flat_map(|channel| block.channel(channel).iter())
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
}

#[cfg(windows)]
#[test]
fn surge_xt_effect_changes_the_signal() {
    let path = surge_effects();
    assert!(path.is_dir(), "Surge XT Effects is missing");
    let mut plugin = Vst3Instance::load_with(&path, 48_000.0, 512).unwrap();
    let mut input = AudioBlock::new(2, 512).unwrap();
    for channel in 0..2 {
        let samples = input.channel_mut(channel);
        for (frame, sample) in samples.iter_mut().enumerate() {
            *sample = (std::f32::consts::TAU * 220.0 * frame as f32 / 48_000.0).sin() * 0.4;
        }
    }
    let mut output = AudioBlock::new(2, 512).unwrap();
    let mut heard = 0.0_f32;
    let mut difference = 0.0_f32;
    for block in 0..8 {
        let context = ProcessContext::new(48_000, 512, block * 512);
        plugin.process_block(&context, &input, &mut output).unwrap();
        heard = heard.max(peak(&output));
        for channel in 0..2 {
            for (source, wet) in input.channel(channel).iter().zip(output.channel(channel)) {
                difference = difference.max((source - wet).abs());
            }
        }
    }
    println!("effect peak {heard:.4}, largest change {difference:.6}");
    assert!(heard > 0.01, "the effect output was silent");
    assert!(
        difference > 1.0e-4,
        "the effect passed the input unchanged: {difference}"
    );
}
