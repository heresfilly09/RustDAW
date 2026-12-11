//! Loader tests against the mock module built by `build.rs`.
//!
//! The tests prove that the host can open a real native library, find the
//! VST3 entry point, create the component, start the audio processor and pass
//! planar audio through it. They do not prove that a third-party plugin
//! works: the mock implements the same ABI subset the host calls.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use rustdaw_engine::AudioBlock;
use rustdaw_plugins::process::{Chain, PluginProcessor, ProcessContext};
use rustdaw_plugins::scan::{probe_module, scan_dir, EntryPoint, ScanOptions};
use rustdaw_plugins::vst3::Vst3Instance;

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "rustdaw-plugins-module-{}-{}-{name}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The mock module path from the build script, with a search fallback.
fn mock_module() -> PathBuf {
    if let Some(path) = option_env!("MOCK_PLUGIN_DLL") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return path;
        }
    }
    let exe = std::env::current_exe().expect("test binary path");
    let profile = exe
        .parent()
        .and_then(Path::parent)
        .expect("test binary lives in target/<profile>/deps");
    let build = profile.join("build");
    if let Ok(entries) = fs::read_dir(&build) {
        for entry in entries.flatten() {
            let candidate = entry.path().join("out").join(format!(
                "{}mock_plugin{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_SUFFIX
            ));
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    panic!("the mock plugin is missing; rebuild the crate");
}

#[test]
fn mock_module_exports_both_entries() {
    let exports = probe_module(&mock_module()).unwrap();
    assert!(exports.vst3_factory);
    assert!(exports.vst2_main);
    assert!(exports.clap_entry);
    assert_eq!(exports.entry(), Some(EntryPoint::Vst3Factory));
}

#[test]
fn scan_probes_a_real_module() {
    let temp = TempDir::new("scan");
    let target = temp.path().join("gain.vst3");
    fs::copy(mock_module(), &target).unwrap();
    let found = scan_dir(temp.path(), ScanOptions::default()).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "gain");
    assert_eq!(found[0].entry, Some(EntryPoint::Vst3Factory));
}

#[test]
fn audio_flows_through_the_mock_gain() {
    let mut instance = Vst3Instance::load(&mock_module()).unwrap();
    assert_eq!(instance.channels(), 2);
    assert_eq!(instance.latency_samples(), 7);
    assert_eq!(instance.tail_samples(), 0);
    assert!(instance.is_active());

    let input = AudioBlock::filled(2, 8, 0.25).unwrap();
    let mut output = AudioBlock::new(2, 8).unwrap();
    instance
        .process(&ProcessContext::new(48_000, 8, 0), &input, &mut output)
        .unwrap();
    assert_eq!(output.channel(0), &[0.5; 8]);
    assert_eq!(output.channel(1), &[0.5; 8]);

    let mono = AudioBlock::filled(1, 8, 0.25).unwrap();
    assert!(instance
        .process(&ProcessContext::new(48_000, 8, 8), &mono, &mut output)
        .is_err());
}

#[test]
fn chain_runs_a_loaded_module() {
    let mut chain = Chain::new(2, 8).unwrap();
    chain
        .add(Vst3Instance::load(&mock_module()).unwrap())
        .unwrap();
    assert_eq!(chain.latency(), 7);
    let input = AudioBlock::filled(2, 8, 0.5).unwrap();
    let mut output = AudioBlock::new(2, 8).unwrap();
    chain
        .process(&ProcessContext::new(48_000, 8, 0), &input, &mut output)
        .unwrap();
    assert_eq!(output.channel(0), &[1.0; 8]);
    assert_eq!(output.channel(1), &[1.0; 8]);
}

#[test]
fn prepare_moves_the_instance_to_a_new_rate() {
    let mut instance = Vst3Instance::load_with(&mock_module(), 44_100.0, 64).unwrap();
    assert_eq!(instance.sample_rate(), 44_100.0);
    instance.prepare(48_000.0, 512).unwrap();
    assert_eq!(instance.sample_rate(), 48_000.0);
    assert_eq!(instance.max_frames(), 512);
    assert!(instance.is_active());
}
