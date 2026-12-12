//! CLAP plugin discovery and registry.
//!
//! CLAP is a C ABI, not COM. The module exports one symbol, `clap_entry`, and
//! the host reads its factory table. The reference has `TCLAPPlugin` (2504 B,
//! 119 slots, unit `CLAPPlug`) with 32 overrides of `TBaseAudioPlugin`, a
//! nested `TCLAPPlugin.TEventList` (40 B), `TCLAPPluginEditor` (128 B) and
//! `TPluginFormatCLAP` (48 B). The strings `CLAP (fx)`, `CLAP (gen)`,
//! `CLAP plugin failed loading: ` and `CLAP plugin failed init function: `
//! name the failure points. `kernel32.dll!GetProcAddress` is imported, so the
//! entry symbol is resolved at run time.
//!
//! See `07-plugin-host.md` section 3.

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::Path;
use std::ptr;

use libloading::Library;
use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::PluginError;

/// The one exported symbol of a CLAP module.
pub const ENTRY_SYMBOL: &str = "clap_entry";

/// A loaded CLAP effect, ready for an engine insert chain.
pub struct ClapProcessor {
    plugin: ClapPlugin,
}

impl ClapProcessor {
    /// Load one CLAP audio effect at a fixed block shape.
    pub fn load(
        path: impl AsRef<Path>,
        sample_rate: u32,
        frames: usize,
        channels: usize,
    ) -> Result<Self, PluginError> {
        Ok(Self {
            plugin: ClapPlugin::load(path, sample_rate, frames, channels)?,
        })
    }

    /// The loaded plugin.
    pub const fn plugin(&self) -> &ClapPlugin {
        &self.plugin
    }
}

impl Processor for ClapProcessor {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        if inputs.len() != 1 {
            return Err(EngineError::InputCount {
                expected: 1,
                actual: inputs.len(),
            });
        }
        self.plugin
            .process_block(&inputs[0], output)
            .map_err(|error| EngineError::Processor(error.to_string()))
    }

    fn latency(&self) -> u32 {
        self.plugin.latency()
    }

    fn name(&self) -> &str {
        "clap"
    }
}

// A loaded CLAP module is moved from the project thread to one audio thread.
// It is never used from two threads at the same time.
unsafe impl Send for ClapProcessor {}

/// A CLAP ABI version.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct ClapVersion {
    /// Major number. A host and a plugin must share it.
    pub major: u32,
    /// Minor number.
    pub minor: u32,
    /// Revision number.
    pub revision: u32,
}

impl ClapVersion {
    /// Build a version.
    pub const fn new(major: u32, minor: u32, revision: u32) -> Self {
        Self {
            major,
            minor,
            revision,
        }
    }

    /// True when both sides can talk. Only the major number must match.
    pub const fn is_compatible_with(self, host: Self) -> bool {
        self.major == host.major
    }
}

/// The `clap_entry` record of one module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClapEntry {
    /// ABI version written by the plugin.
    pub version: ClapVersion,
}

impl ClapEntry {
    /// The entry symbol.
    pub const fn symbol() -> &'static str {
        ENTRY_SYMBOL
    }

    /// Check the entry against the host version.
    pub fn check(&self, host: ClapVersion) -> Result<(), PluginError> {
        if self.version.is_compatible_with(host) {
            return Ok(());
        }
        Err(PluginError::Clap(format!(
            "ABI {} does not match host {}",
            self.version.major, host.major
        )))
    }
}

/// A plugin role from the CLAP feature list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClapFeature {
    /// A generator.
    Instrument,
    /// An audio effect.
    AudioEffect,
    /// A note effect.
    NoteEffect,
    /// Any other feature string.
    Other(String),
}

