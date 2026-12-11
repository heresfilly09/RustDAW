//! Play a sine through a real VST3 module and the default output.
//!
//! `cargo run -p rustdaw-plugins --example plugin_output` loads the built-in
//! test module. Pass a `.vst3` bundle or module path to use another plugin:
//!
//! `cargo run -p rustdaw-plugins --example plugin_output -- <path>`

use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use rustdaw_engine::{AudioBlock, CpalDevice};
use rustdaw_plugins::{ProcessContext, Vst3Instance};

fn fixture_path() -> PathBuf {
    let exe = std::env::current_exe().expect("example executable path");
    let target = exe
        .parent()
        .and_then(std::path::Path::parent)
        .expect("target directory");
    target.join("deps").join(format!(
        "{}rustdaw_vst3_fixture{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    ))
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(fixture_path);
    let config = CpalDevice::default_config()?;
    let mut plugin =
        Vst3Instance::load_with(&path, f64::from(config.sample_rate), config.block_frames)?;
    if plugin.channels() != config.channels {
        return Err(format!(
            "plugin has {} channels, the device has {}",
            plugin.channels(),
            config.channels
        )
        .into());
    }
    println!(
        "loaded {} for {} channels at {} Hz through a real CPAL device",
        path.display(),
        plugin.channels(),
        config.sample_rate
    );

    let mut input = AudioBlock::new(config.channels, config.block_frames)?;
    let mut output = AudioBlock::new(config.channels, config.block_frames)?;
    let mut phase = 0.0_f32;
    let step = core::f32::consts::TAU * 440.0 / config.sample_rate as f32;
    let mut start_sample = 0_u64;
    let stream = CpalDevice::open_default(config, move |block| {
        for frame in 0..config.block_frames {
            let sample = phase.sin() * 0.25;
            phase = (phase + step) % core::f32::consts::TAU;
            for channel in 0..config.channels {
                input.channel_mut(channel)[frame] = sample;
            }
        }
        let context = ProcessContext::new(config.sample_rate, config.block_frames, start_sample);
        start_sample = start_sample.saturating_add(config.block_frames as u64);
        if plugin.process_block(&context, &input, &mut output).is_err() {
            block.clear();
            return;
        }
        let _ = block.copy_from(&output);
    })?;
    thread::sleep(Duration::from_millis(1_100));
    drop(stream);
    println!("plugin output finished");
    Ok(())
}
