# FL Studio stock samples and plugins

Date: 2026-12-13. Scope: inspect the installed FL Studio content, decide what
RustDAW can lawfully host, and document the free-sample substitute used by the
147 BPM E-minor beat.

> The repository already has `12-audio-device.md`. This file keeps the
> requested `12-fl-stock-plugins.md` name; the duplicate prefix is for the
> task, not a new numbering scheme.

## Licensing boundary

The installed FL Studio factory samples, presets and native generators are
proprietary Image-Line content. They are licensed for use inside FL Studio,
not for copying into another product's sample library or for redistribution.
Reverse-engineering the native DLLs and shipping Rust clones that load FL's
preset files would make a derivative of those modules.

This task therefore does **not** copy FL factory samples or presets, does
**not** disassemble the native generators, and does **not** ship FL clones.
The inspection below is read-only and records paths and formats. The beat uses
free, royalty-free samples instead.

## Installed content

FL Studio 2026 is installed at
`C:\Program Files\Image-Line\FL Studio 2026`.

Factory content:

- `Data\Patches` is about 675 MB.
- `Data\Patches\Packs\Drums` has `Cymbals`, `Hats`, `Kicks`, `Kits`,
  `Percussion`, `SFX`, `Snares` and `Toms`. There is also a separate
  `Drums (ModeAudio)` pack.
- `Data\Patches\Channel presets`, `Plugin presets` and `Plugin database`
  hold the native channel and plugin presets.
- The 808, kick, snare, hat and percussion WAVs in those folders were not
  copied.

Native generators:

- `Plugins\Fruity\Generators\{3x Osc, FLEX, Sakura, Sytrus}` each contain an
  `*_x64.dll`, a `Plugin.nfo` and supporting data. These are FL-native modules
  loaded by FL's engine, not VST3 bundles.
- A search for `*.vst3` under the FL install returned nothing.
- `3x Osc`, `FLEX`, `Sakura` and `Sytrus` are not exposed as Image-Line VST3
  plugins in this installation.

Standard VST3 folder:

- `C:\Program Files\Common Files\VST3` contains only
  `Surge Synth Team\Surge XT.vst3` and `Surge XT Effects.vst3`.
- RustDAW's scanner root is that standard folder
  (`rustdaw-plugins::scan::default_vst3_root`). Surge XT is therefore already
  discoverable; there is no Image-Line VST3 to register.
- Do not copy FL's native `*_x64.dll` files into the VST3 folder. They are not
  VST3 modules, the scanner will reject them, and the licence does not allow
  that redistribution.

## Architecture, from public documentation

These points come from Image-Line's public manuals. They are not the result of
disassembly and they do not reproduce code or resources.

- **3x Osc**: three oscillators, each with waveform, phase, detune, pan and
  volume, plus a shared envelope and filter section. It is a compact
  subtractive source.
- **Sytrus**: six operators with FM and RM routing, a modulation matrix,
  multi-stage envelopes, filters and effects. It is a modular FM/RM synth.
- **FLEX**: a preset-based engine that plays Image-Line pack content. The
  factory packs are part of the licensed installation.
- **Sakura**: a physical-modelling string instrument with plucked and bowed
  excitations.

## What RustDAW can host

- Standard VST3 modules from the common folder. The Plugins page scans that
  folder; a licensed third-party VST3 installed there appears in the browser.
- The built-in instruments: drums, 808, FM pluck, subtractive synth and pad.
- It does **not** host FL-native generators. Loading them would need FL's
  engine and a licence-compatible host agreement, not a copied DLL.

To use a commercial or free VST3 that you own, install its VST3 build into the
standard folder, then rescan on the Plugins page. RustDAW does not need the
FL installation for that.

## Free sample substitute

The v2 beat uses free samples stored outside the repository in
`C:\Users\user\RustDAW\samples`:

- CRATE Trap Essentials Vol. 1: 808s, kicks, snares, clap, hats and percs.
  Licence: free for commercial and non-commercial music, no redistribution.
  `https://crate.hiphop/license/`
- MusicRadar 300 Free Trap Samples: kicks, snares, claps, hats, percs, synth
  loops and rave stabs. Free for music use; the samples may not be
  redistributed as a sample pack.
  `https://cdn.mos.musicradar.com/audio/samples/musicradar-trap-samples.zip`
- `tools/prepare_trap_samples.py` tunes the CRATE `808-c.wav` (C1, 32.703 Hz)
  to E, C, G and D, makes the four pitch slides and transposes the darkest
  MusicRadar rave stab to the chord roots. The derivatives are 48 kHz,
  16-bit WAV.

The exact file list and licence notes live in
`C:\Users\user\RustDAW\samples\SOURCES.md`. The samples are not committed and
are not covered by the repository's MIT licence.

## The resulting beat

`projects/osamason-beat-v2.json` is the 147 BPM, 8-bar E-minor arrangement:

- 9 tracks: 808, Kick, Snare, Clap, Hats, Percs, Pluck, Pad, Stab.
- Real 808 one-shots on every bar, with four E→C, C→G, G→D and D→E slides.
- 122 hat clips: straight eighths, sixteenths and 12-hit rolls with clip-gain
  velocity changes.
- Real snare and clap on beats 2 and 4 of every bar.
- A built-in FM pluck melody in E natural minor, a sustained pad, and a real
  sampled stab layer on each bar.
- Export: `C:\Users\user\RustDAW\exports\osamason-beat-v2.wav`.

`crates/rustdaw-project/tests/osamason_v2_project.rs` checks the committed
arrangement without decoding the external samples.
