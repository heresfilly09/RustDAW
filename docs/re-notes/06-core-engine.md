# Core Engine — device, graph, scheduling, threads, buffers, latency

Scope: the six Core Engine components in the RustDAW plan. The evidence is
from `reference-engine.dll` (MD5 `60a4e5191250b2f4dbaf33c1bc11ca7b`, preferred
base 0x400000). RVAs below are evidence labels. The Rust crate is
`crates/rustdaw-engine`.

| Layer | Reference evidence | Rust module | Confidence |
|-------|--------------------|-------------|------------|
| Audio device (CPAL) | `TMixerThread` 96 B, `TMixerThread_ASIO` / `_DS`, `TOpenASIO` 24 B, dsound/winmm imports, buffer-length strings | `device.rs` | class and boundary confirmed; exact init path candidate |
| Real-time audio graph | `Mixer.Voices` 17-slot table, `TAddRenderedChannelData` 56 B, `TAudioRenderer` 80 B | `graph.rs` | voice topology confirmed in 05; generic DAG is the Rust shape |
| Sample-accurate scheduling | `TAudioRenderer` timing fields `+0x18..+0x3C`, 32-bit sample counter in `TMixerThread_DS`, `TTempoMap` 104 B | `schedule.rs` | sample constants confirmed; PPQ path open |
| Multi-threaded rendering | `TMixerThread` / `_ASIO` / `_DS` / `TDWPRenderThread` overrides, `TThread` 80 B, `TWorkerThread` 128 B | `render.rs` | thread classes confirmed; body roles candidate |
| Buffer management | `TAudioBuffer` 88 B (7 slots), `TLFSharedRingBuffer` 112 B, mixer buffer geometry `+0x108`/`+0x110`/`+0x140` | `buffer.rs` | class sizes/slots confirmed; ring methods open |
| Latency compensation | `Mixer.PDC`, latency strings, `TBaseDelayLine` 56 B, `TBasicDelay_32FS` 88 B | `latency.rs` | names and delay classes confirmed; PDC algorithm candidate |

`engine.rs` joins the six layers. `Engine` owns a `LaneSet`, a control
`EventQueue`, a note `EventQueue`, `BufferPool`, `SampleClock` and the PDC. It
dispatches scheduled notes to its `NoteSink` at the block offset, applies
scheduled lane gains at the block start, renders each channel instrument into
its own block, then aligns the lanes and the instrument blocks through one PDC
and returns one block. `Engine::open_device` puts the same path behind the CPAL
callback. The input list and the PDC are fixed by `start_routing` on the first
render, or before the device opens; a channel instrument installed later
returns `LatencyLocked`.

## 1. Audio device (CPAL)

The reference has one mixer-thread base and three subclasses in two output units:

| Class | Class ref | Size | Parent | Unit | Virtual override |
|-------|-----------|------|--------|------|------------------|
| `TMixerThread` | 0xEACFB8 | 96 | `TThread` | `Output_DirectSound` | 0xEAE530 |
| `TMixerThread_DS` | 0xEAD100 | 96 | `TMixerThread` | `Output_DirectSound` | 0xEAD330 |
| `TMixerThread_ASIO` | 0x8565D8 | 96 | `TMixerThread` | `Output_Asio` | 0x856FD0 |
| `TDWPRenderThread` | 0x84E290 | 96 | `TMixerThread` | `RenderDWP` | 0x84E8F0 |
| `TOpenASIO` | 0x854BC0 | 24 | `TObject` | `Asio` | none |

The import table has `dsound.dll!DirectSoundEnumerateA`,
`DirectSoundCreate`, `winmm.dll!timeBeginPeriod`, `timeEndPeriod`, and
`msacm32.dll`. The data strings include `Buffer length`,
`Buffer length %dsmp (%dms)`, `Buffer length (DS)`, `sample rate` and
`AsioCLSID`. These are the device-name, buffer-length and sample-rate layer.

`TMixerThread` slot 0xEAE530 does the common thread setup: it calls two gates
(0x23A590 and 0x23A600), copies a global byte to `+0x50`, calls 0x1259E0, then
calls a global function pointer with 2. The DS override calls this
base and jumps to the DirectSound loop at 0xEAD6D2. The ASIO override calls the
base and enters the loop at 0x856FE6. The DWP override calls the base and
0x84E340, then sets a global mode byte.

The Rust boundary is one CPAL output stream. `DeviceConfig` holds sample rate,
channels and callback frames. `CpalDevice::open_default` selects an F32 output
range, builds a fixed-size callback, fills one planar `AudioBlock`, and writes
it interleaved to CPAL. The reference uses a native device API; CPAL is the
Rust implementation choice, not a claim that the reference uses CPAL.

The exact DS/ASIO open calls are open. The class hierarchy, buffer-size strings
and thread entry points are confirmed.

