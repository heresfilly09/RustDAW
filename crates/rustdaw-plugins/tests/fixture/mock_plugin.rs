//! Mock VST3 and CLAP module for the loader integration tests.
//!
//! The build script compiles this file into a `cdylib` next to the test
//! binary. It exports `GetPluginFactory`, `VSTPluginMain` and `clap_entry`,
//! and implements the smallest real VST3 factory, component and audio
//! processor. The processor doubles its input and reports 7 samples of
//! latency, so the test can see that audio crossed the boundary.
//!
//! The layouts mirror `vst3.rs`. Keep the two in step.

#![allow(non_snake_case)]

use std::ffi::c_void;
use std::ptr;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

// Windows uses COM GUID order for interface ids; the other platforms use the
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

/// "RustDAW" + "MockGain" + NUL.
const CLASS_ID: [u8; 16] = *b"RustDAWMockGain\0";

const STEREO: u64 = 0x3;
const GAIN: f32 = 2.0;
const LATENCY: u32 = 7;

#[repr(C)]
struct PClassInfo {
    cid: [u8; 16],
    cardinality: i32,
    category: [u8; 32],
    name: [u8; 64],
}

#[repr(C)]
struct PFactoryInfo {
    vendor: [u8; 64],
    url: [u8; 256],
    email: [u8; 128],
    flags: i32,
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

// Compile-time guards for the ABI layouts this mock implements.
const _: () = assert!(std::mem::size_of::<PClassInfo>() == 116);
const _: () = assert!(std::mem::size_of::<ProcessSetup>() == 24);
const _: () = assert!(std::mem::size_of::<AudioBusBuffers>() == 24);
const _: () = assert!(std::mem::size_of::<ProcessData>() == 80);

type QueryInterface = unsafe extern "system" fn(*mut c_void, *const u8, *mut *mut c_void) -> i32;
type AddRef = unsafe extern "system" fn(*mut c_void) -> u32;
type Release = unsafe extern "system" fn(*mut c_void) -> u32;

#[repr(C)]
struct FactoryVtbl {
    query_interface: QueryInterface,
    add_ref: AddRef,
    release: Release,
    get_factory_info: unsafe extern "system" fn(*mut c_void, *mut PFactoryInfo) -> i32,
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
    set_bus_arrangements: unsafe extern "system" fn(*mut c_void, *const u64, i32, *const u64, i32) -> i32,
    get_bus_arrangement: unsafe extern "system" fn(*mut c_void, i32, i32, *mut u64) -> i32,
    can_process_sample_size: unsafe extern "system" fn(*mut c_void, i32) -> i32,
    get_latency_samples: unsafe extern "system" fn(*mut c_void) -> u32,
    setup_processing: unsafe extern "system" fn(*mut c_void, *const ProcessSetup) -> i32,
    set_processing: unsafe extern "system" fn(*mut c_void, u8) -> i32,
    process: unsafe extern "system" fn(*mut c_void, *mut ProcessData) -> i32,
    get_tail_samples: unsafe extern "system" fn(*mut c_void) -> u32,
}

#[repr(C)]
struct Factory {
    vtbl: *const FactoryVtbl,
}

#[repr(C)]
struct Component {
    vtbl: *const ComponentVtbl,
    state: *const State,
}

#[repr(C)]
struct Processor {
    vtbl: *const ProcessorVtbl,
    state: *const State,
}

/// Per-instance state, so two loaded instances do not share flags.
struct State {
    active: AtomicBool,
    processing: AtomicBool,
}

impl State {
    fn new() -> Self {
        Self {
            active: AtomicBool::new(false),
            processing: AtomicBool::new(false),
        }
    }
}

static FACTORY_VTBL: FactoryVtbl = FactoryVtbl {
    query_interface: factory_query_interface,
    add_ref: factory_add_ref,
    release: factory_release,
    get_factory_info: factory_info,
    count_classes: factory_count_classes,
    get_class_info: factory_class_info,
    create_instance: factory_create_instance,
};

static COMPONENT_VTBL: ComponentVtbl = ComponentVtbl {
    query_interface: component_query_interface,
    add_ref: component_add_ref,
    release: component_release,
    initialize: component_initialize,
    terminate: component_terminate,
    get_controller_class_id: component_no_controller,
    set_io_mode: component_set_io_mode,
    get_bus_count: component_bus_count,
    get_bus_info: component_bus_info,
    get_routing_info: component_routing_info,
    activate_bus: component_activate_bus,
    set_active: component_set_active,
    set_state: component_state,
    get_state: component_state,
};

static PROCESSOR_VTBL: ProcessorVtbl = ProcessorVtbl {
    query_interface: processor_query_interface,
    add_ref: processor_add_ref,
    release: processor_release,
    set_bus_arrangements: processor_set_bus_arrangements,
    get_bus_arrangement: processor_get_bus_arrangement,
    can_process_sample_size: processor_can_process_sample_size,
    get_latency_samples: processor_latency,
    setup_processing: processor_setup,
    set_processing: processor_set_processing,
    process: processor_process,
    get_tail_samples: processor_tail,
};


fn object<T>(vtable: &'static T) -> *mut c_void {
    let boxed: Box<*const T> = Box::new(vtable as *const T);
    // The factory, component and processor are singletons for the module
    // lifetime, so the allocation is leaked on purpose.
    Box::into_raw(boxed).cast::<c_void>()
}

fn factory() -> *mut c_void {
    static PTR: OnceLock<usize> = OnceLock::new();
    *PTR.get_or_init(|| object(&FACTORY_VTBL) as usize) as *mut c_void
}

/// Build one component with fresh state. The objects live for the module
/// lifetime; the host never gets a second reference to the same instance.
fn new_component() -> *mut c_void {
    let state = Box::into_raw(Box::new(State::new()));
    let component = Box::new(Component {
        vtbl: &COMPONENT_VTBL,
        state,
    });
    Box::into_raw(component).cast::<c_void>()
}

unsafe fn state_of_component(this: *mut c_void) -> &'static State {
    unsafe { &*(*(this as *const Component)).state }
}