impl ClapFeature {
    /// Map a feature string. The match ignores ASCII case.
    pub fn from_name(name: &str) -> Self {
        match name.to_ascii_lowercase().as_str() {
            "instrument" => Self::Instrument,
            "audio-effect" => Self::AudioEffect,
            "note-effect" | "note-detector" => Self::NoteEffect,
            _ => Self::Other(name.to_string()),
        }
    }

    /// Feature string.
    pub fn as_str(&self) -> &str {
        match self {
            Self::Instrument => "instrument",
            Self::AudioEffect => "audio-effect",
            Self::NoteEffect => "note-effect",
            Self::Other(name) => name,
        }
    }

    /// True for a generator.
    pub const fn is_instrument(&self) -> bool {
        matches!(self, Self::Instrument)
    }
}

/// One CLAP plugin descriptor.
#[derive(Clone, Debug, PartialEq)]
pub struct ClapPluginInfo {
    /// Stable plugin id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Vendor name.
    pub vendor: String,
    /// Plugin version.
    pub version: ClapVersion,
    /// Declared features.
    pub features: Vec<ClapFeature>,
}

impl ClapPluginInfo {
    /// Build a descriptor with no features.
    pub fn new(id: impl Into<String>, name: impl Into<String>, vendor: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            vendor: vendor.into(),
            version: ClapVersion::new(1, 0, 0),
            features: Vec::new(),
        }
    }

    /// Add feature names and return the descriptor.
    pub fn with_features(mut self, features: &[&str]) -> Self {
        self.features = features
            .iter()
            .map(|name| ClapFeature::from_name(name))
            .collect();
        self
    }

    /// Check the id and name rules. The host allows ASCII letters, digits,
    /// `-`, `_` and `.` in an id of 1 to 64 bytes.
    pub fn validate(&self) -> Result<(), PluginError> {
        if self.name.trim().is_empty() {
            return Err(PluginError::Clap("plugin name is empty".into()));
        }
        if self.id.is_empty() || self.id.len() > 64 {
            return Err(PluginError::Clap(format!(
                "bad plugin id length: {}",
                self.id.len()
            )));
        }
        if !self
            .id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        {
            return Err(PluginError::Clap(format!("bad plugin id: {}", self.id)));
        }
        Ok(())
    }

    /// True when the plugin is a generator.
    pub fn is_instrument(&self) -> bool {
        self.features.iter().any(ClapFeature::is_instrument)
    }
}

/// A host registry of CLAP descriptors.
#[derive(Debug, Default)]
pub struct ClapRegistry {
    plugins: Vec<ClapPluginInfo>,
}

impl ClapRegistry {
    /// Start an empty registry.
    pub const fn new() -> Self {
        Self {
            plugins: Vec::new(),
        }
    }

    /// Number of plugins.
    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    /// True when the registry is empty.
    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// Add one descriptor. Its id must be valid and unique.
    pub fn add(&mut self, plugin: ClapPluginInfo) -> Result<usize, PluginError> {
        plugin.validate()?;
        if self.plugins.iter().any(|known| known.id == plugin.id) {
            return Err(PluginError::Clap(format!(
                "duplicate plugin id: {}",
                plugin.id
            )));
        }
        self.plugins.push(plugin);
        Ok(self.plugins.len() - 1)
    }

    /// Find one descriptor by id.
    pub fn find(&self, id: &str) -> Option<&ClapPluginInfo> {
        self.plugins.iter().find(|plugin| plugin.id == id)
    }

    /// Find one descriptor by name.
    pub fn find_by_name(&self, name: &str) -> Option<&ClapPluginInfo> {
        self.plugins.iter().find(|plugin| plugin.name == name)
    }

    /// Instruments only.
    pub fn instruments(&self) -> impl Iterator<Item = &ClapPluginInfo> {
        self.plugins.iter().filter(|plugin| plugin.is_instrument())
    }
}

const HOST_VERSION: ClapVersion = ClapVersion::new(1, 2, 10);
const FACTORY_ID: &CStr = c"clap.plugin-factory";

