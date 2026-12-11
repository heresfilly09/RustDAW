//! A worker that stops answering must not block the host forever.

use std::path::PathBuf;
use std::sync::Once;
use std::time::{Duration, Instant};

use rustdaw_engine::AudioBlock;
use rustdaw_plugins::process::ProcessContext;
use rustdaw_plugins::sandbox::{SandboxMode, SandboxPolicy, SandboxedVst3};

static WORKER: Once = Once::new();

fn surge_effects() -> PathBuf {
    PathBuf::from(r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3")
}

#[cfg(windows)]
#[test]
fn a_hung_worker_is_killed_by_the_block_timeout() {
    WORKER.call_once(|| {
        std::env::set_var(
            "RUSTDAW_PLUGIN_WORKER",
            env!("CARGO_BIN_EXE_rustdaw-plugin-worker"),
        );
    });
    let path = surge_effects();
    assert!(path.is_dir(), "Surge XT Effects is missing");
    std::env::set_var("RUSTDAW_PLUGIN_WORKER_HANG_MS", "5000");
    let mut sandbox = SandboxedVst3::spawn(
        &path,
        48_000,
        512,
        2,
        SandboxPolicy::new(SandboxMode::SharedMemory).with_timeouts(500, 150),
    )
    .unwrap();
    std::env::remove_var("RUSTDAW_PLUGIN_WORKER_HANG_MS");

    let input = AudioBlock::filled(2, 512, 0.1).unwrap();
    let mut output = AudioBlock::new(2, 512).unwrap();
    let started = Instant::now();
    let error = sandbox
        .process_block(&ProcessContext::new(48_000, 512, 0), &input, &mut output)
        .expect_err("a hung worker returned a block");
    let elapsed = started.elapsed();
    println!("hung worker failed in {:?}: {error}", elapsed);
    assert!(elapsed < Duration::from_secs(2));
    assert!(sandbox.failed());
}
