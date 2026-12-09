# RustDAW — FreeCODE Development Brief

## What This Is

You are building a **digital audio workstation (DAW) in Rust** from scratch. This is an open-source music production application. Think of it as a pattern-based DAW with a mixer, piano roll, step sequencer, playlist/arrangement view, plugin hosting, and built-in instruments/effects.

The repo is at `C:\Users\user\RustDAW`. The README.md has the full component breakdown and progress tables. Update badge status as you complete components.

## Priority Order

Build in this order — each layer enables the next:

### Phase 1: Audio Foundation
1. **Audio device output** — use `cpal` crate, open default output device, play a sine wave to prove it works
2. **Audio graph** — lock-free node-based processing graph. Each node: instrument, effect, or mixer channel. Topological sort for processing order. Real-time thread must never allocate.
3. **Buffer management** — pre-allocated ring buffers, lock-free SPSC channels between UI thread and audio thread (`crossbeam`)

### Phase 2: MIDI & Sequencing
4. **MIDI note model** — data structures for notes (pitch, velocity, start tick, duration), patterns, and a global tick clock
5. **Pattern sequencer** — pattern-based composition. Each pattern holds MIDI data for one instrument. Patterns trigger from a playlist.
6. **Transport** — play/stop, tempo (BPM), tick-to-sample conversion, loop points

### Phase 3: Mixer
7. **Channel strips** — gain, pan, mute, solo per channel
8. **Insert FX slots** — chain of audio processors per channel
9. **Send/return** — aux buses
10. **Master bus** — final output with metering

### Phase 4: Plugin Hosting
11. **VST3 scanning** — find installed VST3 plugins using `vst3-sys`
12. **VST3 audio processing** — load plugin, process audio through it
13. **CLAP support** — via `clack-host`
14. **Plugin GUI embedding** — host plugin editor windows

### Phase 5: Built-in Instruments & FX
15. **Subtractive synth** — oscillators (saw/square/tri/sine), multimode filter, ADSR envelopes, LFO
16. **Sampler** — load WAV/FLAC, pitch-shift, ADSR, multi-layer
17. **Drum machine** — 16 pads, per-pad sample + FX
18. **EQ, Compressor, Reverb, Delay, Limiter** — standard built-in effects

### Phase 6: UI
19. **Window + layout** — evaluate `egui`, `iced`, or raw `wgpu`. Main window with toolbar, sidebar browser, tabbed editors
20. **Mixer view** — visual channel strips, knobs, faders, meters
21. **Piano roll** — MIDI note grid, draw/select/move/resize notes
22. **Playlist** — horizontal timeline, drag pattern/audio clips
23. **Step sequencer** — drum pattern grid view

### Phase 7: I/O
24. **Project save/load** — serialize full state with `serde` + `bincode`
25. **Audio export** — offline render to WAV/FLAC via `hound`
26. **MIDI import/export**

## Architecture Decisions

- **Real-time thread is sacred.** No allocations, no locks, no I/O on the audio thread. Use lock-free channels (`crossbeam::channel`) for UI↔audio communication.
- **Audio graph is a DAG.** Nodes are instruments/effects/mixer channels. Edges are audio connections. Process in topological order each buffer.
- **Pattern-based.** Composition is pattern-centric: create patterns, place them on a linear timeline. This is the core workflow.
- **Plugin delay compensation (PDC).** Track latency per plugin, compensate in the graph.

## Crate Dependencies to Start With

```toml
[dependencies]
cpal = "0.15"
midir = "0.10"
crossbeam = "0.8"
serde = { version = "1", features = ["derive"] }
bincode = "2"
hound = "3.5"
fundsp = "0.18"
symphonia = { version = "0.5", features = ["all"] }
egui = "0.28"          # or iced — your call
eframe = "0.28"        # if using egui
```

## Code Style

- Modular: one crate per major subsystem (`rustdaw-engine`, `rustdaw-mixer`, `rustdaw-sequencer`, `rustdaw-plugins`, `rustdaw-ui`)
- Workspace layout with `Cargo.toml` at root
- `#![forbid(unsafe_code)]` everywhere except plugin hosting FFI
- Tests for DSP math (compare against known-good outputs)
- Comments only where non-obvious

## Getting Started

```bash
cd C:\Users\user\RustDAW
cargo init --name rustdaw
# Then restructure into workspace
```

Start with Phase 1 step 1: get audio output working. Prove you can play a 440Hz sine wave through the speakers. Everything builds from there.

## Updating Progress

After completing any component, update the corresponding row in `README.md`:
- Change badge from `Not%20Started` to `In%20Progress` (yellow) or `Done` (green)
- Badge URLs:
  - `https://img.shields.io/badge/-Not%20Started-lightgrey`
  - `https://img.shields.io/badge/-In%20Progress-yellow`
  - `https://img.shields.io/badge/-Done-brightgreen`
  - `https://img.shields.io/badge/-Partial-orange`
- Add notes about implementation choices