## 2. Real-time audio graph

The reference graph is the mixer voice table, not a separate graph class. The
five voice classes and the 17-slot table are in `05-mixer-voices.md`. The
Hybrid slot 0 copies five send-envelope records, sets the selected entry and
configures the resampler. The AudioClip slot 13 passes the `+0x2E8` buffer to
0x27EB90, which dispatches to the sample-copy body.

Two helper classes complete the graph edge:

- `TAddRenderedChannelData` (class ref 0x84C2E8, 56 B, unit `Mixer.Rendering`,
  slot 0x84C4C0). It reads an action record at `+0x08`, a source at `+0x0C`,
  two string/object fields at `+0x14` and `+0x1C`, then calls 0x293550.
- `TAudioRenderer` (class ref 0x29FDA8, 80 B, unit `SoundProcs`, slot 0x2A3750).
  It turns a sample rate into the timing constants in section 3.

The Rust graph is a block DAG. `GraphBuilder::add` accepts only earlier node
indices, so a cycle cannot form and the insertion order is a topological order.
Each node writes one planar block; `AudioGraph::process` passes an `Inputs`
view over the earlier output blocks, calls the processor and passes the last
node to the output. The view reads the blocks by index, so no input `Vec` is
built on the block path. `Gain`, `Sum` and `Constant` are the built-in nodes.
`AudioGraph::latency` returns the longest path.

`Engine` is the end-to-end path: it applies queued lane gains at the block
start, renders the lane set, applies PDC and returns one block. `Graph` remains
the single-chain builder; `LaneSet` is the parallel form.

The reference has no recovered generic graph-node class. The Rust DAG is the
clean shape for the documented voice topology.

## 3. Sample-accurate scheduling

`TAudioRenderer` slot 0x2A3750 writes these fields from `edx = sample rate`:

| Field | Formula | Meaning |
|-------|---------|---------|
| `+0x08` | rate | sample rate |
| `+0x18` | 1.0 / rate | seconds per sample |
| `+0x20` | 44100.0 / rate | 44.1 kHz ratio |
| `+0x28` | 2*pi / rate | radians per sample |
| `+0x30` | 0.4999 * rate | near-Nyquist frequency |
| `+0x34` | 0.001 * 44100 / rate | milliseconds per sample |
| `+0x38` | 10 * `+0x34` | 10 ms scale |
| `+0x3C` | 32768 * `+0x34` | 16-bit scale |

The constants are at 0x2A3810 (1.0), 0x2A3818 (44100.0), 0x2A3820 (2*pi),
0x2A3828 (0.4999), 0x2A3830 (0.001), 0x2A3838 (10.0) and 0x2A383C (32768.0).
The field map is static-confirmed.

`TMixerThread_DS` keeps a 32-bit position counter. At 0xEAD479 it compares the
counter with 0x7FA81BFF and subtracts that constant from several counters when
the value is not lower. This is a wrap guard for a long-running sample clock.
The exact PPQ/tempo path is not read; `TTempoMap` (class ref 0xEC5F88, 104 B,
unit `LiveRecDefines`, 15 slots) is the named tempo-map class.

The Rust `EventQueue` orders events by absolute sample and insertion sequence.
`drain_block(start, frames)` returns a borrowed slice of events in the block
and advances a read index; it does not split or allocate. Consumed events are
compacted by a later `push`, outside the block path. An event on the block
boundary waits for the next block. `SampleClock` advances by frames and keeps a
64-bit position. The reference wraps at 32 bits; the Rust clock does not wrap,
which is a deliberate safety choice.

`Engine` uses one queue for control events (lane gains) and a second queue for
`NoteEvent`. `render_block_into` drains the note queue first and calls the
`NoteSink` and the optional `Instrument` with the frame offset before it
renders the lanes. It renders the instrument after the lanes and mixes the
result into the block. `schedule_note` rejects an event in the past, and both
callbacks run on the render thread, so they must not allocate or lock. The sink
is a placeholder for the instrument host, not a reference-behaviour claim.

`SineInstrument` is the model instrument. On note-on it adds a voice with a
phase step from the MIDI key (`440 * 2^((key - 69) / 12)`), and on note-off it
removes the voice at that block offset. The voice has a straight gate, no
envelope, and a mono signal goes to every channel. Engine rate ownership stays
with `Engine::set_sine_instrument`, which builds the instrument from the
device rate. Voice and pending-event storage is fixed, so the note and render
calls do not allocate. The mix is clamped to `-1.0..=1.0`. `MAX_VOICES` is 32
and `MAX_PENDING` is 128; extra events are dropped. The rendered clip tests
compare one-note and overlapping-note samples against the expected sines. The
straight gate can click; it is a model limit, not a reference claim.

## 4. Multi-threaded rendering

