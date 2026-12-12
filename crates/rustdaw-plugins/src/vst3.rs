//! Minimal VST3 module boundary.
//!
//! The reference loads a VST3 module with `LoadLibraryW` and `GetProcAddress`,
//! then calls the factory, `IComponent` and `IAudioProcessor` through their
//! vtables (`07-plugin-host.md` sections 1 and 2). This module does the same
//! with `libloading`.
//!
//! The layouts and interface ids come from the public VST3 SDK:
//!
//! - `IPluginFactory`: 7 slots.
//! - `IComponent`: 14 slots in total (3 `FUnknown`, 2 `IPluginBase`, 9
//!   `IComponent`).
//! - `IAudioProcessor`: 11 slots.
//!
//! Every vtable call in the crate lives in this module. A wrapper owns one
//! reference and releases it on drop. `Vst3Instance` keeps the library field
//! last so the module unloads after the objects are released.
//!
//! Limits: the host drives the main audio bus in each direction and deactivates
//! auxiliary buses. It passes a minimal `IHostApplication` and no process
//! context. It creates the edit controller, connects it to the component,
//! enumerates and changes parameters, and saves both component and controller
//! state through `IBStream`. It does not send parameter changes in the process
//! data; see section 11.

use std::cell::Cell;
use std::ffi::c_void;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::OnceLock;

use libloading::Library;

use crate::gui::EditorSize;
use crate::process::ProcessContext;
use crate::scan::inner_module;
use crate::PluginError;

/// A VST3 result code. Zero is success and also means true.
pub type TResult = i32;

const K_RESULT_OK: TResult = 0;
const K_RESULT_FALSE: TResult = 1;
const K_INVALID_ARGUMENT: TResult = 2;
const K_NOT_IMPLEMENTED: TResult = -2_147_467_263;

/// Deepest class table the host walks.
const MAX_CLASSES: i32 = 4_096;

/// Widest speaker arrangement the host accepts.
const MAX_CHANNELS: usize = 64;

// Interface ids of `Vst::IComponent`, `Vst::IAudioProcessor` and
// `Vst::IHostApplication`. Windows uses the COM GUID byte order; the other
// platforms use the big-endian TUID order. A Windows plugin rejects the wrong
// layout with `kNoInterface`, so the two forms are kept apart.
#[cfg(windows)]
const IID_COMPONENT: [u8; 16] = [
    0x31, 0xFF, 0x31, 0xE8, 0xD5, 0xF2, 0x01, 0x43, 0x92, 0x8E, 0xBB, 0xEE, 0x25, 0x69, 0x78, 0x02,
];
#[cfg(not(windows))]
const IID_COMPONENT: [u8; 16] = [
    0xE8, 0x31, 0xFF, 0x31, 0xF2, 0xD5, 0x43, 0x01, 0x92, 0x8E, 0xBB, 0xEE, 0x25, 0x69, 0x78, 0x02,
];
#[cfg(windows)]
const IID_AUDIO_PROCESSOR: [u8; 16] = [
    0x99, 0x3F, 0x04, 0x42, 0xDA, 0xB7, 0x3C, 0x45, 0xA5, 0x69, 0xE7, 0x9D, 0x9A, 0xAE, 0xC3, 0x3D,
];
#[cfg(not(windows))]
const IID_AUDIO_PROCESSOR: [u8; 16] = [
    0x42, 0x04, 0x3F, 0x99, 0xB7, 0xDA, 0x45, 0x3C, 0xA5, 0x69, 0xE7, 0x9D, 0x9A, 0xAE, 0xC3, 0x3D,
];
#[cfg(windows)]
const IID_HOST_APPLICATION: [u8; 16] = [
    0xCC, 0x95, 0xE5, 0x58, 0x2D, 0xDB, 0x69, 0x49, 0x8B, 0x6A, 0xAF, 0x8C, 0x36, 0xA6, 0x64, 0xE5,
];
#[cfg(not(windows))]
const IID_HOST_APPLICATION: [u8; 16] = [
    0x58, 0xE5, 0x95, 0xCC, 0xDB, 0x2D, 0x49, 0x69, 0x8B, 0x6A, 0xAF, 0x8C, 0x36, 0xA6, 0x64, 0xE5,
];
const IID_FUNKNOWN: [u8; 16] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
#[cfg(windows)]
const IID_EVENT_LIST: [u8; 16] = [
    0x14, 0x42, 0x2C, 0x3A, 0x63, 0x34, 0xFE, 0x49, 0xB2, 0xC4, 0xF3, 0x97, 0xB9, 0x69, 0x5A, 0x44,
];
#[cfg(not(windows))]
const IID_EVENT_LIST: [u8; 16] = [
    0x3A, 0x2C, 0x42, 0x14, 0x34, 0x63, 0x49, 0xFE, 0xB2, 0xC4, 0xF3, 0x97, 0xB9, 0x69, 0x5A, 0x44,
];
#[cfg(windows)]
const IID_EDIT_CONTROLLER: [u8; 16] = [
    0xE3, 0xBB, 0xD7, 0xDC, 0x42, 0x77, 0x8D, 0x44, 0xA8, 0x74, 0xAA, 0xCC, 0x97, 0x9C, 0x75, 0x9E,
];
#[cfg(not(windows))]
const IID_EDIT_CONTROLLER: [u8; 16] = [
    0xDC, 0xD7, 0xBB, 0xE3, 0x77, 0x42, 0x44, 0x8D, 0xA8, 0x74, 0xAA, 0xCC, 0x97, 0x9C, 0x75, 0x9E,
];
/// `IPluginFactory3`, which reports the subcategories of a class.
#[cfg(windows)]
const IID_PLUGIN_FACTORY3: [u8; 16] = [
    0xAB, 0xA2, 0x55, 0x45, 0x23, 0xC1, 0x57, 0x4E, 0x9B, 0x12, 0x29, 0x10, 0x36, 0x87, 0x89, 0x31,
];
#[cfg(not(windows))]
const IID_PLUGIN_FACTORY3: [u8; 16] = [
    0x45, 0x55, 0xA2, 0xAB, 0xC1, 0x23, 0x4E, 0x57, 0x9B, 0x12, 0x29, 0x10, 0x36, 0x87, 0x89, 0x31,
];

/// `IPlugView` interface id, from the public VST3 SDK. The plugin returns a
/// view from `IEditController::createView` with this identity.
#[cfg(windows)]
pub const IID_PLUG_VIEW: [u8; 16] = [
    0x07, 0x25, 0xC3, 0x5B, 0x60, 0xD0, 0xEA, 0x49, 0xA6, 0x15, 0x1B, 0x52, 0x2B, 0x75, 0x5B, 0x29,
];
#[cfg(not(windows))]
pub const IID_PLUG_VIEW: [u8; 16] = [
    0x5B, 0xC3, 0x25, 0x07, 0xD0, 0x60, 0x49, 0xEA, 0xA6, 0x15, 0x1B, 0x52, 0x2B, 0x75, 0x5B, 0x29,
];
#[cfg(windows)]
const IID_BSTREAM: [u8; 16] = [
    0xA2, 0x6E, 0xBF, 0xC3, 0x99, 0x30, 0x52, 0x47, 0x9B, 0x6B, 0xF9, 0x90, 0x1E, 0xE3, 0x3E, 0x9B,
];
#[cfg(not(windows))]
const IID_BSTREAM: [u8; 16] = [
    0xC3, 0xBF, 0x6E, 0xA2, 0x30, 0x99, 0x47, 0x52, 0x9B, 0x6B, 0xF9, 0x90, 0x1E, 0xE3, 0x3E, 0x9B,
];
#[cfg(windows)]
const IID_COMPONENT_HANDLER: [u8; 16] = [
    0xA3, 0xBE, 0xA0, 0x93, 0xDB, 0x45, 0xD0, 0x0B, 0x8E, 0x89, 0x0B, 0x0C, 0xC1, 0xE4, 0x6A, 0xC6,
];
#[cfg(not(windows))]
const IID_COMPONENT_HANDLER: [u8; 16] = [
    0x93, 0xA0, 0xBE, 0xA3, 0x0B, 0xD0, 0x45, 0xDB, 0x8E, 0x89, 0x0B, 0x0C, 0xC1, 0xE4, 0x6A, 0xC6,
];
#[cfg(windows)]
const IID_CONNECTION_POINT: [u8; 16] = [
    0x6F, 0x15, 0xA4, 0x70, 0x6E, 0x6E, 0x26, 0x40, 0x98, 0x91, 0x48, 0xBF, 0xAA, 0x60, 0xD8, 0xD1,
];
#[cfg(not(windows))]
const IID_CONNECTION_POINT: [u8; 16] = [
    0x70, 0xA4, 0x15, 0x6F, 0x6E, 0x6E, 0x40, 0x26, 0x98, 0x91, 0x48, 0xBF, 0xAA, 0x60, 0xD8, 0xD1,
];
#[cfg(windows)]
const IID_MESSAGE: [u8; 16] = [
    0x3B, 0x03, 0x6F, 0x93, 0xDB, 0x47, 0xC0, 0xC6, 0xBB, 0x08, 0x82, 0xF8, 0x13, 0xC1, 0xE6, 0x13,
];
#[cfg(not(windows))]
const IID_MESSAGE: [u8; 16] = [
    0x93, 0x6F, 0x03, 0x3B, 0xC6, 0xC0, 0x47, 0xDB, 0xBB, 0x08, 0x82, 0xF8, 0x13, 0xC1, 0xE6, 0x13,
];
#[cfg(windows)]
const IID_ATTRIBUTE_LIST: [u8; 16] = [
    0xEB, 0x0A, 0x5F, 0x1E, 0x33, 0x45, 0x7F, 0xCC, 0x11, 0x40, 0x54, 0xA2, 0x38, 0xAD, 0x5E, 0xE4,
];
#[cfg(not(windows))]
const IID_ATTRIBUTE_LIST: [u8; 16] = [
    0x1E, 0x5F, 0x0A, 0xEB, 0xCC, 0x7F, 0x45, 0x33, 0xA2, 0x54, 0x40, 0x11, 0x38, 0xAD, 0x5E, 0xE4,
];