unsafe fn state_of_processor(this: *mut c_void) -> &'static State {
    unsafe { &*(*(this as *const Processor)).state }
}

unsafe extern "system" fn factory_query_interface(
    _this: *mut c_void,
    _iid: *const u8,
    out: *mut *mut c_void,
) -> i32 {
    if out.is_null() {
        return -1;
    }
    unsafe { *out = factory() };
    0
}

unsafe extern "system" fn factory_add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn factory_release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn factory_info(_this: *mut c_void, info: *mut PFactoryInfo) -> i32 {
    if info.is_null() {
        return -1;
    }
    unsafe {
        *info = PFactoryInfo {
            vendor: [0; 64],
            url: [0; 256],
            email: [0; 128],
            flags: 0,
        };
    }
    0
}

unsafe extern "system" fn factory_count_classes(_this: *mut c_void) -> i32 {
    1
}

unsafe extern "system" fn factory_class_info(
    _this: *mut c_void,
    index: i32,
    info: *mut PClassInfo,
) -> i32 {
    if index != 0 || info.is_null() {
        return -1;
    }
    let mut category = [0u8; 32];
    category[..18].copy_from_slice(b"Audio Module Class");
    let mut name = [0u8; 64];
    name[..9].copy_from_slice(b"Mock Gain");
    unsafe {
        *info = PClassInfo {
            cid: CLASS_ID,
            cardinality: 0x7FFF_FFFF,
            category,
            name,
        };
    }
    0
}

unsafe extern "system" fn factory_create_instance(
    _this: *mut c_void,
    _cid: *const u8,
    iid: *const u8,
    out: *mut *mut c_void,
) -> i32 {
    if out.is_null() || iid.is_null() {
        return -1;
    }
    let iid = unsafe { std::slice::from_raw_parts(iid, 16) };
    if iid != IID_COMPONENT {
        unsafe { *out = ptr::null_mut() };
        return -1;
    }
    unsafe { *out = new_component() };
    0
}

unsafe extern "system" fn component_query_interface(
    this: *mut c_void,
    iid: *const u8,
    out: *mut *mut c_void,
) -> i32 {
    if iid.is_null() || out.is_null() {
        return -1;
    }
    let iid = unsafe { std::slice::from_raw_parts(iid, 16) };
    if iid == IID_AUDIO_PROCESSOR {
        let state = unsafe { state_of_component(this) };
        let processor = Box::new(Processor {
            vtbl: &PROCESSOR_VTBL,
            state: state as *const State,
        });
        unsafe { *out = Box::into_raw(processor).cast::<c_void>() };
        0
    } else if iid == IID_COMPONENT {
        unsafe { *out = this };
        0
    } else {
        unsafe { *out = ptr::null_mut() };
        -1
    }
}

unsafe extern "system" fn component_add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn component_release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn component_initialize(_this: *mut c_void, _context: *mut c_void) -> i32 {
    0
}

unsafe extern "system" fn component_terminate(_this: *mut c_void) -> i32 {
    0
}

unsafe extern "system" fn component_no_controller(
    _this: *mut c_void,
    _info: *mut PClassInfo,
) -> i32 {
    -1
}

unsafe extern "system" fn component_set_io_mode(_this: *mut c_void, _mode: i32) -> i32 {
    0
}

unsafe extern "system" fn component_bus_count(
    _this: *mut c_void,
    media: i32,
    direction: i32,
) -> i32 {
    if media == 0 && (direction == 0 || direction == 1) {
        1
    } else {
        0
    }
}

unsafe extern "system" fn component_bus_info(
    _this: *mut c_void,
    _media: i32,
    _direction: i32,
    _index: i32,
    _info: *mut c_void,
) -> i32 {
    -1
}

