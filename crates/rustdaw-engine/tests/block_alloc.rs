//! Measure allocations on the prepared engine block path.
//!
//! `Engine::new` prepares the lane pool, so a steady block must not allocate.
//! A counting global allocator adds every allocation, on the caller thread and
//! on the lane workers. This test binary holds one test, so no other test
//! thread adds to the count.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use rustdaw_engine::graph::{BlockContext, Constant, Gain};
use rustdaw_engine::{
    AudioBlock, DeviceConfig, Engine, EngineError, Inputs, Lane, LaneSet, NoteEvent, NoteEventKind,
    Processor,
};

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

/// A pass-through that sleeps on its first block.
///
/// A receive that has to wait adds one entry to a channel waiter list, and the
/// list allocates when it first grows. The warm-up makes that happen before
/// the measured span, so the span only measures the steady-state path.
struct SlowOnce {
    delay: Duration,
    done: bool,
}

impl SlowOnce {
    fn new(delay: Duration) -> Self {
        Self { delay, done: false }
    }
}

impl Processor for SlowOnce {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        if !self.done {
            self.done = true;
            std::thread::sleep(self.delay);
        }
        output.copy_from(&inputs[0])
    }
}

/// A pass-through with a processing delay, so the PDC has work to do.
struct Delayed;

impl Processor for Delayed {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        output.copy_from(&inputs[0])
    }

    fn latency(&self) -> u32 {
        2
    }
}

#[test]
fn prepared_block_path_does_not_allocate_in_steady_state() {
    const FRAMES: usize = 64;
    const BLOCKS: usize = 16;
    const WORKERS: usize = 2;
    // One waiter list per channel: one command and one reply per worker.
    const CHANNELS: usize = WORKERS * 2;
    const TRIES: usize = 6;

    // The probe proves that the counter sees an allocation. Without it a
    // broken counter would make the measured count pass for the wrong reason.
    let probe = allocated(|| {
        let block = vec![0.0f32; FRAMES];
        std::hint::black_box(&block);
    });
    assert!(probe > 0, "the allocation counter saw no probe");

    // Four lanes on two workers: worker 0 owns lanes 0 and 1, worker 1 owns
    // lanes 2 and 3. The two slow lanes finish in that order, so the caller
    // waits on both reply channels once. Lane 3 reports latency 2, so the PDC
    // delays three lanes and runs its delay write loop.
    let mut lanes = LaneSet::new(2, FRAMES).unwrap();
    let mut first = Lane::new("first", 2, FRAMES).unwrap();
    first.add(Constant::new(1.0)).unwrap();
    first.add(SlowOnce::new(Duration::from_millis(10))).unwrap();
    lanes.add(first).unwrap();
    let mut middle = Lane::new("middle", 2, FRAMES).unwrap();
    middle.add(Constant::new(0.5)).unwrap();
    middle.add(Gain::new(1.0)).unwrap();
    lanes.add(middle).unwrap();
    let mut late = Lane::new("late", 2, FRAMES).unwrap();
    late.add(Constant::new(0.25)).unwrap();
    late.add(SlowOnce::new(Duration::from_millis(40))).unwrap();
    lanes.add(late).unwrap();
    let mut latency = Lane::new("latency", 2, FRAMES).unwrap();
    latency.add(Constant::new(0.0)).unwrap();
    latency.add(Delayed).unwrap();
    lanes.add(latency).unwrap();

    let config = DeviceConfig::new(48_000, 2, FRAMES).unwrap();
    let mut engine = Engine::new(config, lanes, WORKERS).unwrap();
    engine.set_sine_instrument(0.0);
    let mut output = AudioBlock::new(2, FRAMES).unwrap();

    // Warm-up: one slow block, one normal block, then let the workers park.
    engine.render_next(&mut output).unwrap();
    engine.render_next(&mut output).unwrap();
    std::thread::sleep(Duration::from_millis(5));

    // The gain lands on the third measured block. It drives the event queue
    // and the per-worker gain scratch, the parts that could allocate.
    engine
        .schedule_gain(engine.clock().position() + FRAMES as u64 * 2, 0, 0.25)
        .unwrap();

    // A note on and off inside the measured span exercises the instrument
    // dispatch and fixed-capacity voice storage. Gain zero keeps the lane
    // assertion below unchanged.
    let note = |kind, note_id| NoteEvent {
        kind,
        tick: 0,
        track: 0,
        pattern: 1,
        key: 60,
        velocity: 100,
        pan: 0,
        pitch: 0.0,
        slide: false,
        porta: false,
        note_id,
    };
    let now = engine.clock().position();
    engine
        .schedule_note(now, note(NoteEventKind::On, 1))
        .unwrap();
    engine
        .schedule_note(now + FRAMES as u64 * 2, note(NoteEventKind::Off, 1))
        .unwrap();

    // A waiter list grows once, on the first blocking receive. That is startup
    // work for the pool, not block work. Measure spans until one is clean. A
    // per-block allocation never gives a clean span.
    let mut setup = 0usize;
    let mut proved = false;
    for _ in 0..TRIES {
        let allocations = allocated(|| {
            for _ in 0..BLOCKS {
                engine.render_next(&mut output).unwrap();
            }
        });
        if allocations == 0 {
            proved = true;
            break;
        }
        setup += allocations;
    }

    // Lane 0 takes 0.25 after the event, so the last block is 0.25+0.5+0.25.
    assert_eq!(output.channel(0), &[1.0; FRAMES]);
    assert!(
        proved,
        "no clean span in {TRIES} tries: {setup} allocations"
    );
    assert!(setup <= CHANNELS, "setup used {setup} allocations");
}