/// One MIDI note for a VST3 instrument. The offset is in block frames.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vst3MidiNote {
    /// Frame offset inside the block.
    pub offset: i32,
    /// MIDI channel, 0..=15.
    pub channel: i16,
    /// MIDI key, 0..=127.
    pub pitch: i16,
    /// Velocity, 0..=1.
    pub velocity: f32,
    /// True for note-on, false for note-off.
    pub on: bool,
    /// Note id shared by the on and off events. Zero means no id.
    pub note_id: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NoteOnEvent {
    channel: i16,
    pitch: i16,
    tuning: f32,
    velocity: f32,
    length: i32,
    note_id: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NoteOffEvent {
    channel: i16,
    pitch: i16,
    velocity: f32,
    note_id: i32,
    tuning: f32,
}

#[repr(C)]
#[derive(Clone, Copy)]
union EventPayload {
    note_on: NoteOnEvent,
    note_off: NoteOffEvent,
    _align: u64,
}

impl Default for EventPayload {
    fn default() -> Self {
        Self { _align: 0 }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Vst3Event {
    bus_index: i32,
    sample_offset: i32,
    ppq_position: f64,
    flags: u16,
    event_type: u16,
    payload: EventPayload,
}

const _: () = assert!(std::mem::size_of::<Vst3Event>() == 48);

#[repr(C)]
struct EventList {
    vtbl: *const EventListVtbl,
    count: usize,
    events: [Vst3Event; MAX_EVENTS],
}

const MAX_EVENTS: usize = 256;

impl EventList {
    fn new() -> Self {
        Self {
            vtbl: &EVENT_LIST_VTBL,
            count: 0,
            events: [Vst3Event::default(); MAX_EVENTS],
        }
    }

    fn push(&mut self, note: Vst3MidiNote) {
        if self.count == MAX_EVENTS {
            return;
        }
        let mut event = Vst3Event {
            bus_index: 0,
            sample_offset: note.offset,
            ppq_position: 0.0,
            flags: 1,
            event_type: if note.on { 0 } else { 1 },
            ..Vst3Event::default()
        };
        if note.on {
            event.payload.note_on = NoteOnEvent {
                channel: note.channel,
                pitch: note.pitch,
                tuning: 0.0,
                velocity: note.velocity,
                length: 0,
                note_id: note.note_id,
            };
        } else {
            event.payload.note_off = NoteOffEvent {
                channel: note.channel,
                pitch: note.pitch,
                velocity: note.velocity,
                note_id: note.note_id,
                tuning: 0.0,
            };
        }
        self.events[self.count] = event;
        self.count += 1;
    }

    fn sort(&mut self) {
        self.events[..self.count].sort_by_key(|event| event.sample_offset);
    }
}

#[repr(C)]
struct EventListVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    get_event_count: unsafe extern "system" fn(*mut c_void) -> i32,
    get_event: unsafe extern "system" fn(*mut c_void, i32, *mut Vst3Event) -> TResult,
    add_event: unsafe extern "system" fn(*mut c_void, *mut Vst3Event) -> TResult,
}

static EVENT_LIST_VTBL: EventListVtbl = EventListVtbl {
    query_interface: event_list_query_interface,
    add_ref: host_add_ref,
    release: host_release,
    get_event_count: event_list_count,
    get_event: event_list_get,
    add_event: event_list_add,
};

unsafe extern "system" fn event_list_query_interface(
    object: *mut c_void,
    iid: *const u8,
    out: *mut *mut c_void,
) -> TResult {
    if iid.is_null() || out.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let iid = unsafe { std::slice::from_raw_parts(iid, 16) };
    if iid == IID_EVENT_LIST || iid == IID_FUNKNOWN {
        unsafe { *out = object };
        K_RESULT_OK
    } else {
        unsafe { *out = std::ptr::null_mut() };
        -1
    }
}

unsafe extern "system" fn event_list_count(object: *mut c_void) -> i32 {
    if object.is_null() {
        return 0;
    }
    let list = unsafe { &*(object.cast::<EventList>()) };
    list.count as i32
}

unsafe extern "system" fn event_list_get(
    object: *mut c_void,
    index: i32,
    event: *mut Vst3Event,
) -> TResult {
    if object.is_null() || event.is_null() || index < 0 {
        return K_INVALID_ARGUMENT;
    }
    let list = unsafe { &*(object.cast::<EventList>()) };
    let index = index as usize;
    if index >= list.count {
        return K_INVALID_ARGUMENT;
    }
    unsafe { *event = list.events[index] };
    K_RESULT_OK
}

unsafe extern "system" fn event_list_add(object: *mut c_void, event: *mut Vst3Event) -> TResult {
    if object.is_null() || event.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let list = unsafe { &mut *(object.cast::<EventList>()) };
    if list.count == MAX_EVENTS {
        return K_RESULT_FALSE;
    }
    list.events[list.count] = unsafe { *event };
    list.count += 1;
    K_RESULT_OK
}

/// One class of a module factory.
#[repr(C)]
#[derive(Clone, Copy)]
#[allow(dead_code)]
struct PClassInfo {
    cid: [u8; 16],
    cardinality: i32,
    category: [u8; 32],
    name: [u8; 64],
}

impl PClassInfo {
    const EMPTY: Self = Self {
        cid: [0; 16],
        cardinality: 0,
        category: [0; 32],
        name: [0; 64],
    };
}

/// Class info version 2. It adds subcategories and the class flags that
/// `PClassInfo` lacks.
#[repr(C)]
#[derive(Clone, Copy)]
struct PClassInfo2 {
    cid: [u8; 16],
    cardinality: i32,
    category: [u8; 32],
    name: [u8; 64],
    class_flags: u32,
    sub_categories: [u8; 128],
    vendor: [u8; 64],
    version: [u8; 64],
    sdk_version: [u8; 64],
}

impl PClassInfo2 {
    const EMPTY: Self = Self {
        cid: [0; 16],
        cardinality: 0,
        category: [0; 32],
        name: [0; 64],
        class_flags: 0,
        sub_categories: [0; 128],
        vendor: [0; 64],
        version: [0; 64],
        sdk_version: [0; 64],
    };
}

const _: () = assert!(std::mem::size_of::<PClassInfo2>() == 440);

/// Sample rate and block size for `setupProcessing`.
#[repr(C)]
struct ProcessSetup {
    process_mode: i32,
    symbolic_sample_size: i32,
    max_samples_per_block: i32,
    sample_rate: f64,
}

/// One audio bus and its planar channel pointers.
#[repr(C)]
#[derive(Clone, Copy)]
struct AudioBusBuffers {
    num_channels: i32,
    silence_flags: u64,
    channel_buffers32: *mut *mut f32,
}

const EMPTY_BUS: AudioBusBuffers = AudioBusBuffers {
    num_channels: 0,
    silence_flags: 1,
    channel_buffers32: std::ptr::null_mut(),
};

/// The block description that `process` reads. The field order is the SDK
/// order, not the order of the C++ constructor call list.
#[repr(C)]
struct ProcessData {
    process_mode: i32,
    symbolic_sample_size: i32,
    num_samples: i32,
    num_inputs: i32,
    num_outputs: i32,
    inputs: *mut AudioBusBuffers,
    outputs: *mut AudioBusBuffers,
    input_parameter_changes: *mut c_void,
    output_parameter_changes: *mut c_void,
    input_events: *mut c_void,
    output_events: *mut c_void,
    process_context: *mut c_void,
}

// Compile-time guards against layout drift. The sizes follow the Win64 SDK
// ABI; a field change that breaks one fails the build.
const _: () = assert!(std::mem::size_of::<PClassInfo>() == 116);
const _: () = assert!(std::mem::size_of::<ProcessSetup>() == 24);
const _: () = assert!(std::mem::size_of::<AudioBusBuffers>() == 24);
const _: () = assert!(std::mem::size_of::<ProcessData>() == 80);

impl ProcessData {
    fn new(
        inputs: *mut AudioBusBuffers,
        outputs: *mut AudioBusBuffers,
        input_buses: usize,
        output_buses: usize,
        frames: usize,
    ) -> Self {
        Self {
            process_mode: 0,
            symbolic_sample_size: 0,
            num_samples: frames as i32,
            num_inputs: input_buses as i32,
            num_outputs: output_buses as i32,
            inputs,
            outputs,
            input_parameter_changes: std::ptr::null_mut(),
            output_parameter_changes: std::ptr::null_mut(),
            input_events: std::ptr::null_mut(),
            output_events: std::ptr::null_mut(),
            process_context: std::ptr::null_mut(),
        }
    }
}

type QueryInterface =
    unsafe extern "system" fn(*mut c_void, *const u8, *mut *mut c_void) -> TResult;
type AddRef = unsafe extern "system" fn(*mut c_void) -> u32;
type Release = unsafe extern "system" fn(*mut c_void) -> u32;

#[repr(C)]
#[allow(dead_code)]
struct UnknownVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
}

#[repr(C)]
#[allow(dead_code)]
struct FactoryVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    get_factory_info: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    count_classes: unsafe extern "system" fn(*mut c_void) -> i32,
    get_class_info: unsafe extern "system" fn(*mut c_void, i32, *mut PClassInfo) -> TResult,
    create_instance:
        unsafe extern "system" fn(*mut c_void, *const u8, *const u8, *mut *mut c_void) -> TResult,
}

/// The first eight slots of `IPluginFactory3`. Slots after `getClassInfo2`
/// are not called by this host.
#[repr(C)]
#[allow(dead_code)]
struct Factory2Vtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    get_factory_info: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    count_classes: unsafe extern "system" fn(*mut c_void) -> i32,
    get_class_info: unsafe extern "system" fn(*mut c_void, i32, *mut PClassInfo) -> TResult,
    create_instance:
        unsafe extern "system" fn(*mut c_void, *const u8, *const u8, *mut *mut c_void) -> TResult,
    get_class_info2: unsafe extern "system" fn(*mut c_void, i32, *mut PClassInfo2) -> TResult,
}

#[repr(C)]
#[allow(dead_code)]
struct ComponentVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    initialize: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    terminate: unsafe extern "system" fn(*mut c_void) -> TResult,
    get_controller_class_id: unsafe extern "system" fn(*mut c_void, *mut u8) -> TResult,
    set_io_mode: unsafe extern "system" fn(*mut c_void, i32) -> TResult,
    get_bus_count: unsafe extern "system" fn(*mut c_void, i32, i32) -> i32,
    get_bus_info: unsafe extern "system" fn(*mut c_void, i32, i32, i32, *mut c_void) -> TResult,
    get_routing_info: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> TResult,
    activate_bus: unsafe extern "system" fn(*mut c_void, i32, i32, i32, u8) -> TResult,
    set_active: unsafe extern "system" fn(*mut c_void, u8) -> TResult,
    set_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    get_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
}

#[repr(C)]
#[allow(dead_code)]
struct ProcessorVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    set_bus_arrangements:
        unsafe extern "system" fn(*mut c_void, *const u64, i32, *const u64, i32) -> TResult,
    get_bus_arrangement: unsafe extern "system" fn(*mut c_void, i32, i32, *mut u64) -> TResult,
    can_process_sample_size: unsafe extern "system" fn(*mut c_void, i32) -> TResult,
    get_latency_samples: unsafe extern "system" fn(*mut c_void) -> u32,
    setup_processing: unsafe extern "system" fn(*mut c_void, *const ProcessSetup) -> TResult,
    set_processing: unsafe extern "system" fn(*mut c_void, u8) -> TResult,
    process: unsafe extern "system" fn(*mut c_void, *mut ProcessData) -> TResult,
    get_tail_samples: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
#[allow(dead_code)]
struct ConnectionPointVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    connect: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    disconnect: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    notify: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewRect {
    /// Left edge.
    pub left: i32,
    /// Top edge.
    pub top: i32,
    /// Right edge, exclusive.
    pub right: i32,
    /// Bottom edge, exclusive.
    pub bottom: i32,
}

impl ViewRect {
    /// Width in pixels, or zero when the rect is empty.
    pub const fn width(&self) -> i32 {
        self.right - self.left
    }

