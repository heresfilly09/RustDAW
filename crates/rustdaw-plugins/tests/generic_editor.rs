//! The generic editor is driven by a real VST3 parameter list.

#[cfg(windows)]
use std::path::PathBuf;

#[cfg(windows)]
use rustdaw_plugins::gui::{GenericEditor, GenericEditorWindow};
#[cfg(windows)]
use rustdaw_plugins::Vst3Instance;

#[cfg(windows)]
fn surge_effects() -> PathBuf {
    PathBuf::from(r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3")
}

#[cfg(windows)]
#[test]
fn generic_editor_reads_and_writes_surge_parameters() {
    let path = surge_effects();
    assert!(path.is_dir(), "Surge XT Effects is missing");
    let mut plugin = Vst3Instance::load_with(&path, 48_000.0, 512).unwrap();
    let parameters = plugin.parameters().to_vec();
    assert!(!parameters.is_empty(), "Surge XT has no parameters");

    let mut editor = GenericEditor::new("Surge XT Effects", &parameters);
    assert_eq!(editor.len(), parameters.len());
    assert_eq!(editor.plugin(), "Surge XT Effects");
    assert!(!editor.value_text(0).is_empty());

    let index = parameters
        .iter()
        .position(|parameter| parameter.steps == 0)
        .unwrap_or(0);
    editor.set_value(index, 0.42).unwrap();
    assert_eq!(editor.drain_changes().len(), 1);
    editor.set_value(index, 0.42).unwrap();
    let applied = editor.apply_pending(&mut plugin).unwrap();
    assert_eq!(applied, 1);
    editor.refresh(&plugin);
    let value = editor.parameters()[index].value;
    assert!(
        (value - 0.42).abs() < 0.02,
        "the live controller returned {value}"
    );
    println!(
        "generic editor: {} parameters, id {} at {value}",
        editor.len(),
        editor.parameters()[index].id
    );
}

#[cfg(windows)]
#[test]
#[ignore = "opens a real native window; run manually"]
fn a_native_generic_editor_window_opens_and_closes() {
    let path = surge_effects();
    assert!(path.is_dir(), "Surge XT Effects is missing");
    let plugin = Vst3Instance::load_with(&path, 48_000.0, 512).unwrap();
    let editor = GenericEditor::new("Surge XT Effects", plugin.parameters());
    let mut window = GenericEditorWindow::open_live(editor, plugin).unwrap();
    assert!(window.plugin().is_some());
    assert!(window.is_open());
    assert_ne!(window.hwnd(), 0);
    window.close();
    window.run();
    assert!(!window.is_open());
}
