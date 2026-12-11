//! Load real VST3 modules and run audio through them.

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

#[cfg(windows)]
fn surge_xt_effects_path() -> PathBuf {
    PathBuf::from(r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3")
}

#[cfg(windows)]
#[test]
fn surge_xt_effects_processes_non_silent_audio() {
    let path = surge_xt_effects_path();
    assert!(
        path.is_dir(),
        "Surge XT Effects is not installed at {}; install Surge XT 1.3.4 before running this test",
        path.display()
    );

    let mut plugin = Vst3Instance::load_with(&path, 48_000.0, 512)
        .unwrap_or_else(|error| panic!("load {}: {error}", path.display()));
    assert_eq!(plugin.channels(), 2);
    assert!(plugin.is_active());

    let mut input = AudioBlock::new(2, 512).expect("input block");
    let mut output = AudioBlock::new(2, 512).expect("output block");
    let step = std::f32::consts::TAU * 440.0 / 48_000.0;
    for frame in 0..512 {
        let sample = (frame as f32 * step).sin() * 0.25;
        for channel in 0..2 {
            input.channel_mut(channel)[frame] = sample;
        }
    }

    let context = ProcessContext::new(48_000, 512, 0);
    plugin
        .process_block(&context, &input, &mut output)
        .expect("process through Surge XT Effects");
    let heard = (0..2).fold(0.0_f32, |peak, channel| {
        output
            .channel(channel)
            .iter()
            .fold(peak, |peak, sample| peak.max(sample.abs()))
    });

    println!("Surge XT Effects peak {heard:.4}");
    assert!(heard.is_finite(), "Surge XT produced a non-finite sample");
    assert!(heard > 1e-5, "Surge XT Effects was silent: {heard}");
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