The reference uses a `TThread` subclass per output backend. `TThread` is 80 B
and has four virtual slots. `TMixerThread` adds 16 bytes and keeps the same
four slots. The ASIO, DirectSound and DWP subclasses override one slot each.
`TWorkerThread` (128 B, unit `il.WaveformCacheProcessor`) and
`TWAVStreamingThread` (136 B, unit `WAV_Streaming`) are separate worker classes.
The string/class data also names `TMonitor.TSpinLock` and `TWaitingThread`.

The DS loop and the ASIO loop both run after the common `TMixerThread` setup.
The DWP override sets a global byte at `+0x9A9` and clears a global qword after
0x84E340. The loop bodies touch global buffers and counters; their exact role is
still candidate.

The Rust `LaneSet` is the parallel unit. Each `Lane` is an independent
processor chain. `Engine::new` starts one persistent worker per lane chunk
before the device callback. Every block sends the output blocks and any lane
gain changes to the same threads over bounded channels and waits for them; no
thread starts on the block path. Each lane writes its own output block, and the
main thread sums the lane blocks in lane order. The sum order is fixed, so one,
two or four workers produce the same samples. A direct `LaneSet::render` starts
the pool if the caller did not call `prepare`; `Engine::open_device` uses the
prepared path.

This is a safe model of the reference split. It does not claim that the
reference uses Rust threads or the same lane count. The pool starts
`min(workers, lanes)` threads and fixes that count; a later render that asks for
fewer threads returns `WorkerCountChanged`.

## 5. Buffer management

| Class | Class ref | Size | Unit | Shape |
|-------|-----------|------|------|-------|
| `TAudioBuffer` | 0x1561E0 | 88 | `AudioComponents` | 7 virtual slots |
| `TLFSharedRingBuffer` | 0x8852C8 | 112 | `IPC` | no virtual slots |
| `TAudioFileRenderer` | 0x84C458 | 80 | `Mixer.Rendering` | no virtual slots |

`TAudioBuffer` slots start at 0x158B00, 0x4C5F50, 0x1589D0, 0x4C5F80, 0x4C6580,
0x4C6690 and 0x4C6820. Slot 0x158B00 sets up fields and a short string; the
helper object returned by 0x4C7460 gets byte `+0x88 = 8`, but that field is not
proven to be on `TAudioBuffer` itself. Slot 0x4C6820 walks a container (`+0x14`
count) and dispatches on a byte at `+0x3C` with values 8 and 11. Slot 0x4C5F50
is a bare `ret`. The exact buffer methods are not named.

The mixer buffer geometry is already confirmed in `05-mixer-voices.md` 4.10:
`+0x108` is the allocation pointer, `+0x110` the write ceiling, `+0x118` the
allocated byte count, and `+0x140`/`+0x148` the per-frame fraction and pointer
tables. The allocation is `count4 * 0x50` bytes.

The Rust buffer layer keeps channel planes in `AudioBlock`. `BufferPool` reuses
blocks of one shape and clears them on acquire/release. `RingBuffer` is a
planar frame ring with a fixed capacity; it returns `BufferFull` or
`BufferEmpty` instead of overwriting. These are safe containers, not the
reference memory image.

The `TAudioBuffer` method names and the shared-ring producer/consumer contract
remain open.

## 6. Latency compensation

The reference names the feature in four places:

- `Mixer.PDC` appears as a string literal and a field name, including
  `MixerImplementation Mixer.PDC`. It is not a recovered class or unit.
- `Latency compensation`, `Bypass track latency compensation`,
  `Reset manual latency on all tracks` and `AutoPDCMenu`.
- `dwprenderform.qualitybox.dimpdcdelaybox` is a render-form control.
- `TBaseDelayLine` (56 B, unit `DSP_Delay`, one slot 0x527DD0) and
  `TBasicDelay_32FS` (88 B, same slot) are the delay-line classes.
- `TAutomationDelay` (80 B) is a separate automation delay, not PDC.

No class named `TPDC*` was found. The PDC algorithm is therefore candidate. The
delay-line classes and the UI/unit names are confirmed.

The Rust model aligns parallel lanes and channel instruments to the longest
input latency: `plan_latency` computes `max_latency - input_latency` for every
lane and registered input, and `LatencyCompensator` owns one `DelayLine` per
entry. `DelayLine` is a planar ring with a fixed integer delay. A zero delay is
a bypass. `LaneSet::latency` returns the longest chain, which is the value to
feed to the plan.

`LaneSet::enable_latency_compensation` builds the plan from the lane latencies
plus the inputs added by `LaneSet::add_input`. `LaneSet::render_mixed` runs the
lanes on the workers, delays the lane blocks and the pre-rendered input blocks,
then sums them. `Engine` registers one input per installed channel instrument
and one zero-latency input for the default instrument. So a limiter of 96
samples on channel 0 delays channel 1 and the default instrument by 96 samples
too, and all three stay aligned.