    /// Height in pixels, or zero when the rect is empty.
    pub const fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

/// Every `IPlugView` slot after `FUnknown`: platform check, attach, remove,
/// input, geometry, focus, frame, resize and constraint check.
#[repr(C)]
#[allow(dead_code)]
struct PlugViewVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    is_platform_type_supported: unsafe extern "system" fn(*mut c_void, *const u8) -> TResult,
    attached: unsafe extern "system" fn(*mut c_void, *mut c_void, *const u8) -> TResult,
    removed: unsafe extern "system" fn(*mut c_void) -> TResult,
    on_wheel: unsafe extern "system" fn(*mut c_void, f32) -> TResult,
    on_key_down: unsafe extern "system" fn(*mut c_void, u16, i16, i16) -> TResult,
    on_key_up: unsafe extern "system" fn(*mut c_void, u16, i16, i16) -> TResult,
    get_size: unsafe extern "system" fn(*mut c_void, *mut ViewRect) -> TResult,
    on_size: unsafe extern "system" fn(*mut c_void, *mut ViewRect) -> TResult,
    on_focus: unsafe extern "system" fn(*mut c_void, u8) -> TResult,
    set_frame: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    can_resize: unsafe extern "system" fn(*mut c_void) -> TResult,
    check_size_constraint: unsafe extern "system" fn(*mut c_void, *mut ViewRect) -> TResult,
}

/// One vendor `IPlugView`, owned by the host. The view is removed from its
/// parent before the reference is released.
#[derive(Debug)]
pub struct PluginView {
    raw: NonNull<c_void>,
    attached: Cell<bool>,
}

impl PluginView {
    /// # Safety
    ///
    /// `raw` must be a live `IPlugView` with one reference owned by the caller.
    unsafe fn from_raw(raw: *mut c_void) -> Result<Self, PluginError> {
        NonNull::new(raw)
            .map(|raw| Self {
                raw,
                attached: Cell::new(false),
            })
            .ok_or_else(|| PluginError::Editor("plugin returned a null view".into()))
    }

    /// Raw interface pointer, for the host frame callback.
    pub fn as_ptr(&self) -> *mut c_void {
        self.raw.as_ptr()
    }

    /// True while the view is attached to a parent window.
    pub fn is_attached(&self) -> bool {
        self.attached.get()
    }

    /// Ask the plugin whether it supports one platform type string.
    pub fn is_platform_type_supported(&self, platform: &str) -> bool {
        let Ok(platform) = std::ffi::CString::new(platform) else {
            return false;
        };
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<PlugViewVtbl>(object) };
        // SAFETY: `object` is a live view and the string is NUL-terminated.
        (unsafe { ((*table).is_platform_type_supported)(object, platform.as_ptr().cast::<u8>()) })
            == K_RESULT_OK
    }

    /// Attach the view to a parent window handle and return its size.
    pub fn attach(&mut self, parent: u64) -> Result<EditorSize, PluginError> {
        if self.attached.get() {
            return Err(PluginError::Editor("view is already attached".into()));
        }
        if parent == 0 {
            return Err(PluginError::Editor("parent handle is zero".into()));
        }
        if !self.is_platform_type_supported(crate::gui::PLATFORM_WINDOW) {
            return Err(PluginError::Editor(
                "plugin does not support HWND views".into(),
            ));
        }
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<PlugViewVtbl>(object) };
        let platform = c"HWND";
        // SAFETY: `object` is a live view and the parent is a real window.
        let result = unsafe {
            ((*table).attached)(
                object,
                parent as usize as *mut c_void,
                platform.as_ptr().cast::<u8>(),
            )
        };
        if result != K_RESULT_OK {
            return Err(PluginError::Editor(format!(
                "IPlugView::attached returned {result}"
            )));
        }
        self.attached.set(true);
        self.size()
    }

    /// Size the plugin reports for its view.
    pub fn size(&self) -> Result<EditorSize, PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<PlugViewVtbl>(object) };
        let mut rect = ViewRect::default();
        // SAFETY: `object` is a live view and `rect` is writable.
        let result = unsafe { ((*table).get_size)(object, &mut rect) };
        if result != K_RESULT_OK {
            return Err(PluginError::Editor(format!(
                "IPlugView::getSize returned {result}"
            )));
        }
        EditorSize::new(
            u32::try_from(rect.width()).map_err(|_| PluginError::Editor("view width".into()))?,
            u32::try_from(rect.height()).map_err(|_| PluginError::Editor("view height".into()))?,
        )
    }

    /// True when the plugin lets the host resize the view.
    pub fn can_resize(&self) -> bool {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<PlugViewVtbl>(object) };
        // SAFETY: `object` is a live view.
        unsafe { ((*table).can_resize)(object) == K_RESULT_OK }
    }

    /// Tell the plugin that its view has a new size.
    pub fn on_size(&mut self, size: EditorSize) -> Result<(), PluginError> {
        let mut rect = ViewRect {
            left: 0,
            top: 0,
            right: size.width as i32,
            bottom: size.height as i32,
        };
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<PlugViewVtbl>(object) };
        // SAFETY: `object` is a live view and `rect` is readable and writable.
        let result = unsafe { ((*table).on_size)(object, &mut rect) };
        if result == K_RESULT_OK {
            Ok(())
        } else {
            Err(PluginError::Editor(format!(
                "IPlugView::onSize returned {result}"
            )))
        }
    }

    /// Give the view a host frame, or clear it with a null pointer.
    ///
    /// # Safety
    ///
    /// `frame` must be null or a live `IPlugFrame` that outlives the view.
    pub unsafe fn set_frame(&mut self, frame: *mut c_void) -> Result<(), PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<PlugViewVtbl>(object) };
        // SAFETY: the caller guarantees the frame lifetime.
        let result = unsafe { ((*table).set_frame)(object, frame) };
        if result == K_RESULT_OK {
            Ok(())
        } else {
            Err(PluginError::Editor(format!(
                "IPlugView::setFrame returned {result}"
            )))
        }
    }

    /// Ask the plugin to destroy its platform view. Safe to call twice.
    pub fn removed(&mut self) -> Result<(), PluginError> {
        if !self.attached.get() {
            return Ok(());
        }
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<PlugViewVtbl>(object) };
        // SAFETY: `object` is a live attached view.
        let result = unsafe { ((*table).removed)(object) };
        self.attached.set(false);
        if result == K_RESULT_OK {
            Ok(())
        } else {
            Err(PluginError::Editor(format!(
                "IPlugView::removed returned {result}"
            )))
        }
    }
}

impl Drop for PluginView {
    fn drop(&mut self) {
        let _ = self.removed();
        // SAFETY: the view holds one reference. Every slot of an interface
        // starts with `FUnknown::release`.
        unsafe { release(self.raw.as_ptr()) };
    }
}

#[repr(C)]
#[allow(dead_code)]
struct ControllerVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    initialize: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    terminate: unsafe extern "system" fn(*mut c_void) -> TResult,
    set_component_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    set_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    get_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    get_parameter_count: unsafe extern "system" fn(*mut c_void) -> i32,
    get_parameter_info: unsafe extern "system" fn(*mut c_void, i32, *mut ParameterInfo) -> TResult,
    get_param_string_by_value:
        unsafe extern "system" fn(*mut c_void, u32, f64, *mut u16) -> TResult,
    get_param_value_by_string:
        unsafe extern "system" fn(*mut c_void, u32, *const u16, *mut f64) -> TResult,
    normalized_param_to_plain: unsafe extern "system" fn(*mut c_void, u32, f64) -> f64,
    plain_param_to_normalized: unsafe extern "system" fn(*mut c_void, u32, f64) -> f64,
    get_param_normalized: unsafe extern "system" fn(*mut c_void, u32) -> f64,
    set_param_normalized: unsafe extern "system" fn(*mut c_void, u32, f64) -> TResult,
    set_component_handler: unsafe extern "system" fn(*mut c_void, *mut c_void) -> TResult,
    create_view: unsafe extern "system" fn(*mut c_void, *const u8) -> *mut c_void,
}

impl Controller {
    /// Create the vendor `IPlugView` for type `editor`.
    fn create_view(&self) -> Result<PluginView, PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ControllerVtbl>(object) };
        // SAFETY: `object` is a live controller and the type string is
        // NUL-terminated.
        let raw = unsafe { ((*table).create_view)(object, c"editor".as_ptr().cast::<u8>()) };
        // SAFETY: `createView` returns one `IPlugView` reference or null.
        unsafe { PluginView::from_raw(raw) }
    }
}

/// One parameter reported by the edit controller.
#[derive(Clone, Debug, PartialEq)]
pub struct Vst3ParamInfo {
    /// Stable parameter id.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// Unit string.
    pub units: String,
    /// Default normalized value.
    pub default: f64,
    /// Current normalized value.
    pub value: f64,
    /// Discrete step count, zero for continuous values.
    pub steps: i32,
    /// VST3 parameter flags.
    pub flags: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ParameterInfo {
    id: u32,
    title: [u16; 128],
    short_title: [u16; 128],
    units: [u16; 128],
    step_count: i32,
    default_normalized: f64,
    unit_id: u32,
    flags: i32,
}

const _: () = assert!(std::mem::size_of::<ParameterInfo>() == 792);

#[repr(C)]
struct StateStream {
    vtbl: *const StreamVtbl,
    data: Vec<u8>,
    position: usize,
}

impl StateStream {
    fn new(data: Vec<u8>) -> Self {
        Self {
            vtbl: &STREAM_VTBL,
            data,
            position: 0,
        }
    }
}

#[repr(C)]
struct StreamVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    read: unsafe extern "system" fn(*mut c_void, *mut c_void, i32, *mut i32) -> TResult,
    write: unsafe extern "system" fn(*mut c_void, *mut c_void, i32, *mut i32) -> TResult,
    seek: unsafe extern "system" fn(*mut c_void, i64, i32, *mut i64) -> TResult,
    tell: unsafe extern "system" fn(*mut c_void, *mut i64) -> TResult,
}

static STREAM_VTBL: StreamVtbl = StreamVtbl {
    query_interface: stream_query_interface,
    add_ref: host_add_ref,
    release: host_release,
    read: stream_read,
    write: stream_write,
    seek: stream_seek,
    tell: stream_tell,
};

unsafe extern "system" fn stream_query_interface(
    object: *mut c_void,
    iid: *const u8,
    out: *mut *mut c_void,
) -> TResult {
    if iid.is_null() || out.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let iid = unsafe { std::slice::from_raw_parts(iid, 16) };
    if iid == IID_BSTREAM || iid == IID_FUNKNOWN {
        unsafe { *out = object };
        K_RESULT_OK
    } else {
        unsafe { *out = std::ptr::null_mut() };
        -1
    }
}

unsafe extern "system" fn stream_read(
    object: *mut c_void,
    buffer: *mut c_void,
    num_bytes: i32,
    bytes_read: *mut i32,
) -> TResult {
    if object.is_null() || buffer.is_null() || num_bytes < 0 {
        return K_INVALID_ARGUMENT;
    }
    let stream = unsafe { &mut *(object.cast::<StateStream>()) };
    let available = stream.data.len().saturating_sub(stream.position);
    let count = available.min(num_bytes as usize);
    if count > 0 {
        unsafe {
            std::ptr::copy_nonoverlapping(
                stream.data.as_ptr().add(stream.position),
                buffer.cast::<u8>(),
                count,
            )
        };
        stream.position += count;
    }
    if !bytes_read.is_null() {
        unsafe { *bytes_read = count as i32 };
    }
    K_RESULT_OK
}

