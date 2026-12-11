//! Out-of-process VST3 load, block processing and cached scanning.
//!
//! The worker binary is built with this package. A real Surge XT effect proves
//! audio crosses the process boundary, and a corrupt module proves a crash
//! stays in the child.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Once;

use rustdaw_engine::AudioBlock;
use rustdaw_plugins::process::ProcessContext;
use rustdaw_plugins::sandbox::{SandboxMode, SandboxPolicy, SandboxedVst3};
use rustdaw_plugins::scan::{scan_dir_cached, ScanOptions};

static NEXT: AtomicUsize = AtomicUsize::new(0);
static WORKER: Once = Once::new();

fn use_built_worker() {
    WORKER.call_once(|| {
        std::env::set_var(
            "RUSTDAW_PLUGIN_WORKER",
            env!("CARGO_BIN_EXE_rustdaw-plugin-worker"),
        );
    });
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> Self {
        let mut path = std::env::temp_dir();
        path.push(format!(
            "rustdaw-sandbox-{}-{}-{name}",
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

fn surge_effects() -> PathBuf {
    PathBuf::from(r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3")
}

fn surge_root() -> PathBuf {
    PathBuf::from(r"C:\Program Files\Common Files\VST3")
}

fn peak(block: &AudioBlock) -> f32 {
    (0..block.channels())
        .flat_map(|channel| block.channel(channel).iter())
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
}

#[cfg(windows)]
#[test]
fn a_sandboxed_effect_processes_audio_in_the_worker() {
    use_built_worker();
    let path = surge_effects();
    assert!(path.is_dir(), "Surge XT Effects is missing");
    let mut sandbox = SandboxedVst3::spawn(
        &path,
        48_000,
        512,
        2,
        SandboxPolicy::new(SandboxMode::SharedMemory),
    )
    .unwrap();
    assert_eq!(sandbox.shape(), (2, 512));
    assert!(!sandbox.failed());

    let mut input = AudioBlock::new(2, 512).unwrap();
    for channel in 0..2 {
        let samples = input.channel_mut(channel);
        for (frame, sample) in samples.iter_mut().enumerate() {
            *sample = (std::f32::consts::TAU * 220.0 * frame as f32 / 48_000.0).sin() * 0.4;
        }
    }
    let mut output = AudioBlock::new(2, 512).unwrap();
    let mut heard = 0.0_f32;
    for block in 0..4 {
        let context = ProcessContext::new(48_000, 512, block * 512);
        sandbox
            .process_block(&context, &input, &mut output)
            .unwrap();
        heard = heard.max(peak(&output));
    }
    println!("sandboxed effect peak {heard:.4}");
    assert!(heard > 0.01, "the child plugin returned silence");
}

#[cfg(windows)]
#[test]
fn a_corrupt_module_ends_only_the_worker() {
    use_built_worker();
    let temp = TempDir::new("corrupt");
    let path = temp.path().join("corrupt.vst3");
    fs::write(&path, b"not a native module").unwrap();
    let error = match SandboxedVst3::spawn(
        &path,
        48_000,
        512,
        2,
        SandboxPolicy::new(SandboxMode::SharedMemory),
    ) {
        Ok(_) => panic!("a corrupt module loaded"),
        Err(error) => error,
    };
    println!("corrupt load returned: {error}");
    assert!(error.to_string().contains("worker"));
}

#[cfg(windows)]
#[test]
fn the_scan_finds_surge_xt_and_reuses_the_cache() {
    use_built_worker();
    let root = surge_root();
    assert!(root.is_dir(), "the VST3 folder is missing");
    let temp = TempDir::new("cache");
    let cache = temp.path().join("plugins.json");
    let first = scan_dir_cached(&root, ScanOptions::default(), &cache).unwrap();
    assert!(
        first
            .plugins
            .iter()
            .any(|plugin| plugin.name == "Surge XT" && plugin.path.extension().is_some()),
        "Surge XT is not in {:?}",
        first
            .plugins
            .iter()
            .map(|plugin| &plugin.name)
            .collect::<Vec<_>>()
    );
    assert!(cache.is_file());
    let second = scan_dir_cached(&root, ScanOptions::default(), &cache).unwrap();
    assert_eq!(second.plugins, first.plugins);
    assert_eq!(second.cache_hits, second.plugins.len());
    assert_eq!(second.probes, 0);
}

#[cfg(windows)]
#[test]
fn a_changed_bundle_module_is_probed_again() {
    use_built_worker();
    let temp = TempDir::new("bundle-cache");
    let module = temp
        .path()
        .join("gain.vst3")
        .join("Contents")
        .join("x86_64-win")
        .join("gain.vst3");
    fs::create_dir_all(module.parent().unwrap()).unwrap();
    fs::write(&module, b"first module").unwrap();
    let cache = temp.path().join("cache.json");
    let first = scan_dir_cached(temp.path(), ScanOptions::default(), &cache).unwrap();
    assert_eq!(first.probes, 1);
    let second = scan_dir_cached(temp.path(), ScanOptions::default(), &cache).unwrap();
    assert_eq!(second.cache_hits, 1);
    assert_eq!(second.probes, 0);

    fs::write(&module, b"a different module body").unwrap();
    let third = scan_dir_cached(temp.path(), ScanOptions::default(), &cache).unwrap();
    assert_eq!(third.probes, 1, "the bundle change was not probed");
    assert_eq!(third.cache_hits, 0);
}

#[cfg(windows)]
#[test]
fn a_corrupt_module_is_recorded_without_a_host_crash() {
    use_built_worker();
    let temp = TempDir::new("scan-corrupt");
    fs::write(temp.path().join("broken.vst3"), b"broken").unwrap();
    let cache = temp.path().join("cache.json");
    let scan = scan_dir_cached(temp.path(), ScanOptions::default(), &cache).unwrap();
    assert_eq!(scan.plugins.len(), 1);
    assert_eq!(scan.plugins[0].entry, None);
    assert_eq!(scan.probes, 1);
}
