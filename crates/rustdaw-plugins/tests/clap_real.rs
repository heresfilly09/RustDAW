//! Real CLAP processing through Surge XT Effects.

#![cfg(windows)]

use std::path::PathBuf;

use rustdaw_engine::AudioBlock;
use rustdaw_plugins::clap::ClapPlugin;

fn surge_fx() -> PathBuf {
    PathBuf::from(r"C:\Program Files\Common Files\CLAP\Surge Synth Team\Surge XT Effects.clap")
}

#[test]
fn surge_xt_effects_processes_planar_audio() {
    let path = surge_fx();
    assert!(path.is_file(), "Surge XT Effects CLAP is missing");
    let mut plugin = ClapPlugin::load(&path, 48_000, 512, 2).unwrap();
    assert!(!plugin.name().is_empty());
    assert!(!plugin.id().is_empty());

    let frames = 512;
    let mut input = AudioBlock::new(2, frames).unwrap();
    for frame in 0..frames {
        let sample = (std::f32::consts::TAU * 440.0 * frame as f32 / 48_000.0).sin() * 0.4;
        input.channel_mut(0)[frame] = sample;
        input.channel_mut(1)[frame] = sample;
    }
    let mut output = AudioBlock::new(2, frames).unwrap();
    let mut changed = false;
    for block in 0..16 {
        plugin.process_block(&input, &mut output).unwrap();
        for index in 0..frames {
            let value = output.channel(0)[index];
            assert!(
                value.is_finite(),
                "block {block} frame {index} is not finite"
            );
            if (value - input.channel(0)[index]).abs() > 1e-6 {
                changed = true;
            }
        }
    }
    let peak = output
        .channel(0)
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    println!(
        "CLAP {} ({}) peak {peak:.4}, changed {changed}, latency {}",
        plugin.name(),
        plugin.id(),
        plugin.latency()
    );
    assert!(peak > 0.01, "the CLAP plugin returned silence");
    assert!(changed, "the CLAP plugin was a dry pass-through");
}