unsafe extern "system" fn stream_write(
    object: *mut c_void,
    buffer: *mut c_void,
    num_bytes: i32,
    bytes_written: *mut i32,
) -> TResult {
    if object.is_null() || buffer.is_null() || num_bytes < 0 {
        return K_INVALID_ARGUMENT;
    }
    let stream = unsafe { &mut *(object.cast::<StateStream>()) };
    let count = num_bytes as usize;
    let end = stream.position.saturating_add(count);
    if end > stream.data.len() {
        stream.data.resize(end, 0);
    }
    unsafe {
        std::ptr::copy_nonoverlapping(
            buffer.cast::<u8>(),
            stream.data.as_mut_ptr().add(stream.position),
            count,
        )
    };
    stream.position = end;
    if !bytes_written.is_null() {
        unsafe { *bytes_written = count as i32 };
    }
    K_RESULT_OK
}

unsafe extern "system" fn stream_seek(
    object: *mut c_void,
    position: i64,
    mode: i32,
    result: *mut i64,
) -> TResult {
    if object.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let stream = unsafe { &mut *(object.cast::<StateStream>()) };
    let base = match mode {
        0 => 0,
        1 => stream.position as i64,
        2 => stream.data.len() as i64,
        _ => return K_INVALID_ARGUMENT,
    };
    let target = match base.checked_add(position) {
        Some(target) if target >= 0 => target,
        _ => return K_INVALID_ARGUMENT,
    };
    stream.position = target as usize;
    if !result.is_null() {
        unsafe { *result = target };
    }
    K_RESULT_OK
}

unsafe extern "system" fn stream_tell(object: *mut c_void, position: *mut i64) -> TResult {
    if object.is_null() || position.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let stream = unsafe { &*(object.cast::<StateStream>()) };
    unsafe { *position = stream.position as i64 };
    K_RESULT_OK
}

#[repr(C)]
#[allow(dead_code)]
struct ComponentHandlerVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    begin_edit: unsafe extern "system" fn(*mut c_void, u32) -> TResult,
    perform_edit: unsafe extern "system" fn(*mut c_void, u32, f64) -> TResult,
    end_edit: unsafe extern "system" fn(*mut c_void, u32) -> TResult,
    restart_component: unsafe extern "system" fn(*mut c_void, i32) -> TResult,
}

#[repr(C)]
struct ComponentHandler {
    vtbl: *const ComponentHandlerVtbl,
}

static COMPONENT_HANDLER_VTBL: ComponentHandlerVtbl = ComponentHandlerVtbl {
    query_interface: handler_query_interface,
    add_ref: host_add_ref,
    release: host_release,
    begin_edit: handler_begin_edit,
    perform_edit: handler_perform_edit,
    end_edit: handler_end_edit,
    restart_component: handler_restart_component,
};

static COMPONENT_HANDLER: OnceLock<usize> = OnceLock::new();

unsafe extern "system" fn handler_query_interface(
    object: *mut c_void,
    iid: *const u8,
    out: *mut *mut c_void,
) -> TResult {
    if iid.is_null() || out.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let iid = unsafe { std::slice::from_raw_parts(iid, 16) };
    if iid == IID_COMPONENT_HANDLER || iid == IID_FUNKNOWN {
        unsafe { *out = object };
        K_RESULT_OK
    } else {
        unsafe { *out = std::ptr::null_mut() };
        -1
    }
}

unsafe extern "system" fn handler_begin_edit(_object: *mut c_void, _id: u32) -> TResult {
    K_RESULT_OK
}

unsafe extern "system" fn handler_perform_edit(
    _object: *mut c_void,
    _id: u32,
    _value: f64,
) -> TResult {
    K_RESULT_OK
}

unsafe extern "system" fn handler_end_edit(_object: *mut c_void, _id: u32) -> TResult {
    K_RESULT_OK
}

unsafe extern "system" fn handler_restart_component(_object: *mut c_void, _flags: i32) -> TResult {
    K_RESULT_OK
}

fn component_handler() -> *mut c_void {
    let address = *COMPONENT_HANDLER.get_or_init(|| {
        let handler = ComponentHandler {
            vtbl: &COMPONENT_HANDLER_VTBL,
        };
        Box::into_raw(Box::new(handler)) as usize
    });
    address as *mut c_void
}

/// The module entry point. `GetPluginFactory` takes no arguments.
type Vst3FactoryFn = unsafe extern "system" fn() -> *mut c_void;

/// Read the vtable pointer at the front of one COM object.
///
/// # Safety
///
/// `object` must point to a live object whose first field is a vtable pointer.
unsafe fn vtbl<T>(object: *mut c_void) -> *const T {
    let table = unsafe { object.cast::<*const T>().read() };
    debug_assert!(!table.is_null(), "an interface object has no vtable");
    table
}

/// Release one interface reference.
///
/// # Safety
///
/// `object` must be a live interface object with a full `FUnknown` prefix.
unsafe fn release(object: *mut c_void) {
    let table = unsafe { vtbl::<UnknownVtbl>(object) };
    // SAFETY: the first three vtable slots of every VST3 interface are
    // `FUnknown::release`, and `object` is one of them.
    unsafe { ((*table).release)(object) };
}

struct Factory {
    raw: NonNull<c_void>,
}

impl Factory {
    /// # Safety
    ///
    /// `raw` must be a live `IPluginFactory` returned by the module.
    unsafe fn from_raw(raw: *mut c_void) -> Result<Self, PluginError> {
        NonNull::new(raw)
            .map(|raw| Self { raw })
            .ok_or_else(|| PluginError::Ffi("GetPluginFactory returned null".into()))
    }

    fn count_classes(&self) -> i32 {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<FactoryVtbl>(object) };
        // SAFETY: `object` is a live factory.
        unsafe { ((*table).count_classes)(object) }
    }

    fn class_info(&self, index: i32) -> Result<PClassInfo, PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<FactoryVtbl>(object) };
        let mut info = PClassInfo::EMPTY;
        // SAFETY: `object` is a live factory and `info` is a writable struct.
        let result = unsafe { ((*table).get_class_info)(object, index, &mut info) };
        if result == K_RESULT_OK {
            Ok(info)
        } else {
            Err(PluginError::Ffi(format!(
                "getClassInfo({index}) returned {result}"
            )))
        }
    }

    /// Version 2 class info, when the factory implements `IPluginFactory3`.
    /// A factory that does not support it returns `None`; the caller then uses
    /// the base category only.
    fn class_info2(&self, index: i32) -> Option<PClassInfo2> {
        let object = self.raw.as_ptr();
        let unknown = unsafe { vtbl::<UnknownVtbl>(object) };
        let mut factory = std::ptr::null_mut();
        // SAFETY: `object` is a live factory and `factory` is writable.
        let queried = unsafe {
            ((*unknown).query_interface)(object, IID_PLUGIN_FACTORY3.as_ptr(), &mut factory)
        };
        if queried != K_RESULT_OK || factory.is_null() {
            return None;
        }
        let table = unsafe { vtbl::<Factory2Vtbl>(factory) };
        let mut info = PClassInfo2::EMPTY;
        // SAFETY: `factory` is a live IPluginFactory3 and `info` is writable.
        let result = unsafe { ((*table).get_class_info2)(factory, index, &mut info) };
        // SAFETY: `queryInterface` returned one reference.
        unsafe { release(factory) };
        (result == K_RESULT_OK).then_some(info)
    }

    fn create(&self, cid: &[u8; 16]) -> Result<*mut c_void, PluginError> {
        self.create_with_iid(cid, &IID_COMPONENT)
    }

    fn create_controller(&self, cid: &[u8; 16]) -> Result<*mut c_void, PluginError> {
        self.create_with_iid(cid, &IID_EDIT_CONTROLLER)
    }

    fn create_with_iid(&self, cid: &[u8; 16], iid: &[u8; 16]) -> Result<*mut c_void, PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<FactoryVtbl>(object) };
        let mut instance = std::ptr::null_mut();
        // SAFETY: `object` is a live factory and `instance` is writable.
        let result = unsafe {
            ((*table).create_instance)(object, cid.as_ptr(), iid.as_ptr(), &mut instance)
        };
        if result == K_RESULT_OK && !instance.is_null() {
            Ok(instance)
        } else {
            Err(PluginError::Ffi(format!(
                "createInstance returned {result}"
            )))
        }
    }
}

/// A class entry that holds an audio processor.
struct ClassInfo {
    cid: [u8; 16],
    name: String,
    is_instrument: bool,
}

impl Drop for Factory {
    fn drop(&mut self) {
        // SAFETY: the factory holds one reference from the module.
        unsafe { release(self.raw.as_ptr()) };
    }
}

struct Component {
    raw: NonNull<c_void>,
    /// Set after a successful `initialize`, so `terminate` runs exactly once
    /// and only for an initialized component.
    initialized: Cell<bool>,
}

impl Component {
    /// # Safety
    ///
    /// `raw` must be a live `IComponent`.
    unsafe fn from_raw(raw: *mut c_void) -> Result<Self, PluginError> {
        NonNull::new(raw)
            .map(|raw| Self {
                raw,
                initialized: Cell::new(false),
            })
            .ok_or_else(|| PluginError::Ffi("component is null".into()))
    }

    fn initialize(&self, host: *mut c_void) -> Result<(), PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ComponentVtbl>(object) };
        // SAFETY: `object` is a live component and `host` is a live host
        // application object.
        let result = unsafe { ((*table).initialize)(object, host) };
        if result == K_RESULT_OK {
            self.initialized.set(true);
            Ok(())
        } else {
            Err(PluginError::Ffi(format!("initialize returned {result}")))
        }
    }

    fn terminate(&self) {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ComponentVtbl>(object) };
        // SAFETY: `object` is a live, initialized component.
        unsafe { ((*table).terminate)(object) };
    }

    fn controller_class_id(&self) -> Result<[u8; 16], PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ComponentVtbl>(object) };
        let mut cid = [0u8; 16];
        // SAFETY: `object` is a live component and `cid` is a writable TUID.
        let result = unsafe { ((*table).get_controller_class_id)(object, cid.as_mut_ptr()) };
        if result == K_RESULT_OK && cid != [0; 16] {
            Ok(cid)
        } else {
            Err(PluginError::Ffi(format!(
                "getControllerClassId returned {result}"
            )))
        }
    }

    fn state(&self) -> Result<Vec<u8>, PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ComponentVtbl>(object) };
        let mut stream = StateStream::new(Vec::new());
        // SAFETY: `object` is a live component and the stream is a live
        // IBStream for the duration of the call.
        let result = unsafe {
            ((*table).get_state)(object, (&mut stream as *mut StateStream).cast::<c_void>())
        };
        if result == K_RESULT_OK {
            Ok(stream.data)
        } else {
            Err(PluginError::Ffi(format!("getState returned {result}")))
        }
    }

    fn set_state(&self, bytes: &[u8]) -> Result<(), PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ComponentVtbl>(object) };
        let mut stream = StateStream::new(bytes.to_vec());
        // SAFETY: `object` is a live component and the stream owns a copy of
        // the bytes for the duration of the call.
        let result = unsafe {
            ((*table).set_state)(object, (&mut stream as *mut StateStream).cast::<c_void>())
        };
        if result == K_RESULT_OK {
            Ok(())
        } else {
            Err(PluginError::Ffi(format!("setState returned {result}")))
        }
    }

    fn bus_count(&self, media: i32, direction: i32) -> i32 {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ComponentVtbl>(object) };
        // SAFETY: `object` is a live component.
        unsafe { ((*table).get_bus_count)(object, media, direction) }
    }

    fn query_interface(&self, iid: &[u8; 16]) -> Result<*mut c_void, PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ComponentVtbl>(object) };
        let mut interface = std::ptr::null_mut();
        // SAFETY: `object` is a live component and `interface` is writable.
        let result = unsafe { ((*table).query_interface)(object, iid.as_ptr(), &mut interface) };
        if result == K_RESULT_OK && !interface.is_null() {
            Ok(interface)
        } else {
            Err(PluginError::Ffi(format!(
                "queryInterface(IAudioProcessor) returned {result}"
            )))
        }
    }

    fn activate_bus(
        &self,
        media: i32,
        direction: i32,
        index: i32,
        active: bool,
    ) -> Result<(), PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ComponentVtbl>(object) };
        // SAFETY: `object` is a live component.
        let result =
            unsafe { ((*table).activate_bus)(object, media, direction, index, u8::from(active)) };
        if result == K_RESULT_OK {
            Ok(())
        } else {
            Err(PluginError::Ffi(format!(
                "activateBus({direction}, {index}) returned {result}"
            )))
        }
    }

    fn set_active(&self, active: bool) -> Result<(), PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ComponentVtbl>(object) };
        // SAFETY: `object` is a live component.
        let result = unsafe { ((*table).set_active)(object, u8::from(active)) };
        if result == K_RESULT_OK {
            Ok(())
        } else {
            Err(PluginError::Ffi(format!("setActive returned {result}")))
        }
    }
}

