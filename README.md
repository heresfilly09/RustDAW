# RustDAW

A digital audio workstation built from scratch in Rust — real-time audio engine, plugin hosting, sequencing, mixing, and arrangement.

> **Status:** FL Studio 2026 clone milestone — all five phases delivered. The editor now mirrors FL Studio 2026: two-row FL toolbar, channel rack, mixer with 125 inserts and ten slots, piano roll tools and lanes, playlist clips/markers/groups, browser tabs/search/filters, plugin picker, project/audio settings, event editor, automation editor and Edison-style sample editor. Workflows cover patterns and steps, copy/paste, automation clips from knob context menus, tempo automation, time signatures, FLAC/MP3/WAV export, save/load, FLP import, undo/redo and track freeze. Fourteen clean-room stock clones live in `crates/rustdaw-stock` with visual editors (draggable Parametric EQ 2, Fruity Limiter envelope, Gross Beat, Soundgoodizer, Maximus, 3xOsc, Sytrus matrix, FLEX, DirectWave, FPC pads, Slicex, Patcher routing, Dashboard mapping) and reverse-engineering notes in [docs/re-notes/21-fl-stock-plugins-re.md](docs/re-notes/21-fl-stock-plugins-re.md) and [docs/re-notes/22-fl-ui-2026.md](docs/re-notes/22-fl-ui-2026.md). Polish adds mixer docking, saved multi-monitor window bounds, FL shortcut reference, context menus, tooltips, status bar, CPU/MEM meters, autosave and recent projects. Audio-input hardware verification stays open in issue #5. Earlier Phase 1 — RE triage and first Rust translation. The reference is analysed: **the reference DAW** engine (the original vendor, x64 Delphi) and its **reference-host.exe** host shell. Subsystem map and Delphi class model are mapped (3,504 classes, 529 units); the exact `CreateEngineInstance` contract and the returned `TFruityInstanceA`/20-slot interface are read. `rustdaw-mixer` has the six `Mixer.Voices` class records, the full 102-entry slot map, voice state, the `TChanWAVSample` class and its five send-level envelopes, send and route records, buffer allocation geometry, the format-shift copy selection, the insert effect chain, channel strips, send/return buses, the routing matrix, the master bus and the meters, with 133 tests. `rustdaw-engine` adds the six Core Engine layers (CPAL device, block graph, sample scheduling, parallel lanes, planar buffers and latency compensation) with 50 tests, including channel insert alignment through the lane PDC and one that counts allocations across prepared render blocks with a sine note event. `rustdaw-sequencer` adds the Sequencer & Piano Roll layers — MIDI events, the note model, piano-roll editing, velocity/CC lanes, quantization, patterns and steps, and MIDI recording — with 88 tests at 96 PPQ. `rustdaw-playlist` adds Playlist / Arrangement — track lanes, pattern and audio clips, clip edits, automation clips, markers and regions, Song/Pattern modes, time-signature changes and clip property playback — with 36 tests. `rustdaw-record` adds Audio Recording — input monitoring with four modes, gain, stereo separation, metering and monitor latency compensation, plus multi-track takes with the `0x40000` take buffer, track level/mute and four sample depths, sample-accurate punch in/out, and loop passes with take comping — with 31 tests. `rustdaw-instruments` adds Built-in Instruments: the `TS404` subtractive voice with two oscillators, FM/RM, sync, a state-variable filter, one ADSR and one LFO; a layered sampler with key and velocity zones, round-robin, loops, interpolation and declick; a 16-pad drum machine with note mapping, tune, decay and choke groups; and a six-operator FM synth with eight algorithms — with 36 tests. A playback layer turns pattern clips and the tempo map into sample-accurate note events, hands them to `Engine::schedule_note`, and the engine dispatches them to a note sink and a sine instrument per block. `rustdaw-effects` adds Built-in Effects: a three-band parametric strip EQ, a soft-knee compressor, an algorithmic reverb, a tempo-synced stereo delay, a lookahead brickwall limiter, chorus/flanger/phaser, distortion/saturation and a partitioned FFT convolution reverb, all behind the engine `Processor` boundary, with 51 tests and a lane-chain integration test. `rustdaw-project` adds Transport & Project: play/stop/record, tempo and time signatures, metronome, loop points, versioned JSON project files, offline WAV/FLAC/MP3 export and MIDI import/export, with 105 tests. See [docs/re-notes/00-triage.md](docs/re-notes/00-triage.md), [docs/re-notes/02-rtti-vmt.md](docs/re-notes/02-rtti-vmt.md), [docs/re-notes/03-host-shell.md](docs/re-notes/03-host-shell.md), [docs/re-notes/04-engine-instance.md](docs/re-notes/04-engine-instance.md), [docs/re-notes/05-mixer-voices.md](docs/re-notes/05-mixer-voices.md), [docs/re-notes/06-core-engine.md](docs/re-notes/06-core-engine.md), [docs/re-notes/07-plugin-host.md](docs/re-notes/07-plugin-host.md), [docs/re-notes/08-sequencer.md](docs/re-notes/08-sequencer.md), [docs/re-notes/09-playlist.md](docs/re-notes/09-playlist.md), [docs/re-notes/10-audio-recording.md](docs/re-notes/10-audio-recording.md), [docs/re-notes/11-instruments.md](docs/re-notes/11-instruments.md), [docs/re-notes/09-built-in-effects.md](docs/re-notes/09-built-in-effects.md), [docs/re-notes/11-transport-project.md](docs/re-notes/11-transport-project.md) and [docs/re-notes/code-review-graph.md](docs/re-notes/code-review-graph.md).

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
| Reference module triage | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Layers 1–5 done on the reference DAW: 24 DLLs, 740 imports, 3 exports, 58,455 functions |
| Cross-reference index | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `tools/xref.py`: 58,455 functions, 234,786 call edges, 47,197 refs into `.data`, cached |
| Call-resolution probe | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `tools/probe_calls.py`: 4,503 direct calls in 1,500 functions — 88% one gate, 10% two, 1.5% direct |
| Delphi class map | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 3,504 | `tools/rtti_map.py`: Win64 VMT + `TTypeInfo`; name, size, parent, unit, 51,931 virtual slots, 529 units |
| Code attribution | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `tools/attribute.py` maps 51,931 VMT slot pointers to 9,981 distinct targets, all exact function starts; 2,757 are inherited and shared. Names the owner class, slot and unit; also corrected the engine classes to `TFruityInstanceA`/`W` |
| Per-subsystem RE notes | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 20/20 | All 20 subsystems have a note. New: `12-audio-device.md`, `13-graph-routing.md`, `14-buffer-pool.md`, `15-transport-clock.md`, `16-pattern-sequencer-data.md`, `17-gain-pdc-metering.md`, `18-project-render.md`, `19-editor-ui-shortcuts.md`, `20-midi-io.md`. Each records the class sizes, slots, strings and the evidence boundary; `00-triage.md` section 6.1 is the index |
| Code review graph | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `code-review-graph.md`: current host, engine, voice, mixer and Rust map; 20/20 subsystem notes; attribution report; status ledger and a five-item open queue |
| Host shell | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `03-host-shell.md`: startup, Media Foundation gate, 0x38-byte descriptor, `ShowEngineChoice`, signature verification, exact `CreateEngineInstance(0xC0, 0xEDE95A, host, &instance)` call, `instance->vtable[0]()` and the three host thunks decoded |
| Engine instance | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `04-engine-instance.md`: `TFruityInstanceA`/`W`, 32 bytes, 20 slots; A forwards slots 1-15 and 18-19 to W; slot 0 is teardown via finalizer 0xDC2790; all 20 W entries mapped to inputs and behaviour; five API names stay unprovable; host lifetime verified by Frida |
| Data structures | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `data-structures.md`: byte-level catalog of the ABI, 0x38 host descriptor, VMT header, `TTypeInfo`, 20-slot engine instance, voice/channel/pool classes and the `Buffer` prefix; 13 structures in `00-triage.md` §10 |
| Decompiler | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Borer 0.2.12 plus `tools/pseudo.py`, a bounded control-flow sketch that uses the exception table when Borer misses a start (`0x928810`, 501 bytes). Labels blocks, resolves gates and calls; no Ghidra or IDA |