#[repr(C)]
#[derive(Clone, Copy)]
struct ClapEntryAbi {
    version: ClapVersion,
    init: Option<unsafe extern "C" fn(*const c_char) -> bool>,
    deinit: Option<unsafe extern "C" fn()>,
    get_factory: Option<unsafe extern "C" fn(*const c_char) -> *const c_void>,
}

#[repr(C)]
struct ClapPluginDescriptor {
    version: ClapVersion,
    id: *const c_char,
    name: *const c_char,
    vendor: *const c_char,
    url: *const c_char,
    manual_url: *const c_char,
    support_url: *const c_char,
    version_text: *const c_char,
    description: *const c_char,
    features: *const *const c_char,
}

#[repr(C)]
struct ClapFactory {
    get_plugin_count: Option<unsafe extern "C" fn(*const ClapFactory) -> u32>,
    get_plugin_descriptor:
        Option<unsafe extern "C" fn(*const ClapFactory, u32) -> *const ClapPluginDescriptor>,
    create_plugin: Option<
        unsafe extern "C" fn(
            *const ClapFactory,
            *const ClapHost,
            *const c_char,
        ) -> *const ClapPluginT,
    >,
}

#[repr(C)]
struct ClapPluginT {
    desc: *const ClapPluginDescriptor,
    plugin_data: *mut c_void,
    init: Option<unsafe extern "C" fn(*const ClapPluginT) -> bool>,
    destroy: Option<unsafe extern "C" fn(*const ClapPluginT)>,
    activate: Option<unsafe extern "C" fn(*const ClapPluginT, f64, u32, u32) -> bool>,
    deactivate: Option<unsafe extern "C" fn(*const ClapPluginT)>,
    start_processing: Option<unsafe extern "C" fn(*const ClapPluginT) -> bool>,
    stop_processing: Option<unsafe extern "C" fn(*const ClapPluginT)>,
    reset: Option<unsafe extern "C" fn(*const ClapPluginT)>,
    process: Option<unsafe extern "C" fn(*const ClapPluginT, *const ClapProcess) -> i32>,
    get_extension: Option<unsafe extern "C" fn(*const ClapPluginT, *const c_char) -> *const c_void>,
    on_main_thread: Option<unsafe extern "C" fn(*const ClapPluginT)>,
}

#[repr(C)]
struct ClapAudioBuffer {
    data32: *mut *mut f32,
    data64: *mut *mut f64,
    channel_count: u32,
    latency: u32,
    constant_mask: u64,
}

#[repr(C)]
struct ClapEventHeader {
    size: u32,
    time: u32,
    space_id: u16,
    type_id: u16,
    flags: u32,
}

#[repr(C)]
struct ClapInputEvents {
    ctx: *mut c_void,
    size: Option<unsafe extern "C" fn(*const ClapInputEvents) -> u32>,
    get: Option<unsafe extern "C" fn(*const ClapInputEvents, u32) -> *const ClapEventHeader>,
}

#[repr(C)]
struct ClapOutputEvents {
    ctx: *mut c_void,
    try_push: Option<unsafe extern "C" fn(*const ClapOutputEvents, *const ClapEventHeader) -> bool>,
}

#[repr(C)]
struct ClapProcess {
    steady_time: i64,
    frames_count: u32,
    transport: *const c_void,
    audio_inputs: *const ClapAudioBuffer,
    audio_outputs: *mut ClapAudioBuffer,
    audio_inputs_count: u32,
    audio_outputs_count: u32,
    in_events: *const ClapInputEvents,
    out_events: *const ClapOutputEvents,
}

#[repr(C)]
struct ClapHost {
    version: ClapVersion,
    host_data: *mut c_void,
    name: *const c_char,
    vendor: *const c_char,
    url: *const c_char,
    version_text: *const c_char,
    get_extension: Option<unsafe extern "C" fn(*const ClapHost, *const c_char) -> *const c_void>,
    request_restart: Option<unsafe extern "C" fn(*const ClapHost)>,
    request_process: Option<unsafe extern "C" fn(*const ClapHost)>,
    request_callback: Option<unsafe extern "C" fn(*const ClapHost)>,
}