fn connection_point(object: *mut c_void) -> Result<*mut c_void, PluginError> {
    let table = unsafe { vtbl::<UnknownVtbl>(object) };
    let mut point = std::ptr::null_mut();
    // SAFETY: `object` is a live component or controller and `point` is
    // writable.
    let result =
        unsafe { ((*table).query_interface)(object, IID_CONNECTION_POINT.as_ptr(), &mut point) };
    if result == K_RESULT_OK && !point.is_null() {
        Ok(point)
    } else {
        Err(PluginError::Ffi(format!(
            "queryInterface(IConnectionPoint) returned {result}"
        )))
    }
}

/// A two-way processor/controller connection. It is disconnected and the
/// queried references are released before the objects drop.
struct Connection {
    component: NonNull<c_void>,
    controller: NonNull<c_void>,
}

impl Connection {
    fn connect(component: *mut c_void, controller: *mut c_void) -> Option<Self> {
        let component_point = connection_point(component).ok()?;
        let controller_point = connection_point(controller).ok()?;
        let component_table = unsafe { vtbl::<ConnectionPointVtbl>(component_point) };
        let controller_table = unsafe { vtbl::<ConnectionPointVtbl>(controller_point) };
        // SAFETY: both pointers are live IConnectionPoint objects from QI.
        let first = unsafe { ((*component_table).connect)(component_point, controller_point) };
        let second = unsafe { ((*controller_table).connect)(controller_point, component_point) };
        if first != K_RESULT_OK && second != K_RESULT_OK {
            unsafe {
                release(component_point);
                release(controller_point);
            }
            return None;
        }
        Some(Self {
            component: NonNull::new(component_point)?,
            controller: NonNull::new(controller_point)?,
        })
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        let component = self.component.as_ptr();
        let controller = self.controller.as_ptr();
        let component_table = unsafe { vtbl::<ConnectionPointVtbl>(component) };
        let controller_table = unsafe { vtbl::<ConnectionPointVtbl>(controller) };
        // SAFETY: both connection points are live and were connected.
        unsafe {
            ((*component_table).disconnect)(component, controller);
            ((*controller_table).disconnect)(controller, component);
            release(component);
            release(controller);
        }
    }
}

impl Drop for Component {
    fn drop(&mut self) {
        if self.initialized.get() {
            self.terminate();
        }
        // SAFETY: the component holds one reference.
        unsafe { release(self.raw.as_ptr()) };
    }
}

struct Controller {
    raw: NonNull<c_void>,
    initialized: Cell<bool>,
}

impl Controller {
    /// # Safety
    ///
    /// `raw` must be a live `IEditController`.
    unsafe fn from_raw(raw: *mut c_void) -> Result<Self, PluginError> {
        NonNull::new(raw)
            .map(|raw| Self {
                raw,
                initialized: Cell::new(false),
            })
            .ok_or_else(|| PluginError::Ffi("edit controller is null".into()))
    }

    fn initialize(&self, host: *mut c_void) -> Result<(), PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ControllerVtbl>(object) };
        // SAFETY: `object` is a live controller and `host` is a live host
        // application object.
        let result = unsafe { ((*table).initialize)(object, host) };
        if result == K_RESULT_OK {
            self.initialized.set(true);
            Ok(())
        } else {
            Err(PluginError::Ffi(format!(
                "controller initialize returned {result}"
            )))
        }
    }

    fn set_component_handler(&self) {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ControllerVtbl>(object) };
        // SAFETY: `object` is a live controller and the handler is leaked for
        // the process lifetime.
        unsafe { ((*table).set_component_handler)(object, component_handler()) };
    }

    fn set_component_state(&self, bytes: &[u8]) -> Result<(), PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ControllerVtbl>(object) };
        let mut stream = StateStream::new(bytes.to_vec());
        // SAFETY: `object` is a live controller and the stream owns the bytes.
        let result = unsafe {
            ((*table).set_component_state)(
                object,
                (&mut stream as *mut StateStream).cast::<c_void>(),
            )
        };
        if result == K_RESULT_OK || result == K_NOT_IMPLEMENTED {
            Ok(())
        } else {
            Err(PluginError::Ffi(format!(
                "setComponentState returned {result}"
            )))
        }
    }

    fn state(&self) -> Result<Vec<u8>, PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ControllerVtbl>(object) };
        let mut stream = StateStream::new(Vec::new());
        // SAFETY: `object` is a live controller and the stream is a live
        // IBStream for the duration of the call.
        let result = unsafe {
            ((*table).get_state)(object, (&mut stream as *mut StateStream).cast::<c_void>())
        };
        if result == K_RESULT_OK {
            Ok(stream.data)
        } else if result == K_NOT_IMPLEMENTED {
            Ok(Vec::new())
        } else {
            Err(PluginError::Ffi(format!(
                "controller getState returned {result}"
            )))
        }
    }

    fn set_state(&self, bytes: &[u8]) -> Result<(), PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ControllerVtbl>(object) };
        let mut stream = StateStream::new(bytes.to_vec());
        // SAFETY: `object` is a live controller and the stream owns the bytes.
        let result = unsafe {
            ((*table).set_state)(object, (&mut stream as *mut StateStream).cast::<c_void>())
        };
        if result == K_RESULT_OK || result == K_NOT_IMPLEMENTED {
            Ok(())
        } else {
            Err(PluginError::Ffi(format!(
                "controller setState returned {result}"
            )))
        }
    }

    fn parameter_count(&self) -> i32 {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ControllerVtbl>(object) };
        // SAFETY: `object` is a live controller.
        unsafe { ((*table).get_parameter_count)(object) }
    }

    fn parameter_info(&self, index: i32) -> Result<ParameterInfo, PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ControllerVtbl>(object) };
        let mut info = ParameterInfo {
            id: 0,
            title: [0; 128],
            short_title: [0; 128],
            units: [0; 128],
            step_count: 0,
            default_normalized: 0.0,
            unit_id: 0,
            flags: 0,
        };
        // SAFETY: `object` is a live controller and `info` is writable.
        let result = unsafe { ((*table).get_parameter_info)(object, index, &mut info) };
        if result == K_RESULT_OK {
            Ok(info)
        } else {
            Err(PluginError::Ffi(format!(
                "getParameterInfo({index}) returned {result}"
            )))
        }
    }

    fn parameter(&self, id: u32) -> f64 {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ControllerVtbl>(object) };
        // SAFETY: `object` is a live controller.
        unsafe { ((*table).get_param_normalized)(object, id) }
    }

    fn set_parameter(&self, id: u32, value: f64) -> Result<(), PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ControllerVtbl>(object) };
        // SAFETY: `object` is a live controller.
        let result = unsafe { ((*table).set_param_normalized)(object, id, value) };
        if result == K_RESULT_OK {
            Ok(())
        } else {
            Err(PluginError::Ffi(format!(
                "setParamNormalized({id}) returned {result}"
            )))
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        if self.initialized.get() {
            let object = self.raw.as_ptr();
            let table = unsafe { vtbl::<ControllerVtbl>(object) };
            // SAFETY: `object` is a live, initialized controller.
            unsafe { ((*table).terminate)(object) };
        }
        // SAFETY: the controller holds one reference.
        unsafe { release(self.raw.as_ptr()) };
    }
}

struct Processor {
    raw: NonNull<c_void>,
}

impl Processor {
    /// # Safety
    ///
    /// `raw` must be a live `IAudioProcessor`.
    unsafe fn from_raw(raw: *mut c_void) -> Result<Self, PluginError> {
        NonNull::new(raw)
            .map(|raw| Self { raw })
            .ok_or_else(|| PluginError::Ffi("audio processor is null".into()))
    }

    fn set_bus_arrangements(&self, input: &[u64], output: &[u64]) -> Result<(), PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ProcessorVtbl>(object) };
        // SAFETY: `object` is a live processor and the arrays hold one entry
        // per bus in each direction.
        let result = unsafe {
            ((*table).set_bus_arrangements)(
                object,
                input.as_ptr(),
                input.len() as i32,
                output.as_ptr(),
                output.len() as i32,
            )
        };
        if result == K_RESULT_OK {
            Ok(())
        } else {
            Err(PluginError::Ffi(format!(
                "setBusArrangements returned {result}"
            )))
        }
    }

    fn bus_arrangement(&self, direction: i32, index: i32) -> Result<u64, PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ProcessorVtbl>(object) };
        let mut arrangement = 0u64;
        // SAFETY: `object` is a live processor and `arrangement` is writable.
        let result =
            unsafe { ((*table).get_bus_arrangement)(object, direction, index, &mut arrangement) };
        if result == K_RESULT_OK && arrangement != 0 {
            Ok(arrangement)
        } else {
            Err(PluginError::Ffi(format!(
                "getBusArrangement returned {result} and {arrangement:#x}"
            )))
        }
    }

    fn supports_f32(&self) -> bool {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ProcessorVtbl>(object) };
        // SAFETY: `object` is a live processor. Zero asks for 32-bit samples.
        unsafe { ((*table).can_process_sample_size)(object, 0) == K_RESULT_OK }
    }

    fn latency(&self) -> u32 {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ProcessorVtbl>(object) };
        // SAFETY: `object` is a live processor.
        unsafe { ((*table).get_latency_samples)(object) }
    }

    fn tail(&self) -> u32 {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ProcessorVtbl>(object) };
        // SAFETY: `object` is a live processor.
        unsafe { ((*table).get_tail_samples)(object) }
    }

    fn setup(&self, sample_rate: f64, max_frames: usize) -> Result<(), PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ProcessorVtbl>(object) };
        let setup = ProcessSetup {
            process_mode: 0,
            symbolic_sample_size: 0,
            max_samples_per_block: max_frames as i32,
            sample_rate,
        };
        // SAFETY: `object` is a live, inactive processor and `setup` is a
        // valid struct for the call.
        let result = unsafe { ((*table).setup_processing)(object, &setup) };
        if result == K_RESULT_OK {
            Ok(())
        } else {
            Err(PluginError::Ffi(format!(
                "setupProcessing returned {result}"
            )))
        }
    }

    fn set_processing(&self, on: bool) -> Result<(), PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ProcessorVtbl>(object) };
        // SAFETY: `object` is a live processor.
        let result = unsafe { ((*table).set_processing)(object, u8::from(on)) };
        if result == K_RESULT_OK {
            Ok(())
        } else {
            Err(PluginError::Ffi(format!("setProcessing returned {result}")))
        }
    }

    fn process(&self, data: &mut ProcessData) -> Result<(), PluginError> {
        let object = self.raw.as_ptr();
        let table = unsafe { vtbl::<ProcessorVtbl>(object) };
        // SAFETY: `object` is a live processor in the processing state, and
        // `data` points at valid planar buffers for this call.
        let result = unsafe { ((*table).process)(object, data) };
        if result == K_RESULT_OK {
            Ok(())
        } else {
            Err(PluginError::Ffi(format!("process returned {result}")))
        }
    }
}