### Core Engine

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Audio device (CPAL) | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TMixerThread` 96 B, DS/ASIO/DWP subclasses, dsound/winmm imports and buffer-length strings. `CpalDevice` selects an F32 range and fills one fixed planar block; config and block tests |
| Real-time audio graph | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Backward-only block DAG; `GraphBuilder` rejects unknown inputs, `AudioGraph` runs topological order and reports longest-path latency; `Constant`, `Gain`, `Sum` |
| Sample-accurate scheduling | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TAudioRenderer` timing constants at `+0x18..+0x3C`; 32-bit counter wrap in `TMixerThread_DS`; absolute-sample queue and block-boundary drain |
| Multi-threaded rendering | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TMixerThread`/`_ASIO`/`_DS`/`TDWPRenderThread`; `LaneSet` starts a persistent worker per lane chunk, sends blocks over bounded channels and sums in lane order |
| Buffer management | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TAudioBuffer` 88 B, `TLFSharedRingBuffer` 112 B, mixer `+0x108`/`+0x110`/`+0x140` geometry; planar `AudioBlock`, pool reserve and ring capacity |
| Latency compensation | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `Mixer.PDC` and latency strings; `TBaseDelayLine` 56 B / `TBasicDelay_32FS` 88 B; `LatencyCompensator` delays every lane and channel instrument input to the longest latency; `Engine` starts routing on the first render |