#[repr(C)]
struct HostLog {
    log: Option<unsafe extern "C" fn(*const ClapHost, i32, *const c_char)>,
}

#[repr(C)]
struct HostThreadCheck {
    is_main_thread: Option<unsafe extern "C" fn(*const ClapHost) -> bool>,
    is_audio_thread: Option<unsafe extern "C" fn(*const ClapHost) -> bool>,
}

#[repr(C)]
struct HostParams {
    rescan: Option<unsafe extern "C" fn(*const ClapHost, u32)>,
    clear: Option<unsafe extern "C" fn(*const ClapHost, u32, u32)>,
    request_flush: Option<unsafe extern "C" fn(*const ClapHost)>,
}

#[repr(C)]
struct HostState {
    mark_dirty: Option<unsafe extern "C" fn(*const ClapHost)>,
}

#[repr(C)]
struct HostLatency {
    changed: Option<unsafe extern "C" fn(*const ClapHost)>,
}

#[repr(C)]
struct HostTail {
    changed: Option<unsafe extern "C" fn(*const ClapHost)>,
}

#[repr(C)]
struct PluginLatency {
    get: Option<unsafe extern "C" fn(*const ClapPluginT) -> u32>,
}

#[repr(C)]
struct PluginTail {
    get: Option<unsafe extern "C" fn(*const ClapPluginT) -> u32>,
}

unsafe extern "C" fn host_log(_host: *const ClapHost, _severity: i32, _message: *const c_char) {}

unsafe extern "C" fn host_is_main_thread(_host: *const ClapHost) -> bool {
    true
}

unsafe extern "C" fn host_is_audio_thread(_host: *const ClapHost) -> bool {
    true
}

unsafe extern "C" fn host_params_rescan(_host: *const ClapHost, _flags: u32) {}

unsafe extern "C" fn host_params_clear(_host: *const ClapHost, _id: u32, _flags: u32) {}

unsafe extern "C" fn host_noop(_host: *const ClapHost) {}

static HOST_LOG: HostLog = HostLog {
    log: Some(host_log),
};
static HOST_THREAD_CHECK: HostThreadCheck = HostThreadCheck {
    is_main_thread: Some(host_is_main_thread),
    is_audio_thread: Some(host_is_audio_thread),
};
static HOST_PARAMS: HostParams = HostParams {
    rescan: Some(host_params_rescan),
    clear: Some(host_params_clear),
    request_flush: Some(host_noop),
};
static HOST_STATE: HostState = HostState {
    mark_dirty: Some(host_noop),
};
static HOST_LATENCY: HostLatency = HostLatency {
    changed: Some(host_noop),
};
static HOST_TAIL: HostTail = HostTail {
    changed: Some(host_noop),
};

unsafe extern "C" fn host_get_extension(
    _host: *const ClapHost,
    id: *const c_char,
) -> *const c_void {
    if id.is_null() {
        return ptr::null();
    }
    let id = unsafe { CStr::from_ptr(id) }.to_bytes();
    match id {
        b"clap.log" => &HOST_LOG as *const HostLog as *const c_void,
        b"clap.thread-check" => &HOST_THREAD_CHECK as *const HostThreadCheck as *const c_void,
        b"clap.params" => &HOST_PARAMS as *const HostParams as *const c_void,
        b"clap.state" => &HOST_STATE as *const HostState as *const c_void,
        b"clap.latency" => &HOST_LATENCY as *const HostLatency as *const c_void,
        b"clap.tail" => &HOST_TAIL as *const HostTail as *const c_void,
        _ => ptr::null(),
    }
}

unsafe extern "C" fn empty_input_size(_list: *const ClapInputEvents) -> u32 {
    0
}