impl Drop for Processor {
    fn drop(&mut self) {
        // SAFETY: the processor holds one reference.
        unsafe { release(self.raw.as_ptr()) };
    }
}

#[allow(dead_code)]
struct HostVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    get_name: unsafe extern "system" fn(*mut c_void, *mut u16) -> TResult,
    create_instance:
        unsafe extern "system" fn(*mut c_void, *const u8, *const u8, *mut *mut c_void) -> TResult,
}

#[repr(C)]
#[allow(dead_code)]
struct HostApplication {
    vtbl: *const HostVtbl,
}

static HOST_VTBL: HostVtbl = HostVtbl {
    query_interface: host_query_interface,
    add_ref: host_add_ref,
    release: host_release,
    get_name: host_get_name,
    create_instance: host_create_instance,
};

static HOST: OnceLock<usize> = OnceLock::new();

unsafe extern "system" fn host_query_interface(
    object: *mut c_void,
    iid: *const u8,
    out: *mut *mut c_void,
) -> TResult {
    if iid.is_null() || out.is_null() {
        return K_INVALID_ARGUMENT;
    }
    // SAFETY: VST3 interface ids are 16 bytes.
    let iid = unsafe { std::slice::from_raw_parts(iid, 16) };
    if iid == IID_HOST_APPLICATION || iid == IID_FUNKNOWN {
        // SAFETY: `out` was checked above.
        unsafe { *out = object };
        K_RESULT_OK
    } else {
        // SAFETY: `out` was checked above.
        unsafe { *out = std::ptr::null_mut() };
        -1
    }
}

unsafe extern "system" fn host_add_ref(_object: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn host_release(_object: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn host_get_name(_object: *mut c_void, name: *mut u16) -> TResult {
    if name.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let units: Vec<u16> = "RustDAW".encode_utf16().chain(std::iter::once(0)).collect();
    if units.len() > 128 {
        return K_INVALID_ARGUMENT;
    }
    // SAFETY: `name` points at a String128 buffer from the plugin.
    unsafe { std::ptr::copy_nonoverlapping(units.as_ptr(), name, units.len()) };
    K_RESULT_OK
}

unsafe extern "system" fn host_create_instance(
    _object: *mut c_void,
    cid: *const u8,
    iid: *const u8,
    out: *mut *mut c_void,
) -> TResult {
    if cid.is_null() || iid.is_null() || out.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let cid = unsafe { std::slice::from_raw_parts(cid, 16) };
    let iid = unsafe { std::slice::from_raw_parts(iid, 16) };
    if cid == IID_MESSAGE && (iid == IID_MESSAGE || iid == IID_FUNKNOWN) {
        let message = Box::new(Message {
            vtbl: &MESSAGE_VTBL,
            id: None,
            attributes: attribute_list(),
        });
        unsafe { *out = Box::into_raw(message).cast::<c_void>() };
        K_RESULT_OK
    } else if cid == IID_ATTRIBUTE_LIST && (iid == IID_ATTRIBUTE_LIST || iid == IID_FUNKNOWN) {
        unsafe { *out = attribute_list().cast::<c_void>() };
        K_RESULT_OK
    } else {
        unsafe { *out = std::ptr::null_mut() };
        K_RESULT_FALSE
    }
}

#[repr(C)]
struct Message {
    vtbl: *const MessageVtbl,
    id: Option<std::ffi::CString>,
    attributes: *mut AttributeList,
}

#[repr(C)]
struct MessageVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    get_message_id: unsafe extern "system" fn(*mut c_void) -> *const i8,
    set_message_id: unsafe extern "system" fn(*mut c_void, *const i8),
    get_attributes: unsafe extern "system" fn(*mut c_void) -> *mut c_void,
}

#[repr(C)]
struct AttributeList {
    vtbl: *const AttributeListVtbl,
    ints: std::sync::Mutex<std::collections::HashMap<String, i64>>,
    floats: std::sync::Mutex<std::collections::HashMap<String, f64>>,
    strings: std::sync::Mutex<std::collections::HashMap<String, Vec<u16>>>,
}

#[repr(C)]
struct AttributeListVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    set_int: unsafe extern "system" fn(*mut c_void, *const i8, i64) -> TResult,
    get_int: unsafe extern "system" fn(*mut c_void, *const i8, *mut i64) -> TResult,
    set_float: unsafe extern "system" fn(*mut c_void, *const i8, f64) -> TResult,
    get_float: unsafe extern "system" fn(*mut c_void, *const i8, *mut f64) -> TResult,
    set_string: unsafe extern "system" fn(*mut c_void, *const i8, *const u16) -> TResult,
    get_string: unsafe extern "system" fn(*mut c_void, *const i8, *mut u16, u32) -> TResult,
    set_binary: unsafe extern "system" fn(*mut c_void, *const i8, *const c_void, u32) -> TResult,
    get_binary:
        unsafe extern "system" fn(*mut c_void, *const i8, *mut *const c_void, *mut u32) -> TResult,
}

static MESSAGE_VTBL: MessageVtbl = MessageVtbl {
    query_interface: message_query_interface,
    add_ref: host_add_ref,
    release: message_release,
    get_message_id: message_id,
    set_message_id: message_set_id,
    get_attributes: message_attributes,
};

static ATTRIBUTE_LIST_VTBL: AttributeListVtbl = AttributeListVtbl {
    query_interface: attribute_query_interface,
    add_ref: host_add_ref,
    release: host_release,
    set_int: attribute_set_int,
    get_int: attribute_get_int,
    set_float: attribute_set_float,
    get_float: attribute_get_float,
    set_string: attribute_set_string,
    get_string: attribute_get_string,
    set_binary: attribute_set_binary,
    get_binary: attribute_get_binary,
};

static ATTRIBUTE_LIST: OnceLock<usize> = OnceLock::new();

fn attribute_list() -> *mut AttributeList {
    let address = *ATTRIBUTE_LIST.get_or_init(|| {
        let list = AttributeList {
            vtbl: &ATTRIBUTE_LIST_VTBL,
            ints: std::sync::Mutex::new(std::collections::HashMap::new()),
            floats: std::sync::Mutex::new(std::collections::HashMap::new()),
            strings: std::sync::Mutex::new(std::collections::HashMap::new()),
        };
        Box::into_raw(Box::new(list)) as usize
    });
    address as *mut AttributeList
}

unsafe extern "system" fn message_query_interface(
    object: *mut c_void,
    iid: *const u8,
    out: *mut *mut c_void,
) -> TResult {
    if iid.is_null() || out.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let iid = unsafe { std::slice::from_raw_parts(iid, 16) };
    if iid == IID_MESSAGE || iid == IID_FUNKNOWN {
        unsafe { *out = object };
        K_RESULT_OK
    } else {
        unsafe { *out = std::ptr::null_mut() };
        -1
    }
}

unsafe extern "system" fn message_release(object: *mut c_void) -> u32 {
    if !object.is_null() {
        drop(unsafe { Box::from_raw(object.cast::<Message>()) });
    }
    0
}

unsafe extern "system" fn message_id(object: *mut c_void) -> *const i8 {
    if object.is_null() {
        return std::ptr::null();
    }
    let message = unsafe { &*(object.cast::<Message>()) };
    message
        .id
        .as_ref()
        .map_or(std::ptr::null(), |id| id.as_ptr())
}

unsafe extern "system" fn message_set_id(object: *mut c_void, id: *const i8) {
    if object.is_null() || id.is_null() {
        return;
    }
    let message = unsafe { &mut *(object.cast::<Message>()) };
    message.id = Some(unsafe { std::ffi::CStr::from_ptr(id) }.to_owned());
}

unsafe extern "system" fn message_attributes(object: *mut c_void) -> *mut c_void {
    if object.is_null() {
        return std::ptr::null_mut();
    }
    let message = unsafe { &*(object.cast::<Message>()) };
    message.attributes.cast::<c_void>()
}

unsafe extern "system" fn attribute_query_interface(
    object: *mut c_void,
    iid: *const u8,
    out: *mut *mut c_void,
) -> TResult {
    if iid.is_null() || out.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let iid = unsafe { std::slice::from_raw_parts(iid, 16) };
    if iid == IID_ATTRIBUTE_LIST || iid == IID_FUNKNOWN {
        unsafe { *out = object };
        K_RESULT_OK
    } else {
        unsafe { *out = std::ptr::null_mut() };
        -1
    }
}

unsafe fn attribute_key(id: *const i8) -> Option<String> {
    if id.is_null() {
        None
    } else {
        Some(
            unsafe { std::ffi::CStr::from_ptr(id) }
                .to_string_lossy()
                .into_owned(),
        )
    }
}

unsafe extern "system" fn attribute_set_int(
    object: *mut c_void,
    id: *const i8,
    value: i64,
) -> TResult {
    let (Some(list), Some(key)) = (unsafe { object.cast::<AttributeList>().as_ref() }, unsafe {
        attribute_key(id)
    }) else {
        return K_INVALID_ARGUMENT;
    };
    list.ints.lock().unwrap().insert(key, value);
    K_RESULT_OK
}

unsafe extern "system" fn attribute_get_int(
    object: *mut c_void,
    id: *const i8,
    value: *mut i64,
) -> TResult {
    if value.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let (Some(list), Some(key)) = (unsafe { object.cast::<AttributeList>().as_ref() }, unsafe {
        attribute_key(id)
    }) else {
        return K_INVALID_ARGUMENT;
    };
    match list.ints.lock().unwrap().get(&key) {
        Some(found) => {
            unsafe { *value = *found };
            K_RESULT_OK
        }
        None => K_RESULT_FALSE,
    }
}

unsafe extern "system" fn attribute_set_float(
    object: *mut c_void,
    id: *const i8,
    value: f64,
) -> TResult {
    let (Some(list), Some(key)) = (unsafe { object.cast::<AttributeList>().as_ref() }, unsafe {
        attribute_key(id)
    }) else {
        return K_INVALID_ARGUMENT;
    };
    list.floats.lock().unwrap().insert(key, value);
    K_RESULT_OK
}