The input count and the plan are fixed when `Engine::start_routing` runs. The
first `render_block_into` call starts routing, and `open_device` starts it
before the stream opens. An instrument installed after that point returns
`LatencyLocked`.

The reference may compensate at a different point (track, mixer strip or
render graph). The Rust point is the lane and channel input mix, because that
is the layer the engine controls.

## 7. Rust tests

`cargo test -p rustdaw-engine` covers:

- block shape, plane copy, add/scale and interleaved frame access;
- pool reuse and clearing;
- ring order across wrap and full/empty errors;
- device config validation, ms-to-frames and default block size;
- graph order, unknown input, shape rejection and latency;
- event ordering, block boundaries, past-event rejection, clock and queue capacity;
- graph input views, graph order, unknown input and shape rejection;
- lane chains, serial/parallel equality, worker reuse, prepared startup, worker-count clamp, gain after start, worker-error recovery, PDC after start and lane latency;
- PDC plan, delay-line block boundary and compensator construction;
- engine block path: scheduled gain, clock, pooled block, PDC lock, aligned output and channel instrument alignment;
- channel instrument latency against a lane and the default instrument, plus the late-install refusal;
- limiter insert latency against a bare channel (`rustdaw-mixer/tests/insert_alignment.rs`);
- sine instrument: block offsets, phase continuity, note-off gate, channel mix, clipping, bad gain and fixed voice capacity;
- playback clip render: one note and three overlapping notes match the expected sine samples;
- allocation count over sixteen prepared engine blocks, with a scheduled gain, a sine note on/off and a PDC delay lane, on four lanes and two workers (`tests/block_alloc.rs`).

`block_alloc.rs` installs a counting global allocator. The test first proves
that the counter sees an allocation, then measures spans of sixteen blocks of
64 frames on four lanes and two workers. A gain event, a sine note on/off and a
lane latency of two samples sit inside the span, so it covers the event queue,
the note dispatch, the fixed instrument storage, the gain scratch and the PDC
delay write loop. The counter adds every thread, so a lane worker allocation
also fails the test.

A channel waiter list grows once, on the first blocking receive. A prepared
pool pays that at startup. The test makes it happen before the span with lanes
that finish at different times, and repeats the span when the first one is not
clean. It passes only on a clean span and allows at most one setup allocation
per channel, so a per-block allocation cannot pass.

The span covers the device callback path (`render_next`). `Engine::render_block`
draws from the block pool and allocates when the free list is empty, so it is
not on that path.

The device stream itself is not opened in tests. It needs a real output device;
the build check and the config tests cover the safe part.

## 8. Open questions

1. The exact DS/ASIO device-open order and the `TMixerThread` `+0x50` field.
2. The `TAddRenderedChannelData` action fields and its target queue.
3. The PPQ/tempo path and whether the 32-bit counter wraps at 0x7FA81BFF by
   design or by a signed comparison.
4. The `TAudioBuffer` slot names and the `TLFSharedRingBuffer` contract.
5. The PDC insertion point and the manual-latency field.
6. The worker count and work split used by the reference mixer threads.
7. The fixed CPAL block size: a size mismatch currently returns silence. The
   device callback has not been run against hardware.
8. `RingBuffer` is tested but is not on the device or lane path yet.

## 9. Verification

```bash
ENGINE='C:/Users/user/RustDAW/reference/reference-engine.dll'
py -3 tools/rtti_map.py "$ENGINE" --class TMixerThread
py -3 tools/rtti_map.py "$ENGINE" --class TMixerThread_ASIO
py -3 tools/rtti_map.py "$ENGINE" --class TMixerThread_DS
py -3 tools/rtti_map.py "$ENGINE" --class TDWPRenderThread
py -3 tools/rtti_map.py "$ENGINE" --class TAudioRenderer
py -3 tools/rtti_map.py "$ENGINE" --class TAddRenderedChannelData
py -3 tools/rtti_map.py "$ENGINE" --class TAudioBuffer
py -3 tools/rtti_map.py "$ENGINE" --class TLFSharedRingBuffer
py -3 tools/disasm_at.py "$ENGINE" --rva 0x2A3750 --count 80
py -3 tools/disasm_at.py "$ENGINE" --rva 0xEAE530 --count 40
py -3 tools/disasm_at.py "$ENGINE" --rva 0xEAD330 --count 120
py -3 tools/disasm_at.py "$ENGINE" --rva 0x856FD0 --count 60
py -3 tools/disasm_at.py "$ENGINE" --rva 0x84E8F0 --count 40
py -3 tools/disasm_at.py "$ENGINE" --rva 0x84C4C0 --count 80
```

The sample-rate constants are at 0x2A3810-0x2A383C. The class records are in
`dumps/rtti-classes.txt`.