unsafe extern "C" fn empty_input_get(
    _list: *const ClapInputEvents,
    _index: u32,
) -> *const ClapEventHeader {
    ptr::null()
}

unsafe extern "C" fn empty_output_push(
    _list: *const ClapOutputEvents,
    _event: *const ClapEventHeader,
) -> bool {
    false
}

fn c_string(pointer: *const c_char) -> String {
    if pointer.is_null() {
        return String::new();
    }
    unsafe { CStr::from_ptr(pointer) }
        .to_string_lossy()
        .into_owned()
}

unsafe fn descriptor_features(desc: *const ClapPluginDescriptor) -> Vec<String> {
    if desc.is_null() {
        return Vec::new();
    }
    let mut features = Vec::new();
    let pointers = unsafe { (*desc).features };
    if pointers.is_null() {
        return features;
    }
    for index in 0..64 {
        let pointer = unsafe { *pointers.add(index) };
        if pointer.is_null() {
            break;
        }
        features.push(c_string(pointer));
    }
    features
}

struct ClapModule {
    _library: Library,
    entry: ClapEntryAbi,
}

impl ClapModule {
    fn open(path: &Path) -> Result<Self, PluginError> {
        let library = unsafe { Library::new(path) }
            .map_err(|error| PluginError::Clap(format!("load: {error}")))?;
        let entry = unsafe {
            // `clap_entry` is an exported data object, not a function. libloading
            // can only read pointer-sized symbols, so take the raw address and
            // cast it to the entry record.
            let symbol = library
                .get::<unsafe extern "C" fn()>(c"clap_entry".to_bytes_with_nul())
                .map_err(|error| PluginError::Clap(format!("clap_entry: {error}")))?;
            let address = *symbol as *const () as *const ClapEntryAbi;
            if address.is_null() {
                return Err(PluginError::Clap("clap_entry is null".into()));
            }
            *address
        };
        if !entry.version.is_compatible_with(HOST_VERSION) {
            return Err(PluginError::Clap(format!(
                "ABI {} is not compatible with host {}",
                entry.version.major, HOST_VERSION.major
            )));
        }
        let init = entry
            .init
            .ok_or_else(|| PluginError::Clap("entry has no init".into()))?;
        let path = CString::new(path.to_string_lossy().into_owned())
            .map_err(|_| PluginError::Clap("path has a null byte".into()))?;
        if !unsafe { init(path.as_ptr()) } {
            return Err(PluginError::Clap("entry init failed".into()));
        }
        Ok(Self {
            _library: library,
            entry,
        })
    }
}

impl Drop for ClapModule {
    fn drop(&mut self) {
        if let Some(deinit) = self.entry.deinit {
            unsafe { deinit() };
        }
    }
}

/// A CLAP effect loaded from a module and activated for one block shape.
pub struct ClapPlugin {
    module: ClapModule,
    host: Box<ClapHost>,
    plugin: *const ClapPluginT,
    id: String,
    name: String,
    frames: usize,
    channels: usize,
    active: bool,
    steady_time: i64,
    input_channels: Vec<*mut f32>,
    output_channels: Vec<*mut f32>,
}

