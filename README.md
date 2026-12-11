# RustDAW

A digital audio workstation built from scratch in Rust — real-time audio engine, plugin hosting, sequencing, mixing, and arrangement.

> **Status:** Phase 1 — RE triage and first Rust translation. The reference is analysed: **the reference DAW** engine (the original vendor, x64 Delphi) and its **reference-host.exe** host shell. Subsystem map and Delphi class model are mapped (3,504 classes, 529 units); the exact `CreateEngineInstance` contract and the returned `TFruityInstanceA`/20-slot interface are read. `rustdaw-mixer` has the six `Mixer.Voices` class records, the full 102-entry slot map, voice state, the `TChanWAVSample` class and its five send-level envelopes, send and route records, buffer allocation geometry, the format-shift copy selection, the insert effect chain, channel strips, send/return buses, the routing matrix, the master bus and the meters, with 116 tests. `rustdaw-engine` adds the six Core Engine layers (CPAL device, block graph, sample scheduling, parallel lanes, planar buffers and latency compensation) with 49 tests, including channel insert alignment through the lane PDC and one that counts allocations across prepared render blocks with a sine note event. `rustdaw-sequencer` adds the Sequencer & Piano Roll layers — MIDI events, the note model, piano-roll editing, velocity/CC lanes, quantization, patterns and steps, and MIDI recording — with 88 tests at 96 PPQ. `rustdaw-playlist` adds Playlist / Arrangement — track lanes, pattern and audio clips, clip edits, automation clips, markers and regions, Song/Pattern modes, time-signature changes and clip property playback — with 36 tests. `rustdaw-record` adds Audio Recording — input monitoring with four modes, gain, stereo separation, metering and monitor latency compensation, plus multi-track takes with the `0x40000` take buffer, track level/mute and four sample depths, sample-accurate punch in/out, and loop passes with take comping — with 31 tests. `rustdaw-instruments` adds Built-in Instruments: the `TS404` subtractive voice with two oscillators, FM/RM, sync, a state-variable filter, one ADSR and one LFO; a layered sampler with key and velocity zones, round-robin, loops, interpolation and declick; a 16-pad drum machine with note mapping, tune, decay and choke groups; and a six-operator FM synth with eight algorithms — with 36 tests. A playback layer turns pattern clips and the tempo map into sample-accurate note events, hands them to `Engine::schedule_note`, and the engine dispatches them to a note sink and a sine instrument per block. `rustdaw-effects` adds Built-in Effects: a three-band parametric strip EQ, a soft-knee compressor, an algorithmic reverb, a tempo-synced stereo delay, a lookahead brickwall limiter, chorus/flanger/phaser, distortion/saturation and a partitioned FFT convolution reverb, all behind the engine `Processor` boundary, with 51 tests and a lane-chain integration test. `rustdaw-project` adds Transport & Project: play/stop/record, tempo and time signatures, metronome, loop points, versioned JSON project files, offline WAV/FLAC/MP3 export and MIDI import/export, with 54 tests. See [docs/re-notes/00-triage.md](docs/re-notes/00-triage.md), [docs/re-notes/02-rtti-vmt.md](docs/re-notes/02-rtti-vmt.md), [docs/re-notes/03-host-shell.md](docs/re-notes/03-host-shell.md), [docs/re-notes/04-engine-instance.md](docs/re-notes/04-engine-instance.md), [docs/re-notes/05-mixer-voices.md](docs/re-notes/05-mixer-voices.md), [docs/re-notes/06-core-engine.md](docs/re-notes/06-core-engine.md), [docs/re-notes/07-plugin-host.md](docs/re-notes/07-plugin-host.md), [docs/re-notes/08-sequencer.md](docs/re-notes/08-sequencer.md), [docs/re-notes/09-playlist.md](docs/re-notes/09-playlist.md), [docs/re-notes/10-audio-recording.md](docs/re-notes/10-audio-recording.md), [docs/re-notes/11-instruments.md](docs/re-notes/11-instruments.md), [docs/re-notes/09-built-in-effects.md](docs/re-notes/09-built-in-effects.md), [docs/re-notes/11-transport-project.md](docs/re-notes/11-transport-project.md) and [docs/re-notes/code-review-graph.md](docs/re-notes/code-review-graph.md).

