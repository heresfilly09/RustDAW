//! The async sandbox returns from every block without waiting for the child.

use std::path::PathBuf;
use std::sync::Once;
use std::time::{Duration, Instant};

use rustdaw_engine::AudioBlock;
use rustdaw_plugins::process::ProcessContext;
use rustdaw_plugins::{AsyncSandboxedVst3, PluginProcessor, SandboxMode, SandboxPolicy};

static WORKER: Once = Once::new();

fn surge_effects() -> PathBuf {
    PathBuf::from(r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3")
}

#[cfg(windows)]
#[test]
fn an_async_sandbox_processes_a_real_effect_without_blocking() {
    WORKER.call_once(|| {
        std::env::set_var(
            "RUSTDAW_PLUGIN_WORKER",
            env!("CARGO_BIN_EXE_rustdaw-plugin-worker"),
        );
    });
    let path = surge_effects();
    assert!(path.is_dir(), "Surge XT Effects is missing");
    let mut host = AsyncSandboxedVst3::spawn(
        &path,
        48_000,
        512,
        2,
        SandboxPolicy::new(SandboxMode::SharedMemory).with_timeouts(100, 250),
    )
    .unwrap();
    assert_eq!(host.shape(), (2, 512));
    assert!(!host.failed());

    let mut input = AudioBlock::new(2, 512).unwrap();
    for frame in 0..512 {
        let sample = (std::f32::consts::TAU * 440.0 * frame as f32 / 48_000.0).sin() * 0.5;
        input.channel_mut(0)[frame] = sample;
        input.channel_mut(1)[frame] = sample;
    }
    let mut output = AudioBlock::new(2, 512).unwrap();
    let mut peak = 0.0_f32;
    let mut slowest = Duration::ZERO;
    for _ in 0..200 {
        let started = Instant::now();
        host.process_block(&ProcessContext::new(48_000, 512, 0), &input, &mut output)
            .unwrap();
        slowest = slowest.max(started.elapsed());
        peak = peak.max(
            output
                .channel(0)
                .iter()
                .fold(0.0_f32, |peak, sample| peak.max(sample.abs())),
        );
        std::thread::sleep(Duration::from_millis(2));
    }
    println!(
        "async peak {peak:.4}, slowest {slowest:?}, completed {}, dropped {}",
        host.completed_blocks(),
        host.dropped_blocks()
    );
    assert!(host.is_ready());
    assert!(host.completed_blocks() > 20);
    assert!(peak > 0.05, "the effect produced no signal");
    assert!(
        slowest < Duration::from_millis(50),
        "a block waited {slowest:?}"
    );
    assert!(host.latency() >= 512);
    assert!(!host.failed());
}
