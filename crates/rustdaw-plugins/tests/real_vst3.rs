//! Load the real VST3 test module and run audio through it.

use std::path::PathBuf;

use rustdaw_engine::AudioBlock;
use rustdaw_plugins::{probe_module, EntryPoint, PluginKind, ProcessContext, Vst3Instance};

fn module_path() -> PathBuf {
    let exe = std::env::current_exe().expect("test executable path");
    let deps = exe.parent().expect("deps directory");
    let name = format!(
        "{}rustdaw_vst3_fixture{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    let beside_test = deps.join(&name);
    if beside_test.is_file() {
        beside_test
    } else {
        deps.parent().expect("target directory").join(name)
    }
}

#[test]
fn a_real_vst3_dll_loads_and_processes_audio() {
    let path = module_path();
    assert!(
        path.is_file(),
        "the VST3 fixture was not built at {}",
        path.display()
    );

    let exports = probe_module(&path).expect("the fixture exports a VST3 entry point");
    assert!(exports.vst3_factory);
    assert_eq!(
        exports.entry(),
        Some(EntryPoint::Vst3Factory),
        "scan sees the factory"
    );
    assert_eq!(PluginKind::Vst3.extension(), "vst3");

    let mut plugin = Vst3Instance::load_with(&path, 48_000.0, 512).expect("load the real module");
    assert_eq!(plugin.channels(), 2);
    assert!(plugin.is_active());

    let input = AudioBlock::filled(2, 256, 0.8).expect("input block");
    let mut output = AudioBlock::new(2, 256).expect("output block");
    let context = ProcessContext::new(48_000, 256, 0);
    plugin
        .process_block(&context, &input, &mut output)
        .expect("process through the loaded module");

    for channel in 0..2 {
        let samples = output.channel(channel);
        assert!(samples.iter().all(|sample| (*sample - 0.4).abs() < 1e-6));
    }
}
