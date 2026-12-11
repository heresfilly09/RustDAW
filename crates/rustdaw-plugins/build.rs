//! Build the mock plugin module for the loader integration tests.
//!
//! The fixture is one Rust file with no dependencies, so a direct `rustc`
//! call is enough. Cargo cannot build a `cdylib` as a test dependency, and
//! this keeps the fixture out of the workspace's normal build.

use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let source = manifest.join("tests/fixture/mock_plugin.rs");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let name = format!(
        "{}mock_plugin{}",
        env::consts::DLL_PREFIX,
        env::consts::DLL_SUFFIX
    );
    let target = out.join(name);
    let rustc = env::var("RUSTC").unwrap_or_else(|_| "rustc".to_string());

    let status = Command::new(rustc)
        .arg("--crate-type=cdylib")
        .arg("--edition=2021")
        .arg("-O")
        .arg(&source)
        .arg("-o")
        .arg(&target)
        .status()
        .expect("run rustc for the mock plugin");
    assert!(status.success(), "the mock plugin did not build");

    println!("cargo:rustc-env=MOCK_PLUGIN_DLL={}", target.display());
    println!("cargo:rerun-if-changed=tests/fixture/mock_plugin.rs");
}
