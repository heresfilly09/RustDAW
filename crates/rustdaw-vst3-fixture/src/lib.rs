//! A minimal real VST3 module.
//!
//! The library exports `GetPluginFactory` and implements the factory,
//! `IComponent` and `IAudioProcessor` vtables that `Vst3Instance` calls. It
//! reports one stereo "RustDAW Test Gain" audio class and multiplies every
//! sample by 0.5. The host integration test loads this `.dll` through the same
//! `libloading` path as a vendor plugin.
//!
//! This is test support, not a production plugin: `release` keeps the objects
//! alive for the process lifetime and the module has no editor, parameters or
//! state.

#![allow(
    non_snake_case,
    clippy::missing_safety_doc,
    clippy::redundant_field_names
)]

use std::ffi::c_void;

const OK: i32 = 0;
const FALSE: i32 = 1;
const INVALID_ARGUMENT: i32 = 2;
const NOT_IMPLEMENTED: i32 = -1;

// A real Windows VST3 wants COM GUID order; Linux and macOS use the
// big-endian TUID order.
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
const IID_FUNKNOWN: [u8; 16] = [
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x46,
];
const CLASS_ID: [u8; 16] = [
    0x52, 0x55, 0x53, 0x54, 0x44, 0x41, 0x57, 0x54, 0x45, 0x53, 0x54, 0x47, 0x41, 0x49, 0x4E, 0x01,
];

#[repr(C)]
#[derive(Clone, Copy)]
struct PClassInfo {
    cid: [u8; 16],
    cardinality: i32,
    category: [u8; 32],
    name: [u8; 64],
}

#[repr(C)]
struct ProcessSetup {
    process_mode: i32,
    symbolic_sample_size: i32,
    max_samples_per_block: i32,
    sample_rate: f64,
}

#[repr(C)]
struct AudioBusBuffers {
    num_channels: i32,
    silence_flags: u64,
    channel_buffers32: *mut *mut f32,
}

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

type QueryInterface = unsafe extern "system" fn(*mut c_void, *const u8, *mut *mut c_void) -> i32;
type AddRef = unsafe extern "system" fn(*mut c_void) -> u32;
type Release = unsafe extern "system" fn(*mut c_void) -> u32;

#[repr(C)]
struct FactoryVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    get_factory_info: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
    count_classes: unsafe extern "system" fn(*mut c_void) -> i32,
    get_class_info: unsafe extern "system" fn(*mut c_void, i32, *mut PClassInfo) -> i32,
    create_instance:
        unsafe extern "system" fn(*mut c_void, *const u8, *const u8, *mut *mut c_void) -> i32,
}

#[repr(C)]
struct ComponentVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    initialize: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
    terminate: unsafe extern "system" fn(*mut c_void) -> i32,
    get_controller_class_id: unsafe extern "system" fn(*mut c_void, *mut PClassInfo) -> i32,
    set_io_mode: unsafe extern "system" fn(*mut c_void, i32) -> i32,
    get_bus_count: unsafe extern "system" fn(*mut c_void, i32, i32) -> i32,
    get_bus_info: unsafe extern "system" fn(*mut c_void, i32, i32, i32, *mut c_void) -> i32,
    get_routing_info: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) -> i32,
    activate_bus: unsafe extern "system" fn(*mut c_void, i32, i32, i32, u8) -> i32,
    set_active: unsafe extern "system" fn(*mut c_void, u8) -> i32,
    set_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
    get_state: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
}

#[repr(C)]
struct ProcessorVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    set_bus_arrangements:
        unsafe extern "system" fn(*mut c_void, *const u64, i32, *const u64, i32) -> i32,
    get_bus_arrangement: unsafe extern "system" fn(*mut c_void, i32, i32, *mut u64) -> i32,
    can_process_sample_size: unsafe extern "system" fn(*mut c_void, i32) -> i32,
    get_latency_samples: unsafe extern "system" fn(*mut c_void) -> u32,
    setup_processing: unsafe extern "system" fn(*mut c_void, *const ProcessSetup) -> i32,
    set_processing: unsafe extern "system" fn(*mut c_void, u8) -> i32,
    process: unsafe extern "system" fn(*mut c_void, *mut ProcessData) -> i32,
    get_tail_samples: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct FactoryObject {
    vtbl: *const FactoryVtbl,
}

#[repr(C)]
struct ComponentObject {
    vtbl: *const ComponentVtbl,
    processor: *mut ProcessorObject,
}

#[repr(C)]
struct ProcessorObject {
    vtbl: *const ProcessorVtbl,
    gain: f32,
    sample_rate: f64,
    max_frames: i32,
    processing: bool,
}

static FACTORY_VTBL: FactoryVtbl = FactoryVtbl {
    query_interface: factory_query,
    add_ref: add_ref,
    release: release,
    get_factory_info: get_factory_info,
    count_classes: count_classes,
    get_class_info: get_class_info,
    create_instance: create_instance,
};

