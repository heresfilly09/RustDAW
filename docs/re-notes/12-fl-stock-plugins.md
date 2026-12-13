# FL Studio stock samples and plugins

Date: 2026-12-13. Scope: inspect the installed FL Studio content, decide what
RustDAW can lawfully host, and document the local samples used by the 147 BPM
E-minor beat.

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
the user's local sample library instead.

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

## Sample library

The v2 beat uses the local library outside the repository in
`C:\Users\user\RustDAW\samples`. The CRATE and MusicRadar provenance and
licence notes remain in `C:\Users\user\RustDAW\samples\SOURCES.md`:

- CRATE Trap Essentials Vol. 1 supplied `808s/808-c.wav`,
  `808s/808-c-slide.wav` and `hihats/hat-closed.wav`. Licence: free for music,
  no redistribution. `https://crate.hiphop/license/`
- MusicRadar 300 Free Trap Samples supplied
  `percs/musicradar-Rimshot_01.wav`. Free for music use; no redistribution as
  a sample pack.
  `https://cdn.mos.musicradar.com/audio/samples/musicradar-trap-samples.zip`
- `tools/prepare_trap_samples.py` tunes the CRATE `808-c.wav` (C1, 32.703 Hz)
  to E, C and G. The v2 beat uses `808s/tuned-808-{e,c,g}.wav` (0.62 s,
  48 kHz, 16-bit) and the CRATE `808-c-slide.wav` directly.
- The expanded library also contains the kick, snare, clap and open hat used
  here: `kicks/808 Kick.wav`, `snares/Smigen Snare 1.wav`,
  `claps/Grv Snareclap 16.wav` and `hihats/808 OH.wav`. These newer one-shots
  came with the local library; `SOURCES.md` does not record their provenance.

`SOURCES.md` covers the CRATE and MusicRadar files, not the newer one-shots.
The samples are not committed and are not covered by the repository's MIT
licence. Do not redistribute them.

## The resulting beat

`projects/osamason-beat-v2.json` is the 147 BPM, 8-bar E-minor arrangement:

- 7 tracks: 808, Kick, Snare, Clap, Hats, Percs and Pluck. Each drum track
  stores a `SampleKit`; project open and offline export build a DrumMachine
  from its pad paths. The Pluck uses the built-in dark FM preset.
- The 808 and kick share 15 hits: beat 1 and the last 16th of beat 2 on every
  full bar, plus a third hit on beat 4 of bars 4, 6 and 8. Those third hits use
  the CRATE C slide and choke the ringing 808. The roots are E (bars 3-4), C
  (bars 5-6) and G (bars 7-8).
- 144 hat notes: 16ths with four velocity levels, two soft intro bars, an open
  hat on the last 16th of bars 3, 5 and 7, and a 12-hit 32nd-note triplet fill
  on the last beat of bars 4 and 8.
- The hardest snare and clap by measured RMS/peak are layered on beats 2 and 4
  from bar 3. The rim accents the offbeats.
- The FM pluck plays a descending D5-B4-G4-E4 figure in E minor. Bars 1-2 are
  melody and hats only; bars 3-8 add the full beat.
- Export: `C:\Users\user\RustDAW\exports\osamason-beat-v2.wav`.

`crates/rustdaw-project/tests/osamason_v2_project.rs` checks the 7 tracks,
kit file names, note counts, intro/full split, 808/kick alignment and the bar 4
and 8 fills without decoding the external samples. A generated-WAV test
renders all eight bars with sample kits, and an ignored test renders the same
arrangement from the local library.