### Mixer

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Voice class inventory | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live renderer | Six class records (688/760/688/960/920/688 B) build as `LiveVoice`; `VoiceMixer` renders all six through planar `AudioBlock`s. 133 mixer tests pass |
| Channel sample object | ![Done](https://img.shields.io/badge/-Done-brightgreen) | sample sends | `LiveVoice::from_sample_object` copies the five 0xA0 send envelopes into the voice, and the mixer feeds five send buses. A bus test proves the send level |
| Voice layout & slot map | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 102/102 live | Every slot address for all six classes is mapped with bounds-checked lookup; `LiveVoice` keeps the class slot address and the render tests cover every class |
| Voice state | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live state | `MixVoice` models the 13-field slot-8 reset, four initializers and a typed `VoiceState` view; the live voice holds the image and decodes the state |
| Voice records | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live sends | Five 0x24-byte send-envelope states and the 0x30-byte route record round-trip byte-exact; the post-fader records drive the five live buses |
| Buffer geometry | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live staging | The `TResampler` `Buffer` fields, rounded allocation and range rules drive the live voice staging path; exact geometry is tested per block shape |
| Copy callback selection | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 3/3 live | The mode-to-bucket rule and all 24 table slots are mapped from `0x27D360`; the live voice selects the bucket-3 callback for its mode and records its address in the frame table. Staging runs the selected copy body |
| Bucket-3 table contract | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 8/8 live | All eight bucket-3 callback contracts are documented; the live table writes one fraction and one callback pointer per frame and reads them back |
| Copy selection | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 3/3 live | The word, dword and qword copy bodies are mapped, and the live render selects the body from the source mode instead of always using one width |
| Sample copy primitive | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live copy | Word, dword and qword copy plus staging and loop wrap run in `LiveVoice::render_block`; exact bytes and the wrap position are tested |
| Channel strip | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TChannel` 1944 B / 54 slots, unit `Channels`; `ChannelStrip` runs the insert chain then balance pan, fader and mute/solo gating, with checked ranges and lane tests |
| Insert effect slots | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 8 effects | `rustdaw-mixer::inserts`: per-channel `InsertChain` of the eight built-in effects behind `Processor`, bypass per slot, enabled-slot latency; `InsertedInstrument` routes a channel from note to inserts to output; one clip renders through an EQ and limiter chain |
| Send/return routing | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Five send slots match the five `TChanWAVSample` envelope records; `SendBank` routes pre- or post-fader to `AuxBus` returns with gain and mute, with tests for both taps and the five-send limit |
| Signal routing matrix | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `RoutingMatrix` holds explicit input-to-output connections with signed gain, sums many sources into one output and checks ports, gain, port count and shape before changing an output |
| Master bus + limiter | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `MasterBus` sums every input, applies output gain and wraps the `DSP_Lookahead` limiter from `rustdaw-effects`; tests cover summing, the ceiling, bypass, latency and shape checks |
| Metering | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `Meter` reports per-channel peak, RMS and peak hold plus approximate ITU-R BS.1770 K-weighted integrated LUFS on fixed four-channel arrays; no gating, no allocations |

### Plugin Host

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| VST3 scanning | ![Done](https://img.shields.io/badge/-Done-brightgreen) | recursive + cached | `scan.rs` walks the VST3 folder, probes `GetPluginFactory`, `VSTPluginMain` and `clap_entry` in a worker process, and caches by the inner module's size and modification time; a scan of `C:\Program Files\Common Files\VST3` finds Surge XT, the second scan is all cache hits, and replacing a bundle's inner module forces a new probe |
| VST3 processing | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live insert | `process.rs`: `PluginProcessor` and engine `Processor` for `Vst3Instance`, planar f32 blocks via `libloading` FFI; mixer `InsertEffect::external` hosts it in a channel insert. Surge XT Effects changes a test sine by up to 0.2, so the live peak is not a dry pass-through |
| VST3 instrument hosting | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Browser load | `IPluginFactory3` subcategories and zero-input buses classify instruments; the browser loads Surge XT onto a track, and a sequenced note renders non-silent audio through the channel strip |
| Vendor plugin GUI | ![Done](https://img.shields.io/badge/-Done-brightgreen) | native window | Double-click a mixer insert to open the live insert's own `IPlugView` in a Win32 window. `attached(hwnd, "HWND")`, `onSize` and per-frame message pumping keep it live, so edits reach the audible instance; a plugin without a view falls back to parameter sliders. An ignored Surge XT test attached the vendor view to the project session's insert |
| CLAP support | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live processing | `ClapPlugin` opens `clap_entry`, creates an audio-effect instance, activates it and processes planar audio through the CLAP ABI. Surge XT Effects changed the test signal on every block and reported latency 0 |
| Parameter automation | ![Done](https://img.shields.io/badge/-Done-brightgreen) | timeline to live VST3 | `TimelineParamAutomation` reads an `AutomationLane` at each block boundary and calls `Vst3Instance::set_parameter` only when the value changes. A Surge XT test reads back 0.2, 0.52 and 0.8 at the lane points |
| State save/restore | ![Done](https://img.shields.io/badge/-Done-brightgreen) | real VST3 state | `Vst3Instance::save_plugin_state` calls `IComponent::getState` and `IEditController::getState` through a host `IBStream`, writes a versioned blob, and restores both. A Surge XT parameter changed from 0.5 to 0.75 survived a bincode project save/load and restored at 0.75 |
| Sandboxing | ![Done](https://img.shields.io/badge/-Done-brightgreen) | async child process | `AsyncSandboxedVst3` loads a real VST3 in `rustdaw-plugin-worker`, starts before the module handshake, and sends blocks through a bounded queue with `try_send`; `--sandbox-effect` uses this route. A test proves every block returns in under 50 ms and the effect still produces signal. A hung worker is killed after the 250 ms timeout. The bridge adds one block of latency and reports it to PDC |
| GUI hosting | ![Done](https://img.shields.io/badge/-Done-brightgreen) | vendor IPlugView | `Vst3EditorWindow` creates a native Win32 parent, attaches the real vendor `IPlugView` and resizes to its preferred size, with an `IPlugFrame` for plugin-requested resizes. A Surge XT test opens the window, reads its size and finds the child window the plugin creates; `cargo run -p rustdaw-app -- --plugin-editor <path>` opens it. `GenericEditorWindow` remains the parameter fallback |

### Sequencer & Piano Roll

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| MIDI event handling | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TMidiEvent` 40 B / 2 slots; `MidiEncoder`/`MidiDecoder` with running status, SysEx, clock and song position; 96 PPQ tempo map |
| MIDI note model | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `Note` 128 keys, `NoteSet` sorted by start/key, `max_end` from the `0xC5C980` scan; note start at record `+0`, length at `+8`, stride at channel `+0x10` |
| Piano roll rendering | ![Done](https://img.shields.io/badge/-Done-brightgreen) | eframe window | `rustdaw-ui` builds the `rustdaw-editor` binary, whose `src/main.rs` calls `eframe::run_native`; `cargo run -p rustdaw-ui --bin rustdaw-editor` opens a real `1280x720` window and draws the 128-key grid, beat lines and notes from `PianoRollView`. A click on empty grid space adds a note to the model and to the live session. The window was launched on screen and captured |
| Note editing | ![Done](https://img.shields.io/badge/-Done-brightgreen) | window edits | The window selects on click and moves or resizes on drag; the toolbar adds, deletes, duplicates, moves, resizes and transposes. Headless tests cover each edit path |
| Velocity / CC lanes | ![Done](https://img.shields.io/badge/-Done-brightgreen) | window + MIDI events | The window draws and edits the velocity bars and CC curve. `ControllerLane::events` emits ordered `MidiMessage::ControlChange` events for playback, and the lane tests check the range and channel |
| Quantization | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TPRQuantizeForm` 2224 B / 115 slots; grid, strength, start/end/duration scopes and groove template |
| Pattern system | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TPLArrangement` 138400 B; patterns with lowest free id, clips with offset/trim, overlap refusal and note resolution |
| Step sequencer | ![Done](https://img.shields.io/badge/-Done-brightgreen) | eframe grid | `rustdaw-ui` draws the 16-step grid, toggles cells, advances the playhead, sets shuffle and burns the grid to a pattern, which the existing pattern playback can play. Headless tests pass |
| Channel rack | ![Done](https://img.shields.io/badge/-Done-brightgreen) | per-channel grid | `ChannelRack` lists one instrument channel per row with its own 16-step grid. A pattern picker and a playlist clip click load a pattern; Write updates the selected pattern, or burns a new one and places its clip at the next free bar. Every lit step writes a one-step note with an explicit `note.track`, and a plain note still follows its arrangement clip track. Tests write the grid back, burn without an overlap and hear key 60 on channel 0 and key 36 on channel 1 |
| MIDI recording | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live take | `TMidiRecorder` 176 B, `TMidiLoopRecorder` 120 B; note pairing, takes, loop wrap, quantize on stop, blend/replace commit. `PlaybackSession` also captures live note-on/off, velocity, channel, control changes and pitch bend in `LiveMidiTake` |
| Playback scheduler | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `PlaybackScheduler` maps ticks through `TempoMap` to samples; `schedule_into` feeds `Engine::schedule_note`; engine sink test renders one clip in 47 blocks |
| Sine instrument | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `SineInstrument` starts a sine voice on note-on and gates it on note-off; fixed voice storage, clipped output; one-note and overlapping-note clip samples match the expected sines |
| Instrument channel routing | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 4 instruments | `Engine::set_channel_instrument` gives one instrument per channel, keyed by `NoteEvent.track`, with the default instrument as fallback; one pattern clip renders through the synth, sampler, drum machine and FM synth; `cargo run -p rustdaw-app -- --instrument drums` plays the demo |

### Playlist / Arrangement

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Timeline with tracks | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TPLArrangement` 138400 B / 0 slots; `TPLTrackInfo` 276 B, live cache 8 B, track array; `rustdaw-playlist` track lanes, free ids, remove/reorder and mute/solo tests |
| Pattern clips | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TPLClipPropForm` 2400 B / 115 slots; start, length, offset and pattern source; trim, move, split, duplicate, merge and fade tests |
| Audio clips | ![Done](https://img.shields.io/badge/-Done-brightgreen) | app playback | `AudioClip` decodes WAV, FLAC and MP3, resamples to the device rate and mixes timeline clips at their playlist tick; `--audio-clip` places one at tick zero. Pattern instrument blocks and clip audio both run through the same arrangement-track `ChannelStrip` (fader, pan, mute, solo, hosted inserts and sends) before the master, so one plugin instance processes both sources. The session test matches the source buffer, and strip tests prove mute, pan, gain and sends for pattern and clip audio; a Surge XT insert test proves the hosted effect processes the clip. Gain and pan automation also apply |
| Automation lanes | ![Done](https://img.shields.io/badge/-Done-brightgreen) | curve editor + live fader/pan | `TPLMEnvEditor` 240 B; 24-byte automation point; add/delete/move/tension/curve commands; envelope keeps 2 points, LFO keeps 1. `AutomationEditor` snaps to the sixteenth grid, adds on click, moves on drag and deletes on right-click; the editor window draws the curve. Every edit writes the curve into the project and the live session, and the session applies parameter 0 as track gain and parameter 1 as pan to the clip strip each block without stopping. Two tests draw a volume curve, play and prove the gain follows it |
| Clip operations | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live timeline | `Project` move, split, duplicate and merge edit the sequencer `Arrangement`; `PlaybackSession::reload_timeline` rebuilds the note schedule. A test moves a clip to tick 48 and hears it late, then splits, copies and merges it |
| Markers / regions | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live seek | `Project::apply_to_session` installs sorted markers and regions; `PlaybackSession` seeks to the next/previous marker or a region start and rebuilds the engine queue. A test jumps 0 → 96 → 384 → 96 and then to a region at 192 |
| Song mode / pattern mode | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live switch | `PlaybackSession::set_play_mode` switches between the arrangement and a selected pattern tiled four times from tick zero; the pattern path rebuilds the note schedule and is tested with an empty arrangement |
| Time sig changes | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live transport | The sorted change map and bar/beat/tick math pass tests; `Project::apply_to_session` installs the project map before playback, and a 7/8 then 3/4 test proves the session bar lengths change at tick 384 |

### Audio Recording

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Input monitoring | ![In Progress](https://img.shields.io/badge/-In%20Progress-yellow) | no input stream | `TWAVMonitor` 112 B / 0 slots has four monitor modes, gain, stereo separation and latency compensation; no CPAL input stream is opened, so no live signal reaches it (issue [#5](https://github.com/heresfilly09/RustDAW/issues/5)) |
| Multi-track recording | ![In Progress](https://img.shields.io/badge/-In%20Progress-yellow) | master-output takes | `TAudioRecorder` 248 B / 4 slots, `TAudioRecorderTake` 200 B, four sample depths and a WAV writer pass tests; `PlaybackSession` records the master output, not an external input, and arms one track |
| Punch in/out | ![Done](https://img.shields.io/badge/-Done-brightgreen) | session take | `PlaybackSession::record` during playback starts the take at the punch point and `stop` closes it; the timed test checks the take start, frame count and end sample |
| Loop recording + comping | ![In Progress](https://img.shields.io/badge/-In%20Progress-yellow) | model only | `TMidiLoopRecorder` 120 B and `looprec.rs` model one take pass per repeat with comped segments; the live session does not record loop passes or comp takes |

### Built-in Instruments

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Subtractive synth | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TTS404` 256 B / 0 slots, `TMixVoice404` 688 B / 17; two oscillators with FM/RM and sync, state-variable filter, ADSR, LFO; `synth.rs` |
| Sampler | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TWAVSample` 376 B / 3, `TChanWAVSample` 1176 B / 3; key and velocity zones, round-robin groups, loop points, linear interpolation and declick fades; `sampler.rs` |
| Drum machine | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `TStepSeqForm` 2704 B / 129, `TSSGrid` 8992 B / 59; 16 pads on notes 36..51, per-pad gain, pan, tune, decay and choke group; `drums.rs`; insert FX open. A project track can carry a `SampleKit`, which loads arbitrary WAVs into a DrumMachine on project open and offline export; the sampled v2 beat uses one kit per drum track |
| FM synth | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `OP 1`..`OP 6`, `OPERATOR [1..6]`, `MOD MATRIX`; six sine operators, eight routing algorithms, per-operator ratio, level, detune, feedback and ADSR; `fm.rs`; exact matrix open |
| Project presets | ![Done](https://img.shields.io/badge/-Done-brightgreen) | track names | A saved track named `drums`, `808`, `fm`, `pad` or `synth` builds the matching preset on load, in the editor and in offline renders. The 808 pads share a choke group, and a slide note retunes the ringing voice. The 808 covers the E-minor and D-minor roots. `examples/osamason_beat.rs` writes `projects/osamason-beat.json`; `examples/osamason_type_beat.rs` writes the 155 BPM D-minor `projects/osamason-type-beat.json`; `examples/osamason_beat_v2.rs` writes the 147 BPM E-minor `projects/osamason-beat-v2.json` with seven sample-backed DrumMachine tracks and a built-in FM pluck |

### Built-in Effects

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Parametric EQ | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 3 bands | `FXSettings` strip controls `MixEQLevel/Freq/BW{1,2,3}`; three RBJ peaking bands with frequency, gain and bandwidth; `eq.rs` |
| Compressor | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `DSP_Lookahead` `TPeakLookahead` 88 B / 4 slots with block peak hold; soft-knee gain computer, attack/release, makeup and lookahead; `compressor.rs` |
| Reverb | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `DSP_Reverb` `TDelayLine` 40 B and `TFilterLine` 48 B; four damped combs and two allpasses per channel, predelay, width and mix; `reverb.rs` |
| Delay | ![Done](https://img.shields.io/badge/-Done-brightgreen) | tempo sync | `DSP_Delay` `TBaseDelayLine` 56 B / 1 slot; `DelayTimeWheel`, `DelayFeedWheel`, `PingPongDelayBox`; fractional line, damping, ping-pong and note divisions; `delay.rs` |
| Limiter | ![Done](https://img.shields.io/badge/-Done-brightgreen) | brickwall | `TPeakLookahead` and `0.2 dB limiter safety`; lookahead brickwall with ceiling clamp, release and reported latency; `limiter.rs` |
| Chorus/Flanger/Phaser | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 3 effects | `Chorus speed/depth/delay/feedback/blur/color` and `Phaser Freq/Mix/width`; stereo chorus, flanger and 2-12 stage phaser; `modulation.rs` |
| Distortion | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 4 curves | `DISTORTION`, `FEEDBACK DISTORTION`, `Saturation curve` and mode A/B; soft, hard, fold and tube curves with drive, tone, feedback and mix; `distortion.rs` |
| Convolution reverb | ![Done](https://img.shields.io/badge/-Done-brightgreen) | IR loader | `DSP_FFT` `TFFT` 64 B / 1 slot and `TFFTBankFFT` 96 B; uniform partitioned FFT convolution, mono or stereo IR, predelay and mix; `convolution.rs` |

### Transport & Project

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Play / Stop / Record | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live session | `rustdaw-project::transport` clock plus `PlaybackSession`: stopped/playing/recording state, fractional tick clock, tempo-aware advance, stop returns to the launch tick. Record starts an audio take and a MIDI take; a stop epoch keeps a fast stop from being lost. The demo app moves the session into the CPAL callback and reads `play`, `record` and `stop` commands |
| Tempo / time sig | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live | `TTempoMap` drives live playback with bar/beat and sample conversion; `PlaybackSession::set_time_signature_map` and `Project::apply_to_session` carry the saved signature map into the running transport |
| Metronome | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live mix | Beat grid follows tempo and time signatures, bar accent, count-in bars, fixed-storage click voice with separate normal/accent levels; `PlaybackSession` mixes the click into the engine block and delays it by the engine latency. The demo enables it by default |
| Loop points | ![Done](https://img.shields.io/badge/-Done-brightgreen) | live re-arm | Start-inclusive/end-exclusive song loop, sample-offset wrap report, overshoot preserved across the loop; `PlaybackSession` keeps one pass scheduled ahead, repeats the loop-relative sample distance, and re-arms notes at the boundary. The demo loops bars 0 to 4 by default |
| Project save/load | ![Done](https://img.shields.io/badge/-Done-brightgreen) | v3 document | Versioned v3 JSON and bincode save tempo, tracks, patterns, markers, sends, master/limiter, VST3 state, timeline audio clips and automation clips with load validation. A round-trip test re-decodes the audio clip and reads the automation value after load. File > Open Project loads a typed path into the panels and the active window, so Space plays it; a test opens `projects/osamason-beat.json`, renders its session and hears the intro |
| FLP project import | ![Done](https://img.shields.io/badge/-Done-brightgreen) | .flp | Reads the `FLhd`/`FLdt` chunks and event sizes, including the id-172 escape. Imports tempo, pattern names and 24-byte notes, channel gain and pan, playlist pattern clips, and plugin names, scaling positions and lengths from the file PPQ to 96. File > Import FLP opens a typed-path dialog; a fixture test and a real FL Studio 2026 demo test cover the path |
| Audio export | ![Done](https://img.shields.io/badge/-Done-brightgreen) | File > Export Audio | Offline render with latency trim, range, tail and normalize writes WAV 16/24-bit, float and MP3. The UI runs the render on a worker thread and shows a progress bar. Pattern instruments and timeline clips mix through their track strip, hosted inserts, pre/post-fader sends, master gain and limiter; tests prove a hosted insert, an aux send and master gain reach the file |
| MP3 export | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Pure-Rust shine encoder, selectable bitrate, mono or stereo; a Symphonia decode test proves the file |
| Stem export | ![Done](https://img.shields.io/badge/-Done-brightgreen) | File > Export Stems | Each track renders from a clone with the other tracks muted and solos cleared, so only its notes, strip and inserts reach a 24-bit WAV named after the track. The full master follows as `Master.wav`. A 3-track test finds 3 stems + master and confirms each stem follows its track gain |
| MIDI import / export | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Standard MIDI File format 0/1 at 96 PPQ: note, control, tempo and time-signature events, running status, project import/export with note and controller round-trip tests; program changes parse but are not mapped to instruments |
| Undo / redo history | ![Done](https://img.shields.io/badge/-Done-brightgreen) | project + editor | `ProjectHistory` stores whole-project snapshots, so note add/remove/move, clip add/remove/move, track gain/pan/mute, master gain and plugin load/unload all undo and redo; a failed edit changes nothing. The editor binds Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y, ignores them while a text field has focus, has Undo/Redo buttons, and snapshots its demo project too, so a burned pattern or an added audio clip reverses. Tests send real key events, undo and redo a note, and restore a burned pattern with its clip |
| Multiple project windows | ![Done](https://img.shields.io/badge/-Done-brightgreen) | per-window engine | `ProjectWindows` owns every open project, and each one builds its own `Engine`, `PlaybackSession` and transport. The editor keeps one native eframe window; the Window menu lists, opens, activates and plays its projects, and the window follows the active one. A test opens two projects, plays the first and proves the second stays stopped at tick zero |

### End-to-End Audio

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Real CPAL output | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `sine_device` opens the default F32 output and renders a real sine note through `Engine::open_device`; the callback adapter re-blocks engine 512-frame blocks into the device buffer size (WASAPI delivered 480 frames) |
| Real VST3 module | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | Surge XT 1.3.4 loads from the standard VST3 folder through `libloading`. The effect runs in a live channel insert (peak 0.2921) and changes a test sine by up to 0.2; the instrument plays live loopMIDI notes without an editor (offline peak 0.3689, device peak 0.2125). The loader creates and connects the edit controller, enumerates parameters and saves component plus controller state. The minimal fixture DLL remains the fallback test |
| MIDI device input | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | loopMIDI 1.0.16.27 port `RustDAW Test` is discovered and opened by `midir`; a real note-on/off sent through the same port reaches `PlaybackSession`, and a live note drives the Surge XT VST3 instrument to the CPAL callback. A recording test captures note, CC and pitch-bend events in a live take. Issue [#4](https://github.com/heresfilly09/RustDAW/issues/4) verified and closed |
| Take WAV writer | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `Take::write_wav` writes 16/24/32-bit and float files through `hound`; a recorded 440 Hz sine is written and decoded back in the test |
| Project bincode save/load | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `Project::to_binary`/`from_binary` round-trip the v2 document plus send levels, master/limiter settings and plugin references with state; a file save/load test checks the full document |
| Full pipeline integration | ![Done](https://img.shields.io/badge/-Done-brightgreen) | | `full_pipeline` plays a pattern through the sine instrument, channel strip, master gain and limiter, meters it, and taps the final device buffer from real CPAL callbacks for a non-silent peak; callback and error counts are asserted |

### UI

| Component | Status | Progress | Notes |
|-----------|--------|----------|-------|
| Window framework | ![Done](https://img.shields.io/badge/-Done-brightgreen) | eframe + CPAL | `cargo run -p rustdaw-ui --bin rustdaw-editor` opens the native `RustDAW editor` window (`1280x720`, minimum `1024x620`) and repaints every 16 ms. The toolbar has Play, Stop, Record, BPM and the transport tick; a left browser lists audio files and scanned plugins; F5/F6/F7 switch Playlist, Piano Roll and Mixer. Play opens the default CPAL output and renders a real `PlaybackSession`, so mixer and send changes reach the speakers while it runs. A real-device smoke test opens the output and checks a non-silent device buffer. The window was launched and captured on screen |
| Full-chain smoke test | ![Done](https://img.shields.io/badge/-Done-brightgreen) | editor + full path | One headless editor test loads pattern notes, a Surge XT insert, a send, a volume curve and an audio clip, calls Play and checks the block the CPAL callback receives: non-silent master, one loaded plugin and a live aux return. A separate real-device smoke test opens the default output and checks a non-silent device buffer. The physical loopMIDI input test remains issue #6 |
| Main layout | ![Done](https://img.shields.io/badge/-Done-brightgreen) | FL window | The editor opens on the Playlist with the Browser on the left, the channel rack beside the timeline, a persistent mixer at the bottom and a status bar below it. The top bar has painted Play, Stop and Record buttons, PAT/SONG, tempo and bars:beats:ticks displays, a snap selector, CPU and memory bars, a master knob, menus, undo/redo and eight view tabs. The right inspector is hidden by default and opens from the View menu. The window was launched on screen and captured |
| FL Studio skin | ![Done](https://img.shields.io/badge/-Done-brightgreen) | painted controls | The fixed palette uses `#2A2A2A` background, `#333333` panels, `#FF6600` orange, `#CCCCCC` text and `#1A1A1A` borders. Knobs, faders, meters, transport buttons, step cells, channel LEDs, piano keys, clip previews, waveforms and the master limiter use `ui.painter()`; the main workspace has no default egui sliders. The palette and painted-control tests in `fl_theme` cover every custom control |
| Mixer view | ![Done](https://img.shields.io/badge/-Done-brightgreen) | strips + aux buses | The wide master strip comes first with its own fader, meter, limiter switch and ceiling knob. Numbered strips follow with a painted pan knob, a vertical dB fader with an `-inf` scale, a green-to-red peak/RMS meter, circular mute/solo buttons, a send-bus menu, a scrollable insert list that opens every vendor editor and an orange routing arrow to the next channel. Each send feeds a real pre-fader aux return bus that sums into the master, and pattern notes and timeline audio clips run through the same strip and its hosted inserts. Tests change a strip, a send, the master gain and the limiter and prove the project, active window and session take the values |
| Piano roll view | ![Done](https://img.shields.io/badge/-Done-brightgreen) | grid + pattern data | `rustdaw-ui` draws an FL piano roll with a painted keyboard column, FL grid colours, orange selected notes, a header with pattern and note counts, velocity bars and a CC curve from `PianoRollView`. A click on empty grid space adds a snapped note at that key and tick; a right-click on a note deletes it; drag moves or resizes. Every edit writes back into the selected project pattern and reschedules a playing loop from the current playhead. Tests prove the click coordinate adds the right note, the edits reach the pattern, and a new note plays in the current loop |
| Playlist view | ![Done](https://img.shields.io/badge/-Done-brightgreen) | track lanes + drag | FL timeline lanes show TRACK labels, a bar ruler, alternating rows, coloured pattern clips with note previews, audio clips with waveform previews, NOTE/CHAN/PAT tabs, zoom buttons, wheel scroll and a draggable scrollbar. A vertical scroll keeps every track lane reachable. Both clip types drag to a new track and a snapped tick, and the selected snap grid sets the move grid; a pattern click loads the clip's pattern in the rack and a double-click opens the rack page. An orange playhead follows the active session position. Tests move a pattern clip and an audio clip, then undo each |
| Sample browser / preview | ![Done](https://img.shields.io/badge/-Done-brightgreen) | folder + preview bus | `SampleBrowser` scans a configurable folder for WAV, FLAC and MP3 files; the editor window lists them, auditions one through a separate CPAL `PreviewOutput` bus (not the master) and drags a row onto a timeline lane to create a real audio clip. The Browser shows the selected file as an orange waveform. The preview decodes at the rate the device negotiated, so its pitch does not change; a peaks test checks the waveform buckets, a dragged clip renders through the session, and the active session reloads its timeline clips without a stop |
| Plugin browser | ![Done](https://img.shields.io/badge/-Done-brightgreen) | scan + host | The left browser lists every scanned plugin by name and type; the Plugins page adds the path and scan controls. A click adds the plugin on the selected track's first free insert and swaps one instance directly into the live strip chain, so playback continues and the same instance processes pattern notes and clips. `Remove last insert` and `Remove track inserts` remove live with undo, and each swap gets a 5 ms fade-in to avoid a click. The saved state restores on project open, each load records one undo step, and Ctrl+S copies live VST3 state into the project. A browser test loads Surge XT Effects while playing, proves playback continues with one loaded instance and non-silent pattern audio, then removes it while playback continues; save/reload tests prove a changed VST3 parameter is restored from the project state blob |
| Keyboard shortcuts | ![Done](https://img.shields.io/badge/-Done-brightgreen) | transport + views | Space plays or pauses the active project without moving the playhead, Escape stops, R records, Ctrl+S saves the project, F5/F6/F7 switch to playlist, piano roll and mixer, and Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y undo and redo. A focused text field keeps its keys. A test sends every shortcut as a real key event |
| Theming | ![Done](https://img.shields.io/badge/-Done-brightgreen) | fixed FL palette | The editor applies one fixed FL Studio theme on every start: `#2A2A2A` background, `#333333` panels, `#FF6600` selected items and active controls, `#CCCCCC` text, `#1A1A1A` borders and compact sans-serif type. The Theme menu resets the panel layout. A test checks the fixed palette, selection colour and text colour |
| Dockable panels | ![Done](https://img.shields.io/badge/-Done-brightgreen) | resizable + saved | The left Browser, bottom Mixer and hidden-by-default right Inspector are resizable egui panels. The channel rack has FL minimize and close buttons, and the Browser has six folder tabs and collapsible sections. Browser, inspector and status visibility and the side widths are saved in `ui.json` and restored, and the View menu toggles each panel. A test hides every panel, draws the layout and round-trips the sizes |

### FL Studio 2026 Clone

| Phases | Status | Notes |
|--------|--------|-------|
| Phase 1: open issues | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Issue #7 notes route through their track strip (closed with evidence); issue #6 full-chain CPAL playback verified (closed); UI repaints only on state changes with 33 ms animation frames. Issue #5 audio input device verification stays open with label help wanted |
| Phase 2: exact UI | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Toolbar, channel rack, mixer, piano roll, playlist, browser and extra windows rebuilt after FL Studio 2026 measurements; `rustdaw-editor` bin runs the real eframe window |
| Phase 3: workflows | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Patterns, steps, piano roll editing, auto-routing, VST3/CLAP, automation clips and tempo automation, audio recording, WAV/MP3/FLAC export, save/load, FLP import, undo/redo, copy/paste, time signatures and track freeze (renders track plus inserts without the master bus, replaces the track clips with the frozen clip, flattens its strip; Ctrl+Z restores it) |
| Phase 4: stock clones | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Fourteen clean-room clones in `crates/rustdaw-stock` with RE notes and visual editors |
| Phase 5: polish | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Dockable mixer, saved window bounds for multi-monitor, FL shortcut reference, context menus, drag-drop, tooltips, status bar, CPU/MEM meters, autosave and recent projects |
| FL Studio 2026 toolbar | ![Done](https://img.shields.io/badge/-Done-brightgreen) | two rows | Logo block, FILE/EDIT/ADD/PATTERNS/VIEW/OPTIONS/TOOLS/HELP menus, painted transport, PAT/SONG toggle, large BPM readout, bars:beats:ticks and min:sec:ms clocks, snap selector, pattern selector, CPU/MEM meters, master knob and live scope |
| Channel rack | ![Done](https://img.shields.io/badge/-Done-brightgreen) | steps + graph | Header, pattern picker, swing and step-length knobs, WRITE switch, rows with LED/name/keyboard icon/volume/pan/16 steps, right-click step editor, row context menu (insert, clone, delete, move, assign, piano roll, instrument editor), velocity graph, add button and browser drops |
| Mixer 125 inserts | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 125 strips x 10 slots | Wide master strip, 1/10 slot counter, scrollable inserts 1-125 with pan, dB fader, meter, stereo separation, M/S and ten loadable slots, send routing, dock modes and track menu |
| Piano roll tools | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 7 tools + lanes | Draw, Paint, Delete, Mute, Slide, Select and Chord tools, full snap list, ghost notes, scale highlight, quantize, transpose, velocity/CC/pan lanes, note properties and event editor |
| Playlist clips and picker | ![Done](https://img.shields.io/badge/-Done-brightgreen) | clips + markers | Pattern, audio and automation clips with previews, move and right-edge resize, left pattern picker, track headers with lock/group/color/rename/sizing, markers, regions, snap/zoom and drag-drop |
| Browser tabs and search | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 6 tabs | ALL/PROJECT/PLUGINS/PRESETS/SOUNDS/STARRED, search, Genre/Instrument/One-Shot/Loop filters, preview waveform with play/star/place, drag to playlist or rack, stock presets, plugin scan and picker |
| FL dialogs and Edison | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 7 windows | Plugin picker, project settings, audio settings, event editor, automation clip editor, Edison-style sample editor (cut/copy/paste, trim, normalize, fades, reverse, time stretch, 24-bit WAV) and keyboard shortcut reference |
| Stock plugin editors | ![Done](https://img.shields.io/badge/-Done-brightgreen) | 14 editors | Visual Parametric EQ 2 with draggable bands, Fruity Limiter envelope, Gross Beat, Soundgoodizer and Maximus; their edits are pushed to the live insert slot. Generator editors for 3xOsc, Sytrus, FLEX, DirectWave, FPC and Slicex edit the clean-room stock models. Patcher and Dashboard open from the TOOLS menu. Stock parameters are not yet stored in project files |
| Polish and multi-monitor | ![Done](https://img.shields.io/badge/-Done-brightgreen) | saved bounds | Window position and size persist in `ui.json` so the editor reopens on the same monitor; mixer dock modes, context menus, tooltips, status bar, CPU/MEM meters, autosave and recent projects |

### FL Studio 2026 Stock Clones

| Plugin | Status | Notes |
|--------|--------|-------|
| Edison | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Audio editor buffer: waveform peaks, selection, cut/copy/paste, trim, normalize, fades, reverse, WSOLA time stretch, undo/redo, WAV export |
| Patcher | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Signal graph with Input/Output/Gain/EQ/Reverb/Delay/Distortion/Limiter/Filter/Merge nodes, cycle-free connections, routing matrix and editor canvas |
| Dashboard | ![Done](https://img.shields.io/badge/-Done-brightgreen) | MIDI control surface: CC/note mappings, ranges, four curves, learn mode and mapping table |
| Gross Beat | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Stutter, gate, reverse, tape-stop, scratch and sidechain time/volume patterns |
| Soundgoodizer | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Modes A-D with compressor, limiter and gain-reduction meters |
| Maximus | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Three-band compressor/limiter, crossovers, master limiter and emphasis |
| Parametric EQ 2 | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Seven bands with drag handles, band kinds and live magnitude curve |
| Fruity Limiter | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Compressor and brickwall limiter modes with gain-reduction envelope |
| Sytrus | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Six-operator FM/RM synth, modulation matrix, envelopes, filter and eight presets |
| 3x Osc | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Three oscillators with five waveform types, envelope, filter and LFO |
| FLEX | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Preset instrument with two layers, eight macros, unison, sample layer, delay and reverb |
| DirectWave | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Sampler with sample pool, key/velocity zones, glide and loops |
| FPC | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Four banks of sixteen pads, layers, gain/pan/tune/decay, choke and mute groups |
| Slicex | ![Done](https://img.shields.io/badge/-Done-brightgreen) | Transient detection, beat slicing, per-slice playback and time stretch |

See [docs/re-notes/21-fl-stock-plugins-re.md](docs/re-notes/21-fl-stock-plugins-re.md) for the DLL reverse-engineering notes and [docs/re-notes/22-fl-ui-2026.md](docs/re-notes/22-fl-ui-2026.md) for the FL Studio 2026 UI measurements.

---

## Tech Stack

| Layer | Choice | Rationale |
|-------|--------|-----------|
| Language | Rust | Memory safety without GC, real-time safe, fearless concurrency |
| Audio I/O | `cpal` | Cross-platform audio device abstraction |
| MIDI | `midir` | Cross-platform MIDI I/O |
| Plugin Hosting | Custom VST3/CLAP | Via `vst3-sys`, `clack-host` |
| UI | `egui` + custom painting | Immediate-mode window with FL Studio-style painted controls |
| Audio DSP | Custom + `fundsp` | Filters, oscillators, envelopes |
| File I/O | `hound`, `symphonia` | WAV/FLAC/MP3 decode |
| Serialization | `serde` + `bincode` | Project files |
| Threading | `crossbeam` | Lock-free channels for RT thread |

---

## Building

```bash
# Prerequisites: Rust 1.75+, ASIO SDK (Windows, optional)
cargo build --release

# Editor window (eframe)
cargo run -p rustdaw-ui --bin rustdaw-editor

# Console demo player
cargo run --release -p rustdaw-app

# Example projects + WAV (trap beats, built-in sounds)
cargo run -p rustdaw-project --example osamason_beat -- projects/osamason-beat.json exports/osamason-beat.wav
cargo run -p rustdaw-project --example osamason_type_beat -- projects/osamason-type-beat.json exports/osamason-type-beat.wav

# Sampled 147 BPM E-minor beat (local sample library, outside the repo)
cargo run -p rustdaw-project --example osamason_beat_v2
```

The sampled example reads `C:\Users\user\RustDAW\samples` by default; pass
another folder as the first argument. It loads the tuned 808s, kick, snare,
clap, hats and rim through sample-backed DrumMachine kits. Its WAVs are not in
the repo and are not MIT-licensed. See
`docs/re-notes/12-fl-stock-plugins.md`.

---

## Contributing

This is an active work-in-progress. See the progress tables above for what needs work. PRs welcome for any "Not Started" component.

---

## License

MIT