static COMPONENT_VTBL: ComponentVtbl = ComponentVtbl {
    query_interface: component_query,
    add_ref: add_ref,
    release: release,
    initialize: initialize,
    terminate: terminate,
    get_controller_class_id: get_controller_class_id,
    set_io_mode: set_io_mode,
    get_bus_count: get_bus_count,
    get_bus_info: get_bus_info,
    get_routing_info: get_routing_info,
    activate_bus: activate_bus,
    set_active: set_active,
    set_state: set_state,
    get_state: get_state,
};

static PROCESSOR_VTBL: ProcessorVtbl = ProcessorVtbl {
    query_interface: processor_query,
    add_ref: add_ref,
    release: release,
    set_bus_arrangements: set_bus_arrangements,
    get_bus_arrangement: get_bus_arrangement,
    can_process_sample_size: can_process_sample_size,
    get_latency_samples: get_latency_samples,
    setup_processing: setup_processing,
    set_processing: set_processing,
    process: process,
    get_tail_samples: get_tail_samples,
};

/// The VST3 module entry point.
#[no_mangle]
pub extern "system" fn GetPluginFactory() -> *mut c_void {
    let factory = Box::new(FactoryObject {
        vtbl: &FACTORY_VTBL,
    });
    Box::into_raw(factory).cast()
}

unsafe fn same_iid(iid: *const u8, expected: &[u8; 16]) -> bool {
    if iid.is_null() {
        return false;
    }
    unsafe { std::slice::from_raw_parts(iid, 16) == expected }
}

unsafe fn write_iid(out: *mut *mut c_void, object: *mut c_void) {
    if !out.is_null() {
        unsafe { *out = object };
    }
}

unsafe extern "system" fn factory_query(
    object: *mut c_void,
    iid: *const u8,
    out: *mut *mut c_void,
) -> i32 {
    if object.is_null() || out.is_null() {
        return INVALID_ARGUMENT;
    }
    if unsafe { same_iid(iid, &IID_FUNKNOWN) } {
        unsafe { write_iid(out, object) };
        OK
    } else {
        unsafe { write_iid(out, std::ptr::null_mut()) };
        NOT_IMPLEMENTED
    }
}

