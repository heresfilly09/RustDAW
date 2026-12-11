//! Save a real Surge XT parameter through the project file and restore it.
//!
//! The test loads the instrument, chooses one automatable parameter, changes
//! it, captures the component and controller state, writes a bincode project,
//! reads it back and applies the saved state to a fresh plugin instance.

use std::path::Path;

use rustdaw_plugins::Vst3Instance;
use rustdaw_project::{PluginReferenceData, Project};

const SURGE: &str = r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3";

#[test]
fn a_vst3_parameter_survives_a_project_round_trip() {
    if !cfg!(windows) {
        eprintln!("skipping: Surge XT path is Windows-only");
        return;
    }
    if !Path::new(SURGE).exists() {
        eprintln!("skipping: Surge XT is not installed");
        return;
    }
    let mut plugin =
        Vst3Instance::load_with(Path::new(SURGE), 48_000.0, 1_024).expect("load Surge XT effects");
    assert!(
        !plugin.parameters().is_empty(),
        "Surge XT exposes no edit-controller parameters"
    );
    let param = plugin
        .parameters()
        .iter()
        .find(|param| param.flags & 1 != 0 && param.flags & 0x12 == 0)
        .or_else(|| plugin.parameters().first())
        .expect("one parameter")
        .clone();
    let old = plugin.parameter(param.id).expect("parameter value");
    let changed = if old > 0.5 { old - 0.25 } else { old + 0.25 };
    plugin
        .set_parameter(param.id, changed)
        .unwrap_or_else(|error| panic!("set parameter {}: {error}", param.id));
    assert!((plugin.parameter(param.id).unwrap() - changed).abs() < 1.0e-9);

    let state = plugin.save_plugin_state().expect("save plugin state");
    assert!(!state.is_empty());
    println!(
        "parameter {} `{}` {old} -> {changed}; state {} bytes",
        param.id,
        param.name,
        state.len()
    );
    drop(plugin);

    let mut project = Project::new("state", 120.0).unwrap();
    project
        .add_plugin(PluginReferenceData {
            id: 1,
            name: "Surge XT".to_string(),
            kind: "vst3".to_string(),
            path: SURGE.to_string(),
            track: Some(1),
            insert: Some(0),
            state: state.clone(),
        })
        .unwrap();
    let bytes = project.to_binary().unwrap();
    let loaded = Project::from_binary(&bytes).unwrap();
    let saved = &loaded.plugins()[0].state;
    assert_eq!(saved, &state);

    let mut restored = Vst3Instance::load_with(Path::new(SURGE), 48_000.0, 1_024)
        .expect("reload Surge XT effects");
    restored
        .load_plugin_state(saved)
        .expect("restore plugin state");
    let value = restored
        .parameter(param.id)
        .expect("restored parameter value");
    assert!(
        (value - changed).abs() < 0.01,
        "parameter {} restored as {value}, expected {changed}",
        param.id
    );
    println!("restored parameter {} at {value}", param.id);
}
