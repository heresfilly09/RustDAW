//! Measure allocations on a loaded VST3 block path.
//!
//! `Vst3Instance` sizes its channel pointer lists at load and fills them in
//! place, so a steady block must not allocate. This test binary holds one
//! test, so no other test thread adds to the count.

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rustdaw_engine::AudioBlock;
use rustdaw_plugins::process::{PluginProcessor, ProcessContext};
use rustdaw_plugins::vst3::Vst3Instance;

struct CountingAllocator;

static COUNTING: AtomicBool = AtomicBool::new(false);
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

fn count() {
    if COUNTING.load(Ordering::Relaxed) {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
    }
}

unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count();
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        count();
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

/// Run `body` with the counter on and return the allocations it saw.
fn allocated(body: impl FnOnce()) -> usize {
    ALLOCATIONS.store(0, Ordering::SeqCst);
    COUNTING.store(true, Ordering::SeqCst);
    body();
    COUNTING.store(false, Ordering::SeqCst);
    ALLOCATIONS.load(Ordering::SeqCst)
}

#[test]
fn loaded_module_block_does_not_allocate() {
    // The probe proves the counter sees an allocation.
    let probe = allocated(|| {
        let block = vec![0.0f32; 64];
        std::hint::black_box(&block);
    });
    assert!(probe > 0, "the allocation counter saw no probe");

    let mut instance = Vst3Instance::load(Path::new(env!("MOCK_PLUGIN_DLL"))).unwrap();
    let input = AudioBlock::filled(2, 64, 0.5).unwrap();
    let mut output = AudioBlock::new(2, 64).unwrap();
    let context = ProcessContext::new(48_000, 64, 0);

    // The first call may lazily initialize inside the plugin. Measure only
    // the steady-state call.
    instance.process(&context, &input, &mut output).unwrap();
    let allocations = allocated(|| {
        instance.process(&context, &input, &mut output).unwrap();
    });
    assert_eq!(
        allocations, 0,
        "the block path allocated {allocations} times"
    );
    assert_eq!(output.channel(0), &[1.0; 64]);
}