unsafe extern "system" fn add_ref(_object: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn release(_object: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn get_factory_info(_object: *mut c_void, _info: *mut c_void) -> i32 {
    OK
}

unsafe extern "system" fn count_classes(_object: *mut c_void) -> i32 {
    1
}

unsafe extern "system" fn get_class_info(
    _object: *mut c_void,
    index: i32,
    info: *mut PClassInfo,
) -> i32 {
    if index != 0 || info.is_null() {
        return INVALID_ARGUMENT;
    }
    let mut value = PClassInfo {
        cid: CLASS_ID,
        cardinality: 1,
        category: [0; 32],
        name: [0; 64],
    };
    let category = b"Audio Module Class";
    value.category[..category.len()].copy_from_slice(category);
    let name = b"RustDAW Test Gain";
    value.name[..name.len()].copy_from_slice(name);
    unsafe { *info = value };
    OK
}

unsafe extern "system" fn create_instance(
    _object: *mut c_void,
    cid: *const u8,
    iid: *const u8,
    out: *mut *mut c_void,
) -> i32 {
    if cid.is_null() || out.is_null() || !unsafe { same_iid(iid, &IID_COMPONENT) } {
        unsafe { write_iid(out, std::ptr::null_mut()) };
        return FALSE;
    }
    let component = Box::new(ComponentObject {
        vtbl: &COMPONENT_VTBL,
        processor: std::ptr::null_mut(),
    });
    unsafe { write_iid(out, Box::into_raw(component).cast()) };
    OK
}

unsafe extern "system" fn component_query(
    object: *mut c_void,
    iid: *const u8,
    out: *mut *mut c_void,
) -> i32 {
    if object.is_null() || out.is_null() {
        return INVALID_ARGUMENT;
    }
    if unsafe { same_iid(iid, &IID_FUNKNOWN) } || unsafe { same_iid(iid, &IID_COMPONENT) } {
        unsafe { write_iid(out, object) };
        return OK;
    }
    if unsafe { same_iid(iid, &IID_AUDIO_PROCESSOR) } {
        let component = unsafe { &mut *object.cast::<ComponentObject>() };
        if component.processor.is_null() {
            let processor = Box::new(ProcessorObject {
                vtbl: &PROCESSOR_VTBL,
                gain: 0.5,
                sample_rate: 48_000.0,
                max_frames: 1_024,
                processing: false,
            });
            component.processor = Box::into_raw(processor);
        }
        unsafe { write_iid(out, component.processor.cast()) };
        return OK;
    }
    unsafe { write_iid(out, std::ptr::null_mut()) };
    NOT_IMPLEMENTED
}

unsafe extern "system" fn initialize(_object: *mut c_void, _host: *mut c_void) -> i32 {
    OK
}

unsafe extern "system" fn terminate(_object: *mut c_void) -> i32 {
    OK
}

unsafe extern "system" fn get_controller_class_id(
    _object: *mut c_void,
    info: *mut PClassInfo,
) -> i32 {
    if !info.is_null() {
        unsafe { *info = std::mem::zeroed() };
    }
    OK
}

unsafe extern "system" fn set_io_mode(_object: *mut c_void, _mode: i32) -> i32 {
    OK
}

unsafe extern "system" fn get_bus_count(_object: *mut c_void, media: i32, direction: i32) -> i32 {
    if media == 0 && (direction == 0 || direction == 1) {
        1
    } else {
        0
    }
}

unsafe extern "system" fn get_bus_info(
    _object: *mut c_void,
    _media: i32,
    _direction: i32,
    _index: i32,
    _info: *mut c_void,
) -> i32 {
    OK
}

unsafe extern "system" fn get_routing_info(
    _object: *mut c_void,
    _input: *mut c_void,
    _output: *mut c_void,
) -> i32 {
    OK
}

unsafe extern "system" fn activate_bus(
    _object: *mut c_void,
    _media: i32,
    _direction: i32,
    _index: i32,
    _state: u8,
) -> i32 {
    OK
}

unsafe extern "system" fn set_active(_object: *mut c_void, _active: u8) -> i32 {
    OK
}

unsafe extern "system" fn set_state(_object: *mut c_void, _stream: *mut c_void) -> i32 {
    OK
}

unsafe extern "system" fn get_state(_object: *mut c_void, _stream: *mut c_void) -> i32 {
    OK
}

unsafe extern "system" fn processor_query(
    object: *mut c_void,
    iid: *const u8,
    out: *mut *mut c_void,
) -> i32 {
    if object.is_null() || out.is_null() {
        return INVALID_ARGUMENT;
    }
    if unsafe { same_iid(iid, &IID_FUNKNOWN) } || unsafe { same_iid(iid, &IID_AUDIO_PROCESSOR) } {
        unsafe { write_iid(out, object) };
        OK
    } else {
        unsafe { write_iid(out, std::ptr::null_mut()) };
        NOT_IMPLEMENTED
    }
}

unsafe extern "system" fn set_bus_arrangements(
    _object: *mut c_void,
    inputs: *const u64,
    input_count: i32,
    outputs: *const u64,
    output_count: i32,
) -> i32 {
    if inputs.is_null() || outputs.is_null() || input_count != 1 || output_count != 1 {
        return INVALID_ARGUMENT;
    }
    if unsafe { *inputs } == 0 || unsafe { *outputs } == 0 {
        return FALSE;
    }
    OK
}

unsafe extern "system" fn get_bus_arrangement(
    _object: *mut c_void,
    direction: i32,
    index: i32,
    arrangement: *mut u64,
) -> i32 {
    if arrangement.is_null() || index != 0 || (direction != 0 && direction != 1) {
        return INVALID_ARGUMENT;
    }
    // SpeakerArr::kStereo, one left and one right channel.
    unsafe { *arrangement = 3 };
    OK
}

unsafe extern "system" fn can_process_sample_size(_object: *mut c_void, size: i32) -> i32 {
    if size == 0 {
        OK
    } else {
        FALSE
    }
}

unsafe extern "system" fn get_latency_samples(_object: *mut c_void) -> u32 {
    0
}

unsafe extern "system" fn get_tail_samples(_object: *mut c_void) -> u32 {
    0
}

unsafe extern "system" fn setup_processing(object: *mut c_void, setup: *const ProcessSetup) -> i32 {
    if object.is_null() || setup.is_null() {
        return INVALID_ARGUMENT;
    }
    let processor = unsafe { &mut *object.cast::<ProcessorObject>() };
    processor.sample_rate = unsafe { (*setup).sample_rate };
    processor.max_frames = unsafe { (*setup).max_samples_per_block };
    OK
}

unsafe extern "system" fn set_processing(object: *mut c_void, state: u8) -> i32 {
    if object.is_null() {
        return INVALID_ARGUMENT;
    }
    unsafe { (*object.cast::<ProcessorObject>()).processing = state != 0 };
    OK
}

unsafe extern "system" fn process(object: *mut c_void, data: *mut ProcessData) -> i32 {
    if object.is_null() || data.is_null() {
        return INVALID_ARGUMENT;
    }
    let processor = unsafe { &mut *object.cast::<ProcessorObject>() };
    if !processor.processing {
        return FALSE;
    }
    let data = unsafe { &*data };
    if data.num_samples <= 0 || data.num_inputs < 1 || data.num_outputs < 1 {
        return INVALID_ARGUMENT;
    }
    if data.inputs.is_null() || data.outputs.is_null() {
        return INVALID_ARGUMENT;
    }
    let input = unsafe { &*data.inputs };
    let output = unsafe { &mut *data.outputs };
    if input.channel_buffers32.is_null() || output.channel_buffers32.is_null() {
        return INVALID_ARGUMENT;
    }
    let channels = input.num_channels.min(output.num_channels).max(0) as usize;
    for channel in 0..channels {
        let source = unsafe { *input.channel_buffers32.add(channel) };
        let target = unsafe { *output.channel_buffers32.add(channel) };
        if source.is_null() || target.is_null() {
            return INVALID_ARGUMENT;
        }
        for frame in 0..data.num_samples as usize {
            unsafe {
                *target.add(frame) = *source.add(frame) * processor.gain;
            }
        }
    }
    OK
}