unsafe extern "system" fn component_routing_info(
    _this: *mut c_void,
    _input: *mut c_void,
    _output: *mut c_void,
) -> i32 {
    -1
}

unsafe extern "system" fn component_state(_this: *mut c_void, _stream: *mut c_void) -> i32 {
    -1
}

unsafe extern "system" fn component_activate_bus(
    _this: *mut c_void,
    _media: i32,
    _direction: i32,
    _index: i32,
    _state: u8,
) -> i32 {
    0
}

unsafe extern "system" fn component_set_active(this: *mut c_void, state: u8) -> i32 {
    let instance = unsafe { state_of_component(this) };
    instance.active.store(state != 0, Ordering::SeqCst);
    0
}

unsafe extern "system" fn processor_query_interface(
    this: *mut c_void,
    iid: *const u8,
    out: *mut *mut c_void,
) -> i32 {
    if iid.is_null() || out.is_null() {
        return -1;
    }
    let iid = unsafe { std::slice::from_raw_parts(iid, 16) };
    if iid == IID_AUDIO_PROCESSOR {
        unsafe { *out = this };
        0
    } else {
        unsafe { *out = ptr::null_mut() };
        -1
    }
}

unsafe extern "system" fn processor_add_ref(_this: *mut c_void) -> u32 {
    2
}

unsafe extern "system" fn processor_release(_this: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn processor_set_bus_arrangements(
    _this: *mut c_void,
    inputs: *const u64,
    num_inputs: i32,
    outputs: *const u64,
    num_outputs: i32,
) -> i32 {
    if inputs.is_null() || outputs.is_null() || num_inputs != 1 || num_outputs != 1 {
        return 1;
    }
    if unsafe { *inputs } != STEREO || unsafe { *outputs } != STEREO {
        return 1;
    }
    0
}

unsafe extern "system" fn processor_get_bus_arrangement(
    _this: *mut c_void,
    _direction: i32,
    index: i32,
    arrangement: *mut u64,
) -> i32 {
    if arrangement.is_null() || index != 0 {
        return -1;
    }
    unsafe { *arrangement = STEREO };
    0
}

unsafe extern "system" fn processor_can_process_sample_size(
    _this: *mut c_void,
    size: i32,
) -> i32 {
    if size == 0 { 0 } else { 1 }
}

unsafe extern "system" fn processor_latency(_this: *mut c_void) -> u32 {
    LATENCY
}

unsafe extern "system" fn processor_setup(
    _this: *mut c_void,
    setup: *const ProcessSetup,
) -> i32 {
    if setup.is_null() {
        return -1;
    }
    let setup = unsafe { &*setup };
    if setup.symbolic_sample_size != 0 || setup.max_samples_per_block <= 0 {
        return -1;
    }
    0
}

unsafe extern "system" fn processor_set_processing(_this: *mut c_void, state: u8) -> i32 {
    let instance = unsafe { state_of_processor(_this) };
    instance.processing.store(state != 0, Ordering::SeqCst);
    0
}

unsafe extern "system" fn processor_process(this: *mut c_void, data: *mut ProcessData) -> i32 {
    if data.is_null() {
        return -1;
    }
    let instance = unsafe { state_of_processor(this) };
    if !instance.active.load(Ordering::SeqCst) || !instance.processing.load(Ordering::SeqCst) {
        return 5;
    }
    let data = unsafe { &mut *data };
    if data.symbolic_sample_size != 0
        || data.num_samples <= 0
        || data.num_inputs != 1
        || data.num_outputs != 1
    {
        return -1;
    }
    if data.inputs.is_null() || data.outputs.is_null() {
        return -1;
    }
    let input = unsafe { &*data.inputs };
    let output = unsafe { &*data.outputs };
    if input.num_channels <= 0
        || output.num_channels != input.num_channels
        || input.channel_buffers32.is_null()
        || output.channel_buffers32.is_null()
    {
        return -1;
    }
    for channel in 0..input.num_channels as usize {
        let source = unsafe { *input.channel_buffers32.add(channel) };
        let target = unsafe { *output.channel_buffers32.add(channel) };
        if source.is_null() || target.is_null() {
            return -1;
        }
        for frame in 0..data.num_samples as usize {
            unsafe {
                *target.add(frame) = *source.add(frame) * GAIN;
            }
        }
    }
    0
}

unsafe extern "system" fn processor_tail(_this: *mut c_void) -> u32 {
    0
}

#[no_mangle]
pub extern "system" fn GetPluginFactory() -> *mut c_void {
    factory()
}

#[no_mangle]
pub extern "system" fn VSTPluginMain(_host: *mut c_void) -> *mut c_void {
    ptr::null_mut()
}

/// CLAP entry structure. The probe only checks that the symbol exists.
#[no_mangle]
#[used]
pub static clap_entry: [u8; 32] = [0; 32];