impl ClapPlugin {
    /// Load the first audio-effect descriptor in a CLAP module, activate it at
    /// a fixed rate and block shape, and start processing.
    pub fn load(
        path: impl AsRef<Path>,
        sample_rate: u32,
        frames: usize,
        channels: usize,
    ) -> Result<Self, PluginError> {
        let path = path.as_ref();
        if !(8_000..=384_000).contains(&sample_rate) {
            return Err(PluginError::Clap(format!("sample rate {sample_rate}")));
        }
        if frames == 0 || channels == 0 {
            return Err(PluginError::Clap("empty block shape".into()));
        }
        let module = ClapModule::open(path)?;
        let get_factory = module
            .entry
            .get_factory
            .ok_or_else(|| PluginError::Clap("entry has no factory".into()))?;
        let factory = unsafe { get_factory(FACTORY_ID.as_ptr()) } as *const ClapFactory;
        if factory.is_null() {
            return Err(PluginError::Clap("plugin factory is null".into()));
        }
        let count = unsafe { (*factory).get_plugin_count }
            .ok_or_else(|| PluginError::Clap("factory has no count".into()))?;
        let get_descriptor = unsafe { (*factory).get_plugin_descriptor }
            .ok_or_else(|| PluginError::Clap("factory has no descriptor".into()))?;
        let create = unsafe { (*factory).create_plugin }
            .ok_or_else(|| PluginError::Clap("factory has no create".into()))?;
        let count = unsafe { count(factory) };
        if count == 0 {
            return Err(PluginError::Clap("factory has no plugins".into()));
        }
        let mut chosen = ptr::null();
        for index in 0..count {
            let descriptor = unsafe { get_descriptor(factory, index) };
            if descriptor.is_null() {
                continue;
            }
            let features = unsafe { descriptor_features(descriptor) };
            if features.iter().any(|feature| feature == "audio-effect") {
                chosen = descriptor;
                break;
            }
            if chosen.is_null() && features.is_empty() {
                chosen = descriptor;
            }
        }
        if chosen.is_null() {
            return Err(PluginError::Clap("factory has no audio effect".into()));
        }
        let id = c_string(unsafe { (*chosen).id });
        let name = c_string(unsafe { (*chosen).name });
        if id.is_empty() {
            return Err(PluginError::Clap("plugin id is empty".into()));
        }
        let host = Box::new(ClapHost::new());
        let host_pointer: *const ClapHost = &*host;
        let id_c = CString::new(id.clone())
            .map_err(|_| PluginError::Clap("plugin id has a null byte".into()))?;
        let plugin = unsafe { create(factory, host_pointer, id_c.as_ptr()) };
        if plugin.is_null() {
            return Err(PluginError::Clap(format!("create {id} returned null")));
        }
        let init = unsafe { (*plugin).init }
            .ok_or_else(|| PluginError::Clap("plugin has no init".into()))?;
        let destroy = unsafe { (*plugin).destroy }
            .ok_or_else(|| PluginError::Clap("plugin has no destroy".into()))?;
        if !unsafe { init(plugin) } {
            unsafe { destroy(plugin) };
            return Err(PluginError::Clap(format!("plugin {id} init failed")));
        }
        let mut active = false;
        let result = (|| {
            let activate = unsafe { (*plugin).activate }
                .ok_or_else(|| PluginError::Clap("plugin has no activate".into()))?;
            if !unsafe { activate(plugin, f64::from(sample_rate), frames as u32, frames as u32) } {
                return Err(PluginError::Clap(format!("plugin {id} activate failed")));
            }
            active = true;
            if let Some(start) = unsafe { (*plugin).start_processing } {
                if !unsafe { start(plugin) } {
                    return Err(PluginError::Clap(format!(
                        "plugin {id} start_processing failed"
                    )));
                }
            }
            Ok(())
        })();
        if let Err(error) = result {
            if active {
                if let Some(deactivate) = unsafe { (*plugin).deactivate } {
                    unsafe { deactivate(plugin) };
                }
            }
            unsafe { destroy(plugin) };
            return Err(error);
        }
        Ok(Self {
            module,
            host,
            plugin,
            id,
            name,
            frames,
            channels,
            active: true,
            steady_time: 0,
            input_channels: vec![ptr::null_mut(); channels],
            output_channels: vec![ptr::null_mut(); channels],
        })
    }

    /// Plugin id from its descriptor.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Display name from its descriptor.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Block shape.
    pub const fn shape(&self) -> (usize, usize) {
        (self.channels, self.frames)
    }

