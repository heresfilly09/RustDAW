//! A hung async worker is killed without holding the audio callback.

use std::path::PathBuf;
use std::sync::Once;
use std::time::{Duration, Instant};

use rustdaw_engine::AudioBlock;
use rustdaw_plugins::process::ProcessContext;
use rustdaw_plugins::{AsyncSandboxedVst3, SandboxMode, SandboxPolicy};

static WORKER: Once = Once::new();

fn surge_effects() -> PathBuf {
    PathBuf::from(r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3")
}

#[cfg(windows)]
#[test]
fn an_async_sandbox_kills_a_hung_worker_without_waiting() {
    WORKER.call_once(|| {
        std::env::set_var(
            "RUSTDAW_PLUGIN_WORKER",
            env!("CARGO_BIN_EXE_rustdaw-plugin-worker"),
        );
    });
    std::env::set_var("RUSTDAW_PLUGIN_WORKER_HANG_MS", "5000");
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
    let input = AudioBlock::filled(2, 512, 0.1).unwrap();
    let mut output = AudioBlock::new(2, 512).unwrap();

    let mut slowest = Duration::ZERO;
    let mut error = None;
    for _ in 0..40 {
        let started = Instant::now();
        if let Err(failure) =
            host.process_block(&ProcessContext::new(48_000, 512, 0), &input, &mut output)
        {
            error = Some(failure);
            break;
        }
        slowest = slowest.max(started.elapsed());
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("async hang slowest {slowest:?}, error {error:?}");
    assert!(
        slowest < Duration::from_millis(50),
        "a block waited {slowest:?}"
    );
    let error = error.expect("the hung worker was not stopped");
    assert!(error.to_string().contains("sandbox"));
    assert!(host.failed());
    std::env::remove_var("RUSTDAW_PLUGIN_WORKER_HANG_MS");
}