unsafe extern "system" fn attribute_get_float(
    object: *mut c_void,
    id: *const i8,
    value: *mut f64,
) -> TResult {
    if value.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let (Some(list), Some(key)) = (unsafe { object.cast::<AttributeList>().as_ref() }, unsafe {
        attribute_key(id)
    }) else {
        return K_INVALID_ARGUMENT;
    };
    match list.floats.lock().unwrap().get(&key) {
        Some(found) => {
            unsafe { *value = *found };
            K_RESULT_OK
        }
        None => K_RESULT_FALSE,
    }
}

unsafe extern "system" fn attribute_set_string(
    object: *mut c_void,
    id: *const i8,
    value: *const u16,
) -> TResult {
    let (Some(list), Some(key)) = (unsafe { object.cast::<AttributeList>().as_ref() }, unsafe {
        attribute_key(id)
    }) else {
        return K_INVALID_ARGUMENT;
    };
    let mut units = Vec::new();
    let mut index = 0;
    while !value.is_null() {
        let unit = unsafe { *value.add(index) };
        if unit == 0 {
            break;
        }
        units.push(unit);
        index += 1;
    }
    list.strings.lock().unwrap().insert(key, units);
    K_RESULT_OK
}

unsafe extern "system" fn attribute_get_string(
    object: *mut c_void,
    id: *const i8,
    value: *mut u16,
    size_in_bytes: u32,
) -> TResult {
    if value.is_null() {
        return K_INVALID_ARGUMENT;
    }
    let (Some(list), Some(key)) = (unsafe { object.cast::<AttributeList>().as_ref() }, unsafe {
        attribute_key(id)
    }) else {
        return K_INVALID_ARGUMENT;
    };
    let strings = list.strings.lock().unwrap();
    let Some(found) = strings.get(&key) else {
        return K_RESULT_FALSE;
    };
    let capacity = (size_in_bytes as usize / 2).saturating_sub(1);
    if found.len() > capacity {
        return K_RESULT_FALSE;
    }
    for (index, unit) in found.iter().enumerate() {
        unsafe { *value.add(index) = *unit };
    }
    unsafe { *value.add(found.len()) = 0 };
    K_RESULT_OK
}

unsafe extern "system" fn attribute_set_binary(
    _object: *mut c_void,
    _id: *const i8,
    _data: *const c_void,
    _size: u32,
) -> TResult {
    K_NOT_IMPLEMENTED
}

unsafe extern "system" fn attribute_get_binary(
    _object: *mut c_void,
    _id: *const i8,
    _data: *mut *const c_void,
    _size: *mut u32,
) -> TResult {
    K_NOT_IMPLEMENTED
}

/// One loaded VST3 module with one initialized audio processor.
///
/// The field order is the drop order: the processor, the component, the
/// factory and then the library. The module must stay mapped until every
/// object is released.
pub struct Vst3Instance {
    processor: Processor,
    controller: Option<Controller>,
    connection: Option<Connection>,
    component: Component,
    // Ownership only: these two keep the module and factory alive, and the
    // field order drops them after the objects they own.
    _factory: Factory,
    _library: Library,
    channels: usize,
    max_frames: usize,
    sample_rate: f64,
    latency: u32,
    tail: u32,
    active: bool,
    is_instrument: bool,
    params: Vec<Vst3ParamInfo>,
    /// Per-channel pointer lists, sized once at load. A block fills them in
    /// place, so the audio path does not allocate.
    input_ptrs: Vec<*mut f32>,
    output_ptrs: Vec<*mut f32>,
    /// One descriptor per component bus. The main bus points at the channel
    /// lists above; auxiliary buses stay empty.
    input_buses: Vec<AudioBusBuffers>,
    output_buses: Vec<AudioBusBuffers>,
}

impl Vst3Instance {
    /// Load a module and prepare it for 48 kHz and 1024-frame blocks.
    pub fn load(path: &Path) -> Result<Self, PluginError> {
        Self::load_with(path, 48_000.0, 1_024)
    }

    /// Load a module and prepare it for one sample rate and block size.
    pub fn load_with(
        path: &Path,
        sample_rate: f64,
        max_frames: usize,
    ) -> Result<Self, PluginError> {
        if !sample_rate.is_finite() || sample_rate <= 0.0 || max_frames == 0 {
            return Err(PluginError::InvalidValue);
        }
        if max_frames > i32::MAX as usize {
            return Err(PluginError::InvalidValue);
        }
        let module = inner_module(path)?;

        // SAFETY: the loader maps the file and runs the module's initializers.
        // Loading a native module is the risk this layer exists to contain;
        // only trusted files should reach it.
        let library = unsafe { Library::new(&module) }
            .map_err(|error| PluginError::Module(format!("{}: {error}", module.display())))?;

        // SAFETY: the symbol name is NUL-terminated. If it is absent, `get`
        // returns an error and the closure below is not called.
        let entry = unsafe { library.get::<Vst3FactoryFn>(b"GetPluginFactory\0") }
            .map_err(|error| PluginError::Module(format!("GetPluginFactory: {error}")))?;
        // SAFETY: the module exports a VST3 factory entry point.
        let factory = unsafe { Factory::from_raw(entry()) }?;

        let class = audio_class(&factory)?;
        let component = unsafe { Component::from_raw(factory.create(&class.cid)?) }?;
        let controller_class = component.controller_class_id().ok();
        component.initialize(host_application())?;
        let controller = match controller_class {
            Some(cid) => {
                let raw = factory.create_controller(&cid)?;
                let controller = unsafe { Controller::from_raw(raw) }?;
                controller.initialize(host_application())?;
                controller.set_component_handler();
                Some(controller)
            }
            None => None,
        };
        let connection = controller.as_ref().and_then(|controller| {
            Connection::connect(component.raw.as_ptr(), controller.raw.as_ptr())
        });
        let processor =
            unsafe { Processor::from_raw(component.query_interface(&IID_AUDIO_PROCESSOR)?) }?;

        let input_bus_count = component.bus_count(0, 0);
        let output_bus_count = component.bus_count(0, 1);
        // A generator has no audio input bus even when its factory category
        // does not carry the `Instrument` token.
        let is_instrument = class.is_instrument || input_bus_count == 0;
        if !(0..=MAX_CLASSES).contains(&input_bus_count)
            || !(1..=MAX_CLASSES).contains(&output_bus_count)
        {
            return Err(PluginError::Ffi(format!(
                "`{}` has {input_bus_count} audio buses in and {output_bus_count} out",
                class.name
            )));
        }
        if !processor.supports_f32() {
            return Err(PluginError::Ffi(format!(
                "`{}` does not process 32-bit samples",
                class.name
            )));
        }
        // An instrument has no audio input bus. Its output bus sets the
        // channel count, and the processor receives an empty input list.
        let output_arrangement = processor.bus_arrangement(1, 0)?;
        let channels = if input_bus_count == 0 {
            output_arrangement.count_ones() as usize
        } else {
            processor.bus_arrangement(0, 0)?.count_ones() as usize
        };
        let output_channels = output_arrangement.count_ones() as usize;
        if channels == 0 || channels > MAX_CHANNELS || channels != output_channels {
            return Err(PluginError::Ffi(format!(
                "`{}` has {channels} input and {output_channels} output channels; the host needs equal counts",
                class.name
            )));
        }

        let mut input_arrangements = Vec::with_capacity(input_bus_count as usize);
        for index in 0..input_bus_count {
            input_arrangements.push(processor.bus_arrangement(0, index)?);
        }
        let mut output_arrangements = Vec::with_capacity(output_bus_count as usize);
        for index in 0..output_bus_count {
            output_arrangements.push(if index == 0 {
                output_arrangement
            } else {
                processor
                    .bus_arrangement(1, index)
                    .unwrap_or(output_arrangement)
            });
        }
        processor.set_bus_arrangements(&input_arrangements, &output_arrangements)?;
        component.activate_bus(0, 1, 0, true)?;
        for index in 0..input_bus_count {
            component.activate_bus(0, 0, index, index == 0)?;
        }
        for index in 1..output_bus_count {
            component.activate_bus(0, 1, index, false)?;
        }
        processor.setup(sample_rate, max_frames)?;
        if let Some(controller) = &controller {
            if let Ok(component_state) = component.state() {
                if !component_state.is_empty() {
                    controller.set_component_state(&component_state)?;
                }
            }
        }
        let params = controller
            .as_ref()
            .map(collect_parameters)
            .unwrap_or_default();
        component.set_active(true)?;
        processor.set_processing(true)?;

        let latency = processor.latency();
        let tail = processor.tail();
        Ok(Self {
            processor,
            controller,
            connection,
            component,
            _factory: factory,
            _library: library,
            channels,
            max_frames,
            sample_rate,
            latency,
            tail,
            active: true,
            is_instrument,
            params,
            input_ptrs: vec![std::ptr::null_mut(); channels],
            output_ptrs: vec![std::ptr::null_mut(); channels],
            input_buses: vec![EMPTY_BUS; input_bus_count as usize],
            output_buses: vec![EMPTY_BUS; output_bus_count as usize],
        })
    }

    /// Channel count of the main input and output bus.
    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// Sample rate the processor was set up for.
    pub const fn sample_rate(&self) -> f64 {
        self.sample_rate
    }

    /// Largest block `process_block` accepts.
    pub const fn max_frames(&self) -> usize {
        self.max_frames
    }

    /// Processing delay in samples.
    pub const fn latency_samples(&self) -> u32 {
        self.latency
    }

    /// Samples that can follow the last input.
    pub const fn tail_samples(&self) -> u32 {
        self.tail
    }

    /// True when the factory class is an instrument, not an effect.
    pub const fn is_instrument(&self) -> bool {
        self.is_instrument
    }

    /// Parameters enumerated from the edit controller.
    pub fn parameters(&self) -> &[Vst3ParamInfo] {
        &self.params
    }

    /// Create the vendor `IPlugView` for the plugin editor. The instance must
    /// outlive the returned view and the window that hosts it.
    pub fn create_editor_view(&self) -> Result<PluginView, PluginError> {
        let controller = self
            .controller
            .as_ref()
            .ok_or_else(|| PluginError::Editor("plugin has no edit controller".into()))?;
        controller.create_view()
    }

    /// Current normalized value of one parameter.
    pub fn parameter(&self, id: u32) -> Option<f64> {
        let controller = self.controller.as_ref()?;
        self.params.iter().find(|param| param.id == id)?;
        Some(controller.parameter(id))
    }

    /// Change a normalized parameter value on the controller. The value is
    /// clamped to 0..=1 and stored in the controller state.
    pub fn set_parameter(&mut self, id: u32, value: f64) -> Result<(), PluginError> {
        if !value.is_finite() {
            return Err(PluginError::InvalidValue);
        }
        let controller = self
            .controller
            .as_ref()
            .ok_or(PluginError::InvalidParam { id })?;
        let param = self
            .params
            .iter_mut()
            .find(|param| param.id == id)
            .ok_or(PluginError::InvalidParam { id })?;
        let value = value.clamp(0.0, 1.0);
        controller.set_parameter(id, value)?;
        param.value = value;
        Ok(())
    }