---

## Architecture Overview

| Subsystem | Description |
|-----------|-------------|
| **Audio Engine** | Real-time audio graph, sample-accurate processing, multi-threaded rendering |
| **Mixer** | Channel strips, inserts/sends, signal routing matrix, master bus |
| **Plugin Host** | VST3/CLAP plugin scanning, loading, parameter automation, sandboxed processing |
| **Piano Roll** | MIDI note editor, velocity/CC lanes, quantization, scale highlighting |
| **Pattern Sequencer** | Pattern-based composition, per-pattern instrument assignment, swing/groove |
| **Playlist / Arrangement** | Linear timeline, audio + pattern clips, automation lanes, markers |
| **Audio Recording** | Multi-track recording, punch in/out, loop recording, comping |
| **Sample Browser** | File browser, preview, drag-and-drop, tagging, favorites |
| **Built-in Instruments** | Subtractive synth, sampler, drum machine, FM synth |
| **Built-in Effects** | EQ, compressor, reverb, delay, limiter, chorus, distortion, convolution reverb |
| **Transport** | Play/stop/record, tempo/time-sig, metronome, loop points |
| **Project I/O** | Save/load project state, audio export (WAV/FLAC/MP3), MIDI import/export |
| **UI Framework** | GPU-accelerated custom UI, resizable, theming, keyboard shortcuts |

---

## Progress

### Reverse Engineering

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Subsystem map | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 20/20 | Every subsystem has an evidence status, not a guess |
| PE triage tool | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `tools/pe_triage.py`: headers, identity, version resource, imports, exports, function table, Delphi strings, unit/class map, forms, keyword evidence |
| Disassembly tool | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `tools/disasm_at.py`: RVA-based, resolves intra-image gates, labels import gates, attributes string references |
| Triage of the reference module | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Layers 1–5 done on the reference DAW: 24 DLLs, 740 imports, 3 exports, 58,455 functions |
| Cross-reference index | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `tools/xref.py`: 58,455 functions, 234,786 call edges, 47,197 refs into `.data`, cached |
| Call-resolution probe | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `tools/probe_calls.py`: 4,503 direct calls in 1,500 functions — 88% one gate, 10% two, 1.5% direct |
| Delphi class map | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 3,504 | `tools/rtti_map.py`: Win64 VMT + `TTypeInfo`; name, size, parent, unit, 51,931 virtual slots, 529 units |
| Code attribution | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `tools/attribute.py` maps 51,931 VMT slot pointers to 9,981 distinct targets, all exact function starts; 2,757 are inherited and shared. Names the owner class, slot and unit; also corrected the engine classes to `TFruityInstanceA`/`W` |
| Per-subsystem RE notes | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 20/20 | All 20 subsystems have a note. New: `12-audio-device.md`, `13-graph-routing.md`, `14-buffer-pool.md`, `15-transport-clock.md`, `16-pattern-sequencer-data.md`, `17-gain-pdc-metering.md`, `18-project-render.md`, `19-editor-ui-shortcuts.md`, `20-midi-io.md`. Each records the class sizes, slots, strings and the evidence boundary; `00-triage.md` section 6.1 is the index |
| Code review graph | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `code-review-graph.md`: current host, engine, voice, mixer and Rust map; 20/20 subsystem notes; attribution report; status ledger and a five-item open queue |
| Host shell (`reference-host.exe`) | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `03-host-shell.md`: startup, Media Foundation gate, 0x38-byte descriptor, `ShowEngineChoice`, signature verification, exact `CreateEngineInstance(0xC0, 0xEDE95A, host, &instance)` call, `instance->vtable[0]()` and the three host thunks decoded |
| Engine instance interface | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `04-engine-instance.md`: `TFruityInstanceA`/`W`, 32 bytes, 20 slots; A forwards slots 1-15 and 18-19 to W; slot 0 is teardown via finalizer 0xDC2790; all 20 W entries mapped to inputs and behaviour; five API names stay unprovable; host lifetime verified by Frida |
| Data structures (Phase 1) | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `data-structures.md`: byte-level catalog of the ABI, 0x38 host descriptor, VMT header, `TTypeInfo`, 20-slot engine instance, voice/channel/pool classes and the `Buffer` prefix; 13 structures in `00-triage.md` §10 |
| Decompiler | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Borer 0.2.12 plus `tools/pseudo.py`, a bounded control-flow sketch that uses the exception table when Borer misses a start (`0x928810`, 501 bytes). Labels blocks, resolves gates and calls; no Ghidra or IDA |

