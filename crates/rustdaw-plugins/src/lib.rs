#![deny(unsafe_op_in_unsafe_fn)]
//! Plugin Host layers from `reference-engine.dll`.
//!
//! The crate keeps the reference boundaries: a format scanner that probes
//! native modules, a block processor chain, a real VST3 loader, a CLAP
//! factory, a parameter queue, a state container, a bridge sandbox and an
//! editor host.
//!
//! The scanner and the VST3 loader open native modules, so unsafe code stays
//! at the boundary: `vst3.rs` holds every raw pointer and vtable call, and
//! `scan::probe_module` reads the export table. The rest of the crate is safe.
//!
//! See `docs/re-notes/07-plugin-host.md`.

pub mod async_host;
pub mod clap;
pub mod gui;
pub mod host;
pub mod param;
pub mod process;
pub mod sandbox;
pub mod scan;
pub mod state;
pub mod view_window;
pub mod vst3;

pub use async_host::AsyncSandboxedVst3;
pub use clap::{
    ClapEntry, ClapFeature, ClapPlugin, ClapPluginInfo, ClapProcessor, ClapRegistry, ClapVersion,
};
#[cfg(windows)]
pub use gui::GenericEditorWindow;
pub use gui::{EditorHost, EditorSize, EditorState, GenericEditor, PluginEditor};
pub use host::HostedPlugin;
pub use param::{
    AutomationLane, ParamChange, ParamInfo, ParamQueue, ParamSet, TimelineParamAutomation,
};
pub use process::{Chain, PluginProcessor, ProcessContext, Vst3Instrument};
pub use sandbox::{
    worker_binary, BridgeChannel, BridgeKind, BridgeMessage, Sandbox, SandboxMode, SandboxPolicy,
    SandboxState, SandboxedVst3,
};
pub use scan::{
    default_cache_path, default_vst3_root, identify, inner_module, probe_module, scan_dir,
    scan_dir_cached, scan_dirs, CachedScan, EntryPoint, ModuleExports, PluginInfo, PluginKind,
    ScanOptions,
};
pub use state::{ByteStream, PluginState, SeekMode, StateContainer, StateEntry};
#[cfg(windows)]
pub use view_window::{Vst3EditorHost, Vst3EditorWindow};
pub use vst3::{Vst3Instance, Vst3MidiNote, Vst3ParamInfo};

use core::fmt;

/// A plugin host error. It names the failed layer and the invalid value.
#[derive(Debug, Clone, PartialEq)]
pub enum PluginError {
    /// A path or file name does not name a supported plugin.
    InvalidKind(String),
    /// Two blocks must have the same shape.
    ShapeMismatch {
        /// Expected channels.
        expected_channels: usize,
        /// Expected frames.
        expected_frames: usize,
        /// Actual channels.
        actual_channels: usize,
        /// Actual frames.
        actual_frames: usize,
    },
    /// A parameter index is not in the set.
    InvalidParam {
        /// Requested parameter.
        id: u32,
    },
    /// A chain stage index is not in the chain.
    InvalidStage(usize),
    /// A parameter id is already in the set.
    DuplicateParam {
        /// Repeated id.
        id: u32,
    },
    /// A value is NaN or infinite.
    InvalidValue,
    /// An automation offset is outside the block.
    InvalidOffset {
        /// Requested offset.
        offset: usize,
        /// Block length.
        frames: usize,
    },
    /// A parameter range is empty or not finite.
    InvalidRange {
        /// Lower bound.
        min: f32,
        /// Upper bound.
        max: f32,
    },
    /// A path does not exist or is not a directory.
    NotFound(String),
    /// The plugin instance is not active.
    NotActive,
    /// The audio block layer refused a block.
    Block(String),
    /// A CLAP factory or descriptor breaks the ABI rules.
    Clap(String),
    /// A state blob has a bad magic, version or length.
    BadState(String),
    /// A state blob is larger than the host allows.
    StateTooLarge {
        /// Blob size.
        bytes: usize,
        /// Allowed size.
        limit: usize,
    },
    /// The sandbox bridge refused a message or stopped.
    Sandbox(String),
    /// A native module did not load or does not export an entry point.
    Module(String),
    /// A VST3 object returned an error, or the ABI contract broke.
    Ffi(String),
    /// The editor host refused a change.
    Editor(String),
    /// A file operation failed.
    Io(String),
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidKind(value) => write!(f, "invalid plugin kind: {value}"),
            Self::ShapeMismatch {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            } => write!(
                f,
                "block shape {actual_channels}x{actual_frames} does not match {expected_channels}x{expected_frames}"
            ),
            Self::InvalidParam { id } => write!(f, "parameter {id} is not in the set"),
            Self::InvalidStage(index) => write!(f, "chain stage {index} is not in the chain"),
            Self::DuplicateParam { id } => write!(f, "parameter {id} is already in the set"),
            Self::InvalidValue => f.write_str("value is not finite"),
            Self::InvalidOffset { offset, frames } => {
                write!(f, "offset {offset} is outside {frames} frames")
            }
            Self::InvalidRange { min, max } => write!(f, "invalid parameter range {min}..{max}"),
            Self::NotFound(path) => write!(f, "not found: {path}"),
            Self::NotActive => f.write_str("plugin instance is not active"),
            Self::Block(message) => write!(f, "audio block error: {message}"),
            Self::Clap(message) => write!(f, "CLAP error: {message}"),
            Self::BadState(message) => write!(f, "bad plugin state: {message}"),
            Self::StateTooLarge { bytes, limit } => {
                write!(f, "state of {bytes} bytes is larger than {limit}")
            }
            Self::Sandbox(message) => write!(f, "sandbox error: {message}"),
            Self::Module(message) => write!(f, "module error: {message}"),
            Self::Ffi(message) => write!(f, "VST3 error: {message}"),
            Self::Editor(message) => write!(f, "editor error: {message}"),
            Self::Io(message) => write!(f, "file error: {message}"),
        }
    }
}

impl From<rustdaw_engine::EngineError> for PluginError {
    fn from(error: rustdaw_engine::EngineError) -> Self {
        match error {
            rustdaw_engine::EngineError::ShapeMismatch {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            } => Self::ShapeMismatch {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            },
            other => Self::Block(other.to_string()),
        }
    }
}

impl std::error::Error for PluginError {}