    /// Save the component and controller state as one versioned blob.
    pub fn save_plugin_state(&self) -> Result<Vec<u8>, PluginError> {
        let component = self.component.state()?;
        let controller = match &self.controller {
            Some(controller) => controller.state()?,
            None => Vec::new(),
        };
        if component.len() > STATE_LIMIT || controller.len() > STATE_LIMIT {
            return Err(PluginError::StateTooLarge {
                bytes: component.len().max(controller.len()),
                limit: STATE_LIMIT,
            });
        }
        let mut state = Vec::with_capacity(20 + component.len() + controller.len());
        state.extend_from_slice(STATE_MAGIC);
        state.extend_from_slice(&STATE_VERSION.to_le_bytes());
        state.extend_from_slice(&(component.len() as u32).to_le_bytes());
        state.extend_from_slice(&(controller.len() as u32).to_le_bytes());
        state.extend_from_slice(&component);
        state.extend_from_slice(&controller);
        Ok(state)
    }

    /// Load a blob written by [`Self::save_plugin_state`].
    pub fn load_plugin_state(&mut self, bytes: &[u8]) -> Result<(), PluginError> {
        if bytes.len() < 20 || &bytes[..8] != STATE_MAGIC {
            return Err(PluginError::BadState("not a RustDAW VST3 state".into()));
        }
        let version = u32::from_le_bytes(bytes[8..12].try_into().unwrap());
        if version != STATE_VERSION {
            return Err(PluginError::BadState(format!(
                "VST3 state version {version} is not {STATE_VERSION}"
            )));
        }
        let component_len = u32::from_le_bytes(bytes[12..16].try_into().unwrap()) as usize;
        let controller_len = u32::from_le_bytes(bytes[16..20].try_into().unwrap()) as usize;
        if component_len > STATE_LIMIT || controller_len > STATE_LIMIT {
            return Err(PluginError::StateTooLarge {
                bytes: component_len.max(controller_len),
                limit: STATE_LIMIT,
            });
        }
        let expected = 20usize
            .checked_add(component_len)
            .and_then(|size| size.checked_add(controller_len))
            .ok_or_else(|| PluginError::BadState("state length overflows".into()))?;
        if expected != bytes.len() {
            return Err(PluginError::BadState(format!(
                "state has {} bytes, expected {expected}",
                bytes.len()
            )));
        }
        if self.controller.is_none() && controller_len != 0 {
            return Err(PluginError::BadState(
                "state has controller data but the plugin has no controller".into(),
            ));
        }
        let component = &bytes[20..20 + component_len];
        let controller = &bytes[20 + component_len..];
        let was_active = self.active;
        if was_active {
            self.processor.set_processing(false)?;
            self.component.set_active(false)?;
            self.active = false;
        }
        let result = self.apply_state(component, controller);
        if was_active {
            let reactivated = self.component.set_active(true).and_then(|()| {
                self.processor.set_processing(true)?;
                self.active = true;
                Ok(())
            });
            reactivated?;
            self.latency = self.processor.latency();
            self.tail = self.processor.tail();
        }
        result
    }

    fn apply_state(&mut self, component: &[u8], controller: &[u8]) -> Result<(), PluginError> {
        self.component.set_state(component)?;
        if let Some(controller_object) = &self.controller {
            controller_object.set_component_state(component)?;
            if !controller.is_empty() {
                controller_object.set_state(controller)?;
            }
        }
        if let Some(controller_object) = &self.controller {
            for param in &mut self.params {
                param.value = controller_object.parameter(param.id);
            }
        }
        Ok(())
    }

    /// True when the component is active and processing.
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Stop, change the sample rate or block size, start again.
    pub fn prepare(&mut self, sample_rate: f64, max_frames: usize) -> Result<(), PluginError> {
        if !sample_rate.is_finite() || sample_rate <= 0.0 || max_frames == 0 {
            return Err(PluginError::InvalidValue);
        }
        if max_frames > i32::MAX as usize {
            return Err(PluginError::InvalidValue);
        }
        if self.active {
            self.processor.set_processing(false)?;
            self.component.set_active(false)?;
            self.active = false;
        }
        self.processor.setup(sample_rate, max_frames)?;
        self.component.set_active(true)?;
        self.processor.set_processing(true)?;
        self.active = true;
        self.sample_rate = sample_rate;
        self.max_frames = max_frames;
        self.latency = self.processor.latency();
        self.tail = self.processor.tail();
        Ok(())
    }

    /// Run one planar f32 block through the plugin.
    ///
    /// The input and output blocks must have the plugin channel count and the
    /// same frame count. The plugin may read the input pointers only during
    /// the call, as the VST3 ABI requires.
    pub fn process_block(
        &mut self,
        context: &ProcessContext,
        input: &rustdaw_engine::AudioBlock,
        output: &mut rustdaw_engine::AudioBlock,
    ) -> Result<(), PluginError> {
        self.process_with_events(context, input, output, None)
    }

    /// Run one block and pass MIDI note events to the processor.
    pub fn process_block_with_midi(
        &mut self,
        context: &ProcessContext,
        input: &rustdaw_engine::AudioBlock,
        output: &mut rustdaw_engine::AudioBlock,
        notes: &[Vst3MidiNote],
    ) -> Result<(), PluginError> {
        let mut events = EventList::new();
        for note in notes {
            events.push(*note);
        }
        events.sort();
        self.process_with_events(context, input, output, Some(&mut events))
    }

    fn process_with_events(
        &mut self,
        context: &ProcessContext,
        input: &rustdaw_engine::AudioBlock,
        output: &mut rustdaw_engine::AudioBlock,
        events: Option<&mut EventList>,
    ) -> Result<(), PluginError> {
        if !self.active {
            return Err(PluginError::NotActive);
        }
        if input.channels() != self.channels {
            return Err(PluginError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: input.frames(),
                actual_channels: input.channels(),
                actual_frames: input.frames(),
            });
        }
        if output.channels() != self.channels {
            return Err(PluginError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: output.frames(),
                actual_channels: output.channels(),
                actual_frames: output.frames(),
            });
        }
        if input.frames() != output.frames() {
            return Err(PluginError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: input.frames(),
                actual_channels: output.channels(),
                actual_frames: output.frames(),
            });
        }
        let frames = input.frames();
        if frames > self.max_frames {
            return Err(PluginError::Ffi(format!(
                "block of {frames} frames is larger than {}",
                self.max_frames
            )));
        }
        if f64::from(context.sample_rate) != self.sample_rate {
            return Err(PluginError::Ffi(format!(
                "plugin is set up for {} Hz, not {} Hz",
                self.sample_rate, context.sample_rate
            )));
        }

        // Fill the pre-sized pointer lists in place; no allocation here.
        for channel in 0..self.channels {
            self.input_ptrs[channel] = input.channel(channel).as_ptr().cast_mut();
            self.output_ptrs[channel] = output.channel_mut(channel).as_mut_ptr();
        }
        if let Some(main) = self.input_buses.first_mut() {
            *main = AudioBusBuffers {
                num_channels: self.channels as i32,
                silence_flags: 0,
                channel_buffers32: self.input_ptrs.as_mut_ptr(),
            };
        }
        self.output_buses[0] = AudioBusBuffers {
            num_channels: self.channels as i32,
            silence_flags: 0,
            channel_buffers32: self.output_ptrs.as_mut_ptr(),
        };
        let input_buses = self.input_buses.len();
        let output_buses = self.output_buses.len();
        let inputs = self.input_buses.as_mut_ptr();
        let outputs = self.output_buses.as_mut_ptr();
        let mut data = ProcessData::new(inputs, outputs, input_buses, output_buses, frames);
        data.input_events = events.map_or(std::ptr::null_mut(), |list| {
            (list as *mut EventList).cast::<c_void>()
        });
        self.processor.process(&mut data)
    }
}

const STATE_MAGIC: &[u8; 8] = b"RDAW3ST1";
const STATE_VERSION: u32 = 1;
const STATE_LIMIT: usize = 16 * 1024 * 1024;

fn collect_parameters(controller: &Controller) -> Vec<Vst3ParamInfo> {
    let count = controller.parameter_count();
    if !(0..=100_000).contains(&count) {
        return Vec::new();
    }
    let mut params = Vec::with_capacity(count as usize);
    for index in 0..count {
        let Ok(info) = controller.parameter_info(index) else {
            continue;
        };
        if info.id == 0 && info.title[0] == 0 {
            continue;
        }
        params.push(Vst3ParamInfo {
            id: info.id,
            name: fixed_utf16(&info.title),
            units: fixed_utf16(&info.units),
            default: info.default_normalized,
            value: controller.parameter(info.id),
            steps: info.step_count,
            flags: info.flags,
        });
    }
    params
}

fn fixed_utf16(text: &[u16]) -> String {
    let end = text
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

// SAFETY: a `Vst3Instance` owns its component, processor and module. Moving it
// to another thread transfers the only handle; the type is not `Sync`, so no
// two threads can call it at the same time. A plugin that must run on a
// specific thread is still the caller's responsibility.
unsafe impl Send for Vst3Instance {}

impl Drop for Vst3Instance {
    fn drop(&mut self) {
        self.connection.take();
        if self.active {
            let _ = self.processor.set_processing(false);
            let _ = self.component.set_active(false);
        }
        // Fields drop next: processor, component (which terminates), factory,
        // library.
    }
}

fn audio_class(factory: &Factory) -> Result<ClassInfo, PluginError> {
    let count = factory.count_classes();
    if !(0..=MAX_CLASSES).contains(&count) {
        return Err(PluginError::Ffi(format!("factory reports {count} classes")));
    }
    for index in 0..count {
        let info = factory.class_info(index)?;
        if is_audio_class(&info.category) {
            let info2 = factory.class_info2(index);
            let is_instrument = info2.is_some_and(|class| {
                is_instrument_category(&fixed_str(&class.category))
                    || is_instrument_category(&fixed_str(&class.sub_categories))
            }) || is_instrument_category(&fixed_str(&info.category));
            return Ok(ClassInfo {
                cid: info.cid,
                name: fixed_str(&info.name),
                is_instrument,
            });
        }
    }
    Err(PluginError::Ffi("module has no Audio Module Class".into()))
}

fn is_audio_class(category: &[u8; 32]) -> bool {
    fixed_str(category).split('|').next().map(str::trim) == Some("Audio Module Class")
}

/// A VST3 instrument class carries `Instrument` in its category string.
fn is_instrument_category(category: &str) -> bool {
    category
        .split('|')
        .any(|part| part.trim().eq_ignore_ascii_case("Instrument"))
}

fn fixed_str(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|&byte| byte == 0)
        .unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

/// The one host application object shared by every instance. A plugin may
/// keep the pointer after `initialize`, so the object is leaked for the
/// process lifetime.
fn host_application() -> *mut c_void {
    let address = *HOST.get_or_init(|| {
        let host = HostApplication { vtbl: &HOST_VTBL };
        Box::into_raw(Box::new(host)) as usize
    });
    address as *mut c_void
}

#[cfg(test)]
mod tests {
    use super::is_instrument_category;

    #[test]
    fn instrument_categories_are_detected_by_component_category() {
        assert!(is_instrument_category(
            "Audio Module Class|Instrument|Synth"
        ));
        assert!(is_instrument_category("Instrument"));
        assert!(!is_instrument_category("Audio Module Class|Fx|Reverb"));
        assert!(!is_instrument_category("Audio Module Class"));
    }
}