### Core Engine

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Audio device abstraction (CPAL) | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TMixerThread` 96 B, DS/ASIO/DWP subclasses, dsound/winmm imports and buffer-length strings. `CpalDevice` selects an F32 range and fills one fixed planar block; config and block tests |
| Real-time audio graph | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Backward-only block DAG; `GraphBuilder` rejects unknown inputs, `AudioGraph` runs topological order and reports longest-path latency; `Constant`, `Gain`, `Sum` |
| Sample-accurate scheduling | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TAudioRenderer` timing constants at `+0x18..+0x3C`; 32-bit counter wrap in `TMixerThread_DS`; absolute-sample queue and block-boundary drain |
| Multi-threaded rendering | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TMixerThread`/`_ASIO`/`_DS`/`TDWPRenderThread`; `LaneSet` starts a persistent worker per lane chunk, sends blocks over bounded channels and sums in lane order |
| Buffer management | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TAudioBuffer` 88 B, `TLFSharedRingBuffer` 112 B, mixer `+0x108`/`+0x110`/`+0x140` geometry; planar `AudioBlock`, pool reserve and ring capacity |
| Latency compensation | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `Mixer.PDC` and latency strings; `TBaseDelayLine` 56 B / `TBasicDelay_32FS` 88 B; `LatencyCompensator` delays every lane and channel instrument input to the longest latency; `Engine` starts routing on the first render |

