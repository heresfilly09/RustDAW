# RustDAW — FreeCODE Development Brief

## What This Is

You are building a **digital audio workstation (DAW) in Rust** — a feature-complete reproduction of an existing commercial pattern-based DAW. This is a reverse-engineering-driven project: you will use RE tools (borer, REA, craft-anything) to analyze the reference binary's architecture, algorithms, data structures, signal flow, keyboard shortcuts, UI layout, plugin implementations, and specialized tools — then reproduce each one faithfully in Rust.

The goal is **functional parity**, not "inspired by." If the reference has a specific mixer routing quirk, an automation curve interpolation method, a particular way it handles PDC, or a sound engine behavior producers rely on — RE it and copy it.

The repo is at `C:\Users\user\RustDAW`. The README.md has the full component breakdown and progress tables. Update badge status as you complete components.

## RE-First Workflow

For every component:

1. **RE the reference binary** — use borer/REA to decompile the relevant subsystem. Map data structures, signal flow, algorithms, edge cases.
2. **Document findings** — write a brief in `docs/re-notes/<component>.md` capturing what you found: struct layouts, function signatures, algorithm pseudocode, magic numbers, quirks.
3. **Implement in Rust** — reproduce the behavior faithfully. Same algorithm, same edge-case handling, same user-facing behavior.
4. **Verify** — test that your implementation matches the reference's behavior for the same inputs.

The reference binary to analyze: `FLEngine_x64.dll` and related binaries in the installation directory. Use `reverse-engineer-anything` skill, borer `load_binary`, REA `open_binary`, and craft-anything for investigation tracking.

## What To RE And Copy

**Everything.** Specifically:

- **Sound engine** — exact signal processing pipeline, sample-accurate timing, buffer handling
- **Mixer architecture** — routing matrix, insert/send topology, how channels interconnect, PDC algorithm
- **Sequencer** — pattern data model, tick resolution, swing implementation, note priority/stealing
- **Automation** — curve types, interpolation math, per-parameter automation behavior
- **Built-in plugins** — RE each built-in instrument and effect. Copy the DSP algorithms: oscillator implementations, filter topologies, reverb algorithms, compressor characteristics
- **Specialized tools** — audio editor, vocoder, visualization tools, any unique utility
- **UI layout and workflow** — exact panel arrangement, keyboard shortcuts, mouse interactions, context menus
- **Project file format** — RE the save format, implement read/write for it (custom format, but matching the structure)
- **Keyboard shortcuts** — every shortcut, same defaults
- **Sound engine quirks** — any non-obvious behavior that producers rely on (slight timing offsets, specific gain staging, etc.)

## Priority Order

### Phase 1: Audio Foundation + RE Triage
1. **RE triage** — load reference binary, map all major subsystems, identify function boundaries and data structures
2. **Audio device output** — use `cpal`, match the reference's audio device handling
3. **Audio graph** — RE the reference's processing graph, reproduce the node architecture and routing
4. **Buffer management** — match the reference's buffer strategy

### Phase 2: Sequencer (RE-Driven)
5. **RE the pattern/sequencer system** — data structures, tick resolution, timing model
6. **MIDI note model** — reproduce exact data layout
7. **Pattern sequencer** — same behavior: pattern triggering, instrument assignment, swing
8. **Transport** — play/stop/record, tempo, time signature, loop — match reference behavior

### Phase 3: Mixer (RE-Driven)
9. **RE the mixer** — routing topology, signal flow, insert/send architecture
10. **Channel strips** — gain, pan, mute, solo — match reference's gain staging
11. **Insert/send/routing** — reproduce the routing matrix exactly
12. **Master bus + metering** — same metering ballistics (peak, RMS, LUFS)

### Phase 4: Plugin Hosting (RE-Driven)
13. **RE the plugin bridge** — how the reference loads, communicates with, and sandboxes plugins
14. **VST3 hosting** — reproduce the loading and processing pipeline
15. **CLAP support** — add modern plugin format
16. **Plugin GUI embedding** — match the reference's editor window hosting

### Phase 5: Built-in Instruments & FX (RE-Driven)
17. **RE each built-in instrument** — oscillator math, filter implementations, modulation routing
18. **Subtractive synth** — reproduce the reference's main synth
19. **Sampler** — multi-layer, same interpolation and pitch-shifting
20. **Drum machine** — pad mapping, per-pad FX chain
21. **FM synth** — operator topology, algorithm selection
22. **RE each built-in effect** — EQ curves, compressor knee/attack/release, reverb algorithm, delay topology
23. **Reproduce all built-in FX** — matching sonic characteristics

### Phase 6: Specialized Tools (RE-Driven)
24. **RE the audio editor** — waveform editing, spectral view, processing tools
25. **RE the vocoder** — carrier/modulator routing, band implementation
26. **RE visualization tools** — spectrum analyzer, oscilloscope, etc.
27. **Reproduce each tool**

### Phase 7: UI (RE-Driven)
28. **RE the UI layout** — exact panel positions, sizing, dock behavior
29. **Window framework** — `egui`/`iced`/raw `wgpu`, matching the layout
30. **Mixer view** — same visual layout, knob/fader behavior
31. **Piano roll** — same editing tools, mouse behaviors, snap modes
32. **Playlist** — same clip handling, automation lanes
33. **Step sequencer** — same grid, same workflow
34. **Keyboard shortcuts** — every default shortcut mapped identically
35. **Theming** — match the default skin/theme

### Phase 8: I/O
36. **Project save/load** — custom format, full state serialization
37. **Audio export** — offline render, WAV/FLAC/MP3
38. **MIDI import/export**

## Architecture Decisions

- **Real-time thread is sacred.** No allocations, no locks, no I/O on the audio thread. Lock-free channels (`crossbeam`) for UI↔audio.
- **Audio graph is a DAG.** Match the reference's graph topology and processing order.
- **Pattern-based workflow.** Core paradigm: patterns on a playlist timeline.
- **Plugin delay compensation (PDC).** RE the reference's PDC algorithm and reproduce it.
- **RE notes are first-class.** Every subsystem gets a `docs/re-notes/` file documenting what was found before coding starts.

## Crate Dependencies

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
egui = "0.28"
eframe = "0.28"
```

## Code Style

- One crate per subsystem (workspace already scaffolded)
- `#![forbid(unsafe_code)]` except plugin hosting FFI
- RE notes in `docs/re-notes/` before implementation
- Tests comparing output against reference behavior
- Comments only where non-obvious

## Updating Progress

After completing any component, update the corresponding row in `README.md`:
- `https://img.shields.io/badge/-Not%20Started-lightgrey`
- `https://img.shields.io/badge/-In%20Progress-yellow`
- `https://img.shields.io/badge/-Done-brightgreen`
- `https://img.shields.io/badge/-Partial-orange`