    /// Plugin latency in samples, when the plugin exposes `clap.latency`.
    pub fn latency(&self) -> u32 {
        let get_extension = match unsafe { (*self.plugin).get_extension } {
            Some(get_extension) => get_extension,
            None => return 0,
        };
        let extension =
            unsafe { get_extension(self.plugin, c"clap.latency".as_ptr()) } as *const PluginLatency;
        if extension.is_null() {
            return 0;
        }
        match unsafe { (*extension).get } {
            Some(get) => unsafe { get(self.plugin) },
            None => 0,
        }
    }

    /// Plugin tail in samples, when the plugin exposes `clap.tail`.
    pub fn tail(&self) -> u32 {
        let get_extension = match unsafe { (*self.plugin).get_extension } {
            Some(get_extension) => get_extension,
            None => return 0,
        };
        let extension =
            unsafe { get_extension(self.plugin, c"clap.tail".as_ptr()) } as *const PluginTail;
        if extension.is_null() {
            return 0;
        }
        match unsafe { (*extension).get } {
            Some(get) => unsafe { get(self.plugin) },
            None => 0,
        }
    }

    /// Process one planar block. The plugin writes its output into `output`.
    pub fn process_block(
        &mut self,
        input: &AudioBlock,
        output: &mut AudioBlock,
    ) -> Result<(), PluginError> {
        if !self.active {
            return Err(PluginError::NotActive);
        }
        if input.channels() != self.channels
            || output.channels() != self.channels
            || input.frames() != self.frames
            || output.frames() != self.frames
        {
            return Err(PluginError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: input.channels(),
                actual_frames: input.frames(),
            });
        }
        for channel in 0..self.channels {
            self.input_channels[channel] = input.channel(channel).as_ptr() as *mut f32;
            self.output_channels[channel] = output.channel_mut(channel).as_mut_ptr();
        }
        let input_buffer = ClapAudioBuffer {
            data32: self.input_channels.as_mut_ptr(),
            data64: ptr::null_mut(),
            channel_count: self.channels as u32,
            latency: 0,
            constant_mask: 0,
        };
        let mut output_buffer = ClapAudioBuffer {
            data32: self.output_channels.as_mut_ptr(),
            data64: ptr::null_mut(),
            channel_count: self.channels as u32,
            latency: 0,
            constant_mask: 0,
        };
        let input_events = ClapInputEvents {
            ctx: ptr::null_mut(),
            size: Some(empty_input_size),
            get: Some(empty_input_get),
        };
        let output_events = ClapOutputEvents {
            ctx: ptr::null_mut(),
            try_push: Some(empty_output_push),
        };
        let process = ClapProcess {
            steady_time: self.steady_time,
            frames_count: self.frames as u32,
            transport: ptr::null(),
            audio_inputs: &input_buffer,
            audio_outputs: &mut output_buffer,
            audio_inputs_count: 1,
            audio_outputs_count: 1,
            in_events: &input_events,
            out_events: &output_events,
        };
        let process_fn = unsafe { (*self.plugin).process }
            .ok_or_else(|| PluginError::Clap("plugin has no process".into()))?;
        let status = unsafe { process_fn(self.plugin, &process) };
        if status == 0 {
            output.clear();
            return Err(PluginError::Clap(format!(
                "plugin {} process failed",
                self.id
            )));
        }
        self.steady_time = self.steady_time.saturating_add(self.frames as i64);
        Ok(())
    }
}

impl ClapHost {
    fn new() -> Self {
        Self {
            version: HOST_VERSION,
            host_data: ptr::null_mut(),
            name: c"RustDAW".as_ptr(),
            vendor: c"RustDAW".as_ptr(),
            url: c"https://github.com/heresfilly09/RustDAW".as_ptr(),
            version_text: c"0.1.0".as_ptr(),
            get_extension: Some(host_get_extension),
            request_restart: Some(host_noop),
            request_process: Some(host_noop),
            request_callback: Some(host_noop),
        }
    }
}