### Mixer

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Voice class inventory | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 6/6 | `rustdaw-mixer`: six `Mixer.Voices` classes, exact Delphi sizes 688/760/688/960/920/688 bytes, RTTI class refs, type-info refs and parents; `TMixVoice404` is RE evidence, not a Rust variant |
| Channel sample object | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 1/1 | `TChanWAVSample` at voice `+0x0C`: class ref `0x5CE550`, 1176 bytes, unit `Instruments`, parent `TWAVSample`; five 0xA0-byte send-level envelopes at `+0x170`, ending 8 bytes before the instance end; Hybrid copies them with `0x5CE230`. Live class ref and record 1 state are proven; the five bus targets are open |
| Voice layout and slot map | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 102/102 slots | Every slot address for all six classes; bounds-checked `Slot`, base lookup, override test and safe raw-layout access. Rust models the five original variants |
| Voice state | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 13 fields | `MixVoice`: 13-field slot-8 reset, GenPlug/Hybrid/AudioClip/AutomationClip initializers, slot 10 mode and a typed `VoiceState` view for owner, handles, mode, table bytes, five sends and route |
| Voice records | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 6/6 | Five 0x24-byte send-envelope states with the exact `0x5CE230` branch logic, copied from `TChanWAVSample +0x170 + i*0xA0`, and the 0x30-byte route record from `0x5774F0`; byte-exact round-trip tests |
| Buffer geometry | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `Buffer` prefix of the `TResampler` at `+0x2E8` (class ref `0x278980`, 352 bytes, unit `DSP_Resample`): frame shift, range, loop window, `2 * mode << shift` allocation rounded to 32 bytes, backward ceiling, cached range and a resolved `BufferGeometry` view |
| Copy callback selection | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 3/3 buckets | `+0xF0` from `0x27D360`: mode < 3 / == 3 / > 3 picks bucket 1/2/3, allocation mode capped at 0x200, index `bucket*4 + channels*2 + plane` (channels 1 or 2) into the shared table at `0xFE6F08` (second base `0xFE6F68`); all 24 slots check out as function starts |
| Bucket-3 table contract | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 8/8 slots | All eight bucket-3 callbacks read `[+0x140]` and `[+0x148]` once and pair frame `k` from index 0: stride-8 fraction for pass 1, stride-8 source pointer for pass 2 (one `f32` per frame per channel: 4 bytes mono, 8 bytes stereo); `+0x150` is `count4*0x40` scratch. `callback_tables` holds `table_layout`, `CallbackTables`, `BUCKET3_CALLBACKS`; the two load-time helpers are `dsp_ippv2_x64.dll` exports `ippsSin_64f_A50` (`+0x1056310`) and `ippsThreshold_LT_64f_I` (`+0xC22A10`), proven by a command-line render trace |
| Copy selection | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 3/3 bodies | `+0x48` 1/2/other selects the word/dword/qword body at `0x27DFE0`/`0x27E1F0`/`0x27E3F0`, with first read, first write and silence write RVAs. A command-line render of a 2-channel format-1 AudioClip source read `+0x48 = 3` and ran `0x27E3F0` |
| Sample copy primitive | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Per-frame word, dword and qword body: backwards pass from `+0x110`, forwards pass from `+0x110 + 1`, range clamp to the first or last valid frame, zero pad only outside the range, loop wrap and the `2*mode` staging fill; tests include interleaved stereo pairs |
| Channel strip (gain, pan, mute, solo) | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TChannel` 1944 B / 54 slots, unit `Channels`; `ChannelStrip` runs the insert chain then balance pan, fader and mute/solo gating, with checked ranges and lane tests |
| Insert effect slots | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 8 effects | `rustdaw-mixer::inserts`: per-channel `InsertChain` of the eight built-in effects behind `Processor`, bypass per slot, enabled-slot latency; `InsertedInstrument` routes a channel from note to inserts to output; one clip renders through an EQ and limiter chain |
| Send/return routing | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Five send slots match the five `TChanWAVSample` envelope records; `SendBank` routes pre- or post-fader to `AuxBus` returns with gain and mute, with tests for both taps and the five-send limit |
| Signal routing matrix | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `RoutingMatrix` holds explicit input-to-output connections with signed gain, sums many sources into one output and checks ports, gain, port count and shape before changing an output |
| Master bus + limiter | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `MasterBus` sums every input, applies output gain and wraps the `DSP_Lookahead` limiter from `rustdaw-effects`; tests cover summing, the ceiling, bypass, latency and shape checks |
| Metering (peak, RMS, LUFS) | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `Meter` reports per-channel peak, RMS and peak hold plus approximate ITU-R BS.1770 K-weighted integrated LUFS on fixed four-channel arrays; no gating, no allocations |

### Plugin Host

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| VST3 plugin scanning | ![Done](https://img.shields.io/badge/-Done-brightgreen) | recursive + cached | `scan.rs`: walks the VST3 folder, resolves bundle inner modules, probes `GetPluginFactory`, `VSTPluginMain` and `clap_entry` in a worker process, and caches each result by file size and modification time; a scan of `C:\Program Files\Common Files\VST3` finds Surge XT, and the second scan is all cache hits |
| VST3 audio processing | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live insert | `process.rs`: `PluginProcessor` and engine `Processor` for `Vst3Instance`, planar f32 blocks via `libloading` FFI; mixer `InsertEffect::external` hosts it in a channel insert |
| VST3 instrument hosting | ![Done](https://img.shields.io/badge/-Done-brightgreen) | MIDI events | `Vst3Instrument` implements the engine `Instrument` trait and passes note events through a host `IEventList`; Surge XT plays from loopMIDI without its editor, and live MIDI reaches the CPAL callback at peak 0.2125 |
| CLAP plugin support | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `clap.rs`: probes `clap_entry`, `PluginInfo` carries result |
| Plugin parameter automation | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 14 real params | `Vst3Instance` creates the `IEditController`, connects it to the component through `IConnectionPoint`, and enumerates Surge XT's 14 effect parameters; `set_parameter` changes a normalized value. `param.rs` still models the process-data queue |
| Plugin state save/restore | ![Done](https://img.shields.io/badge/-Done-brightgreen) | real VST3 state | `Vst3Instance::save_plugin_state` calls `IComponent::getState` and `IEditController::getState` through a host `IBStream`, writes a versioned blob, and restores both. A Surge XT parameter changed from 0.5 to 0.75 survived a bincode project save/load and restored at 0.75 |
| Plugin sandboxing | ![Done](https://img.shields.io/badge/-Done-brightgreen) | child-process blocks | `sandbox.rs`: `SandboxedVst3` loads and runs a real VST3 in `rustdaw-plugin-worker` over a planar block pipe; Surge XT Effects returned peak 0.3249 through the child, and a corrupt `.vst3` failed only the worker. The round trip is synchronous, so the callback waits for the child |
| Plugin GUI hosting | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `gui.rs`: plugin editor window embedding model |

### Sequencer & Piano Roll

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| MIDI event handling | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TMidiEvent` 40 B / 2 slots; `MidiEncoder`/`MidiDecoder` with running status, SysEx, clock and song position; 96 PPQ tempo map |
| MIDI note storage model | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `Note` 128 keys, `NoteSet` sorted by start/key, `max_end` from the `0xC5C980` scan; note start at record `+0`, length at `+8`, stride at channel `+0x10` |
| Piano roll rendering | ![Done](https://img.shields.io/badge/-Done-brightgreen) | view model | `TEventEditForm` 3680 B, `TEventPanel_PR` 1672 B / 74 slots; `PianoRollView` maps 128 keys, ticks and note rectangles — no window yet |
| Note editing (draw, select, move, resize) | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TPRBaseToolForm` and 14 tool forms; `NoteEditor` add, delete, move, resize, duplicate, select, transpose and quantize |
| Velocity / CC lanes | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `ControllerLane` step points and `VelocityLane` snapshot; MIDI controller range checks |
| Quantization | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TPRQuantizeForm` 2224 B / 115 slots; grid, strength, start/end/duration scopes and groove template |
| Pattern system | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TPLArrangement` 138400 B; patterns with lowest free id, clips with offset/trim, overlap refusal and note resolution |
| Step sequencer | ![Done](https://img.shields.io/badge/-Done-brightgreen) | grid model | `TSSGrid` 8992 B / 59 slots, `TStepSeqForm` 2704 B; 16-step default, loop, shuffle and burn-to-pattern — no window yet |
| MIDI recording | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live take | `TMidiRecorder` 176 B, `TMidiLoopRecorder` 120 B; note pairing, takes, loop wrap, quantize on stop, blend/replace commit. `PlaybackSession` also captures live note-on/off, velocity, channel, control changes and pitch bend in `LiveMidiTake` |
| Playback scheduler | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `PlaybackScheduler` maps ticks through `TempoMap` to samples; `schedule_into` feeds `Engine::schedule_note`; engine sink test renders one clip in 47 blocks |
| Sine instrument | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `SineInstrument` starts a sine voice on note-on and gates it on note-off; fixed voice storage, clipped output; one-note and overlapping-note clip samples match the expected sines |
| Instrument channel routing | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 4 instruments | `Engine::set_channel_instrument` gives one instrument per channel, keyed by `NoteEvent.track`, with the default instrument as fallback; one pattern clip renders through the synth, sampler, drum machine and FM synth; `cargo run -p rustdaw-app -- --instrument drums` plays the demo |

### Playlist / Arrangement

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Timeline with tracks | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TPLArrangement` 138400 B / 0 slots; `TPLTrackInfo` 276 B, live cache 8 B, track array; `rustdaw-playlist` track lanes, free ids, remove/reorder and mute/solo tests |
| Pattern clip placement | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TPLClipPropForm` 2400 B / 115 slots; start, length, offset and pattern source; trim, move, split, duplicate, merge and fade tests |
| Audio clip placement | ![Done](https://img.shields.io/badge/-Done-brightgreen) | WAV/FLAC/MP3 playback | `AudioClip` decodes WAV, FLAC and MP3, resamples to the device rate and mixes timeline clips at their playlist tick; the session test compares the output buffer with the source, and a live CPAL test reaches the device at peak 0.5 |
| Automation clips / lanes | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TPLMEnvEditor` 240 B; 24-byte automation point; add/delete/move/tension/curve commands; envelope keeps 2 points, LFO keeps 1; value lookup and target link tests |
| Clip operations (split, merge, slip) | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `PlaylistClip` move, trim, slip, split, duplicate, merge and fades; overlap refusal and offset tests |
| Markers / regions | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TUndoEvent_PLMarker` 48 B / 3; add-marker count + spacing form; sorted markers, regions, next/previous jump and marker↔region conversion |
| Song mode / pattern mode | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `PlayMode` Pattern/Song switch; Pattern mode tiles on signature bar lines, Song mode reads pattern clips on audible tracks with a mapped pattern length and applies clip gain, pan, pitch, reverse, stretch and fades |
| Time signature changes | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `add time signature change` / `edit time signature change`; `TPRTimeSigForm` 2000 B / 110 with numerator and denominator selects; sorted change map, `bar_beat` and `bar_tick` tests |

### Audio Recording

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Input monitoring | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TWAVMonitor` 112 B / 0 slots; four external-input monitor modes, input gain and stereo separation, metering when off, direct monitoring and latency compensation; `monitor.rs` |
| Multi-track recording | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TAudioRecorder` 248 B / 4 slots, `TAudioRecorderTake` 200 B; take buffer `+0x40`, capacity `0x40000` and `+0x50` write position; take name `%s (Take %d)`, track level/mute, stereo planes and 16/24/32-bit/float depths; WAV writer writes takes through `hound`; `recorder.rs` |
| Punch in/out | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `PunchIn` / `PunchOut` / `Punches` marker commands, `EEMarkerPunchRecMenu`, `Background punches`; half-open sample range opens and closes takes inside a block; `punch.rs` |
| Loop recording + comping | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TMidiLoopRecorder` 120 B, `TUndoEvent_AudioRecBatch` 40 B / 3; `Loop record`, `Group loop recorded takes`, `Ignore silent takes`; one take pass per repeat, comp segments choose takes from the stack; `looprec.rs` |

### Built-in Instruments

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Subtractive synthesizer | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TTS404` 256 B / 0 slots, `TMixVoice404` 688 B / 17; two oscillators with FM/RM and sync, state-variable filter, ADSR, LFO; `synth.rs` |
| Sampler | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TWAVSample` 376 B / 3, `TChanWAVSample` 1176 B / 3; key and velocity zones, round-robin groups, loop points, linear interpolation and declick fades; `sampler.rs` |
| Drum machine | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TStepSeqForm` 2704 B / 129, `TSSGrid` 8992 B / 59; 16 pads on notes 36..51, per-pad gain, pan, tune, decay and choke group; `drums.rs`; insert FX open |
| FM synthesizer | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `OP 1`..`OP 6`, `OPERATOR [1..6]`, `MOD MATRIX`; six sine operators, eight routing algorithms, per-operator ratio, level, detune, feedback and ADSR; `fm.rs`; exact matrix open |

### Built-in Effects

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Parametric EQ | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 3 bands | `FXSettings` strip controls `MixEQLevel/Freq/BW{1,2,3}`; three RBJ peaking bands with frequency, gain and bandwidth; `eq.rs` |
| Compressor | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `DSP_Lookahead` `TPeakLookahead` 88 B / 4 slots with block peak hold; soft-knee gain computer, attack/release, makeup and lookahead; `compressor.rs` |
| Reverb (algorithmic) | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `DSP_Reverb` `TDelayLine` 40 B and `TFilterLine` 48 B; four damped combs and two allpasses per channel, predelay, width and mix; `reverb.rs` |
| Delay | ![Done](https://img.shields.io/badge/-Done-brightgreen) | tempo sync | `DSP_Delay` `TBaseDelayLine` 56 B / 1 slot; `DelayTimeWheel`, `DelayFeedWheel`, `PingPongDelayBox`; fractional line, damping, ping-pong and note divisions; `delay.rs` |
| Limiter | ![Done](https://img.shields.io/badge/-Done-brightgreen) | brickwall | `TPeakLookahead` and `0.2 dB limiter safety`; lookahead brickwall with ceiling clamp, release and reported latency; `limiter.rs` |
| Chorus / Flanger / Phaser | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 3 effects | `Chorus speed/depth/delay/feedback/blur/color` and `Phaser Freq/Mix/width`; stereo chorus, flanger and 2-12 stage phaser; `modulation.rs` |
| Distortion / Saturation | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 4 curves | `DISTORTION`, `FEEDBACK DISTORTION`, `Saturation curve` and mode A/B; soft, hard, fold and tube curves with drive, tone, feedback and mix; `distortion.rs` |
| Convolution reverb | ![Done](https://img.shields.io/badge/-Done-brightgreen) | IR loader | `DSP_FFT` `TFFT` 64 B / 1 slot and `TFFTBankFFT` 96 B; uniform partitioned FFT convolution, mono or stereo IR, predelay and mix; `convolution.rs` |

### Transport & Project

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Play / Stop / Record | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live session | `rustdaw-project::transport` clock plus `PlaybackSession`: stopped/playing/recording state, fractional tick clock, tempo-aware advance, stop returns to the launch tick. Record starts an audio take and a MIDI take; a stop epoch keeps a fast stop from being lost. The demo app moves the session into the CPAL callback and reads `play`, `record` and `stop` commands |
| Tempo / time signature | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TTempoMap` 96 PPQ path; tempo and time-signature changes, bar/beat lookup, tick/ms/sample conversion in both directions |
| Metronome | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live mix | Beat grid follows tempo and time signatures, bar accent, count-in bars, fixed-storage click voice with separate normal/accent levels; `PlaybackSession` mixes the click into the engine block and delays it by the engine latency. The demo enables it by default |
| Loop points | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live re-arm | Start-inclusive/end-exclusive song loop, sample-offset wrap report, overshoot preserved across the loop; `PlaybackSession` keeps one pass scheduled ahead, repeats the loop-relative sample distance, and re-arms notes at the boundary. The demo loops bars 0 to 4 by default |
| Project save / load | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Versioned `rustdaw-project` v2 JSON and bincode: tempo map, time signatures, loop, metronome, tracks (gain/pan/mute/solo), patterns, clips, markers, regions, sends, master/limiter and plugin references with load validation; plugin state blobs carry real VST3 component and controller state. v1 JSON still loads. FLP byte compatibility, audio clips and automation clips are not claimed |
| Audio export (WAV/FLAC) | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Offline engine render with latency trim, range, tail and normalize, and track mute, solo, gain and pan; WAV 16/24-bit and float, 16-bit FLAC through a real encoder |
| MP3 export | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Pure-Rust shine encoder, selectable bitrate, mono or stereo; a Symphonia decode test proves the file |
| MIDI import / export | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Standard MIDI File format 0/1 at 96 PPQ: note, control, tempo and time-signature events, running status, project import/export with note and controller round-trip tests; program changes parse but are not mapped to instruments |

### End-to-End Audio

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Real CPAL output | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `sine_device` opens the default F32 output and renders a real sine note through `Engine::open_device`; the callback adapter re-blocks engine 512-frame blocks into the device buffer size (WASAPI delivered 480 frames) |
| Real VST3 module | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Surge XT 1.3.4 loads from the standard VST3 folder through `libloading`. The effect runs in a live channel insert (peak 0.2921), and the instrument plays live loopMIDI notes without an editor (offline peak 0.3689, device peak 0.2125). The loader creates and connects the edit controller, enumerates parameters and saves component plus controller state. The minimal fixture DLL remains the fallback test |
| MIDI device input | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | loopMIDI 1.0.16.27 port `RustDAW Test` is discovered and opened by `midir`; a real note-on/off sent through the same port reaches `PlaybackSession`, and a live note drives the Surge XT VST3 instrument to the CPAL callback. A recording test captures note, CC and pitch-bend events in a live take. Issue [#4](https://github.com/heresfilly09/RustDAW/issues/4) verified and closed |
| Take WAV writer | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `Take::write_wav` writes 16/24/32-bit and float files through `hound`; a recorded 440 Hz sine is written and decoded back in the test |
| Project bincode save/load | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `Project::to_binary`/`from_binary` round-trip the v2 document plus send levels, master/limiter settings and plugin references with state; a file save/load test checks the full document |
| Full pipeline integration | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `full_pipeline` plays a pattern through the sine instrument, channel strip, master gain and limiter, meters it, and taps the final device buffer from real CPAL callbacks for a non-silent peak; callback and error counts are asserted |

### UI

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Window framework | ![Not Started](https://img.shields.io/badge/-Not%20Started-lightgrey) | | egui, iced, or custom wgpu |
| Main layout (toolbar, browser, editors) | ![Not Started](https://img.shields.io/badge/-Not%20Started-lightgrey) | | |
| Mixer view | ![Not Started](https://img.shields.io/badge/-Not%20Started-lightgrey) | | |
| Piano roll view | ![Not Started](https://img.shields.io/badge/-Not%20Started-lightgrey) | | |
| Playlist view | ![Not Started](https://img.shields.io/badge/-Not%20Started-lightgrey) | | |
| Plugin browser / scanner UI | ![Not Started](https://img.shields.io/badge/-Not%20Started-lightgrey) | | |
| Keyboard shortcuts | ![Not Started](https://img.shields.io/badge/-Not%20Started-lightgrey) | | |
| Theming / skins | ![Not Started](https://img.shields.io/badge/-Not%20Started-lightgrey) | | |
| Resizable / dockable panels | ![Not Started](https://img.shields.io/badge/-Not%20Started-lightgrey) | | |

---

## Tech Stack

| Layer | Choice | Rationale |
|-------|--------|-----------|
| Language | Rust | Memory safety without GC, real-time safe, fearless concurrency |
| Audio I/O | `cpal` | Cross-platform audio device abstraction |
| MIDI | `midir` | Cross-platform MIDI I/O |
| Plugin Hosting | Custom VST3/CLAP | Via `vst3-sys`, `clack-host` |
| UI | TBD | `egui`/`iced`/custom `wgpu` — evaluating |
| Audio DSP | Custom + `fundsp` | Filters, oscillators, envelopes |
| File I/O | `hound`, `symphonia` | WAV/FLAC/MP3 decode |
| Serialization | `serde` + `bincode` | Project files |
| Threading | `crossbeam` | Lock-free channels for RT thread |

---

## Building

```bash
# Prerequisites: Rust 1.75+, ASIO SDK (Windows, optional)
cargo build --release
cargo run --release
```

---

## Contributing

This is an active work-in-progress. See the progress tables above for what needs work. PRs welcome for any "Not Started" component.

---

## License

MIT