impl Drop for ClapPlugin {
    fn drop(&mut self) {
        if self.plugin.is_null() {
            return;
        }
        if self.active {
            if let Some(stop) = unsafe { (*self.plugin).stop_processing } {
                unsafe { stop(self.plugin) };
            }
            if let Some(deactivate) = unsafe { (*self.plugin).deactivate } {
                unsafe { deactivate(self.plugin) };
            }
            self.active = false;
        }
        if let Some(destroy) = unsafe { (*self.plugin).destroy } {
            unsafe { destroy(self.plugin) };
        }
        let _ = &self.host;
        let _ = &self.module;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: ClapVersion = ClapVersion::new(1, 2, 0);

    #[test]
    fn entry_checks_the_major_version() {
        assert_eq!(ClapEntry::symbol(), "clap_entry");
        let good = ClapEntry {
            version: ClapVersion::new(1, 0, 3),
        };
        assert_eq!(good.check(HOST), Ok(()));
        let bad = ClapEntry {
            version: ClapVersion::new(2, 0, 0),
        };
        assert!(matches!(bad.check(HOST), Err(PluginError::Clap(_))));
    }

    #[test]
    fn feature_names_map_to_roles() {
        assert_eq!(
            ClapFeature::from_name("instrument"),
            ClapFeature::Instrument
        );
        assert_eq!(
            ClapFeature::from_name("Audio-Effect"),
            ClapFeature::AudioEffect
        );
        assert_eq!(
            ClapFeature::from_name("note-effect"),
            ClapFeature::NoteEffect
        );
        assert_eq!(
            ClapFeature::from_name("utility"),
            ClapFeature::Other("utility".into())
        );
        assert_eq!(ClapFeature::Instrument.as_str(), "instrument");
    }

    #[test]
    fn descriptor_checks_id_and_name() {
        let good = ClapPluginInfo::new("com.acme.synth-1", "Acme Synth", "Acme");
        assert_eq!(good.validate(), Ok(()));
        assert_eq!(
            ClapPluginInfo::new("", "Acme", "Acme").validate(),
            Err(PluginError::Clap("bad plugin id length: 0".into()))
        );
        assert!(ClapPluginInfo::new("bad id", "Acme", "Acme")
            .validate()
            .is_err());
        assert!(ClapPluginInfo::new("com.acme", "  ", "Acme")
            .validate()
            .is_err());
        assert!(ClapPluginInfo::new("x".repeat(65), "Acme", "Acme")
            .validate()
            .is_err());
    }

    #[test]
    fn registry_rejects_duplicate_ids() {
        let mut registry = ClapRegistry::new();
        let first = ClapPluginInfo::new("com.acme.fx", "Acme FX", "Acme");
        assert_eq!(registry.add(first.clone()), Ok(0));
        assert!(matches!(
            registry.add(first),
            Err(PluginError::Clap(message)) if message.starts_with("duplicate")
        ));
    }

    #[test]
    fn registry_finds_plugins_by_id_and_role() {
        let mut registry = ClapRegistry::new();
        registry
            .add(
                ClapPluginInfo::new("com.acme.synth", "Synth", "Acme")
                    .with_features(&["instrument"]),
            )
            .unwrap();
        registry
            .add(
                ClapPluginInfo::new("com.acme.echo", "Echo", "Acme")
                    .with_features(&["audio-effect"]),
            )
            .unwrap();
        assert!(registry.find("com.acme.synth").unwrap().is_instrument());
        assert_eq!(registry.find_by_name("Echo").unwrap().id, "com.acme.echo");
        assert_eq!(registry.instruments().count(), 1);
        assert_eq!(registry.len(), 2);
    }

    #[test]
    fn registry_skips_an_invalid_descriptor() {
        let mut registry = ClapRegistry::new();
        assert!(registry
            .add(ClapPluginInfo::new("bad id", "Bad", "Acme"))
            .is_err());
        assert!(registry.is_empty());
    }
}
