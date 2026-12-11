# Plugin Host — scanning, processing, CLAP, parameters, state, sandbox, GUI

Scope: the seven Plugin Host components in the RustDAW plan. The evidence is
from `reference-engine.dll` (MD5 `60a4e5191250b2f4dbaf33c1bc11ca7b`, preferred
base 0x400000). RVAs below are evidence labels. The Rust crate is
`crates/rustdaw-plugins`.

| Layer | Reference evidence | Rust module | Confidence |
|-------|--------------------|-------------|------------|
| VST3 scanning | `TPluginFormat` 40 B / 15 slots, `TPluginFormatVST3` 48 B, `TPluginFormatList` 96 B, `TPluginFileInfo` 120 B, `TPluginLocator` 56 B, `TPluginSearchPathList` 40 B; `LoadLibraryW` / `GetProcAddress` imports | `scan.rs` | format classes and loader imports confirmed; walk order candidate |
| VST3 processing | `TBaseAudioPlugin` 1960 B / 119 slots, `TVST3Plugin` 2432 B / 119 slots / 55 overrides, `TVSTPlugin` 2528 B / 121 slots, `TCLAPPlugin` 2504 B / 119 slots; `IComponent` 14 slots, `IAudioPluginStream` 5 slots | `process.rs` | shared base and ABI slot counts confirmed; slot roles candidate |
| CLAP support | `TCLAPPlugin` 2504 B / 119 slots / 32 overrides, `TCLAPPluginEditor` 128 B, `TCLAPPanel` 1432 B, `TCLAPPlugin.TEventList` 40 B, `TPluginFormatCLAP` 48 B; `clap_entry`; CLAP failure strings | `clap.rs` | classes and strings confirmed; id rules candidate |

The module imports `LoadLibraryA`, `LoadLibraryW`, `LoadLibraryExW`,
`GetProcAddress` and `FreeLibrary` from `kernel32.dll`, so it opens plugin
modules by path at run time. It also imports `CreateProcessW`,
`CreateFileMappingW`, `OpenFileMappingW` and `CreateEventW`; those belong to the
out-of-process bridge in section 6.

## 1. VST3 scanning

The format layer is a class per format, from unit `Plugin.Formats`:

| Class | Size | Slots | Parent | Unit |
|-------|------|-------|--------|------|
| `TPluginFormat` | 40 | 15 | `TObject` | `Plugin.Formats` |
| `TPluginFormatVST3` | 48 | 15 | `TPluginFormat` | `Plugin.Formats.VST3` |
| `TPluginFormatVST2` | 48 | 15 | `TPluginFormat` | `Plugin.Formats.VST` |
| `TPluginFormatCLAP` | 48 | 15 | `TPluginFormat` | `Plugin.Formats.CLAP` |
| `TPluginFormatGeneric` | 80 | 15 | `TPluginFormat` | `Plugin.Formats.Generic` |
| `TPluginFormatFL` | 40 | 15 | `TPluginFormat` | `Plugin.Formats.FL` |

The 15-slot vtable is the scan interface: one format object per format, with
the same call shape for every format. `TPluginFormatList` (96 B) is a
`TDictionary<Integer, TPluginFormat>`, so a format has a stable integer key.

The scan result and the preset list are records, not classes with virtuals:

- `TPluginFileInfo` is 120 B and `TPluginPresetInfo` is 64 B, both in unit
  `Plugin.Info`. The engine keeps them in
  `TObjectDictionary<Integer, TPluginFileInfo>`.
- `TPluginLocator` (56 B, one slot, unit `Plugin.Locate`) resolves one plugin
  from a path.
- `TPluginSearchPathList` (40 B) and `TPluginSearchPathSettings` (56 B) hold the
  roots; `TOldPluginSearchPathSettings` (56 B) keeps the registry form.
- `TNFOFile` (48 B, unit `Plugin.NFO`) caches a description file next to the
  module.
- `TVST3ModulePluginInfo` (unit `Vst3ModuleInfo`) is the VST3 module record.

The Rust model keeps the scan boundaries, not the Delphi memory image:

- `PluginKind` maps `vst3`, `clap` and `dll` extensions, ignoring case.
- `PluginInfo` holds `path`, `kind` and a display name from the file stem.
- `ScanOptions` sets the depth limit and the link policy.
- `scan_dir` walks one root; `scan_dirs` joins several roots and removes
  duplicate paths. Both sort by path.
- A `.vst3` directory is a bundle. The scan records it once and does not walk
  into it, because the inner module file also ends in `.vst3`.
- A missing root is `PluginError::NotFound`. A file error is
  `PluginError::Io`.

The scan order inside one directory follows the file system, then the whole
list is sorted, so the result is stable. The reference order is not observed;
that is candidate.

## 2. VST3 audio processing

The host has one plugin base and one subclass per format:

| Class | Size | Slots | Parent | Unit | Overrides |
|-------|------|-------|--------|------|-----------|
| `TBaseAudioPlugin` | 1960 | 119 | `TObject` | `AudioPlug` | 119 (base table) |
| `TVST3Plugin` | 2432 | 119 | `TBaseAudioPlugin` | `VST3Plug` | 55 |
| `TVSTPlugin` | 2528 | 121 | `TBaseAudioPlugin` | `VSTPlug` | 51 |
| `TCLAPPlugin` | 2504 | 119 | `TBaseAudioPlugin` | `CLAPPlug` | 32 |

The base class owns the 119-slot call shape. A format subclass replaces only
the slots it needs: VST3 replaces 55 of them, at indices 12, 25, 27, 30, 32-34,
36, 38, 39, 44-46, 53-55, 57-62, 65, 67, 68, 70, 72-75, 78-81, 83-87, 91, 92,
106-108, 110, 112 and 118. CLAP replaces 32, so the host can drive both through
the same base pointer. A separate adapter class would not be needed.

The VST3 side uses the published object model from `Vst3Base`:

| Interface | Slots | Parent | Unit |
|-----------|-------|--------|------|
| `FUnknown` | 3 | `TObject` | `Vst3Base` |
| `IPluginBase` | 5 | `FUnknown` | `Vst3Base` |
| `IComponent` | 14 | `IPluginBase` | `Vst3Base` |
| `IBStream` | 7 | `FUnknown` | `Vst3Base` |

Those counts match the VST3 C++ vtables (`FUnknown` 3, `IPluginBase` 5,
`IComponent` 14, `IBStream` 7), so the engine talks to the module through the
published VST3 ABI. `IAudioPluginStream` (5 slots, unit `AudioPlugIntf`) is the
host-side stream; `TGenericPluginStream` (24 B) implements it for the generic
format.

The Rust model keeps the call shape, not the 119 Delphi slots:

- `PluginProcessor` is one plugin: `process`, `latency`, `tail`, `reset`.
- `ProcessContext` carries rate, frames, start sample, transport state and
  tempo.
- `Chain` owns one scratch block per stage, so a block moves through the chain
  without a new allocation. A bypassed stage copies its input. An empty chain
  passes the input through. Latency and tail are sums.
- `set_active` models `IComponent::setActive`; an inactive chain returns
  `PluginError::NotActive`.
- Shape errors are `PluginError::ShapeMismatch`; a bad stage index is
  `PluginError::InvalidStage`.

Which base slot runs `process` is not named in the image, so the mapping is
candidate. The 55 VST3 overrides are counted from the vtable, which is
confirmed.

## 3. CLAP support

CLAP is a C ABI, not COM. A module exports `clap_entry`; the host reads the
version and the factory table from it. The engine imports
`kernel32.dll!GetProcAddress`, so the symbol is resolved at run time. The CLAP
classes are a second `TBaseAudioPlugin` subclass, not a separate path:

| Class | Size | Slots | Parent | Unit |
|-------|------|-------|--------|------|
| `TCLAPPlugin` | 2504 | 119 | `TBaseAudioPlugin` | `CLAPPlug` |
| `TCLAPPluginEditor` | 128 | 14 | `TBaseAudioPluginEditor` | `CLAPPlug` |
| `TCLAPPanel` | 1432 | 82 | `TWPControl` | `CLAPPlug` |
| `TCLAPPlugin.TEventList` | 40 | 0 | `TObject` | `CLAPPlug` |
| `TPluginFormatCLAP` | 48 | 15 | `TPluginFormat` | `Plugin.Formats.CLAP` |

`TCLAPPlugin` overrides 32 base slots: 25, 32-34, 38, 39, 44, 45, 53, 55,
58-62, 65, 70, 84, 106, 108, 110 and 118, plus the nine older indices. The
overrides are fewer than VST3's 55, so more of the base class is reused.

The failure strings name two stages: `CLAP plugin failed loading: ` and
`CLAP plugin failed init function: `. The role strings `CLAP (fx)` and
`CLAP (gen)` separate effects from generators. The event list class holds the
host's event queue for the plugin.

The Rust model covers the host side:

- `ClapEntry` keeps the ABI version; `check` requires the same major number.
- `ClapPluginInfo` holds id, name, vendor, version and features, and validates
  the id (1 to 64 bytes of ASCII letters, digits, `-`, `_`, `.`).
- `ClapRegistry` rejects a duplicate id, finds by id or name, and lists
  instruments.
- `ClapFeature` maps the role strings and keeps an unknown feature as
  `Other`.

The id charset is a host rule, not an observed reference rule, so it is
candidate. The class table, override indices and strings are confirmed.

## 7. Rust tests

`cargo test -p rustdaw-plugins` covers:

- extension mapping and kind properties;
- bundle, CLAP and VST2 discovery, with non-plugin files skipped;
- the depth limit and a missing root;
- duplicate roots and nameless paths;
- chain order, empty pass-through, bypass and its index check;
- block shape checks, context delivery, inactive refusal, latency/tail sums and
  reset;
- CLAP version compatibility, feature mapping, descriptor validation, duplicate
  ids and registry lookup.

## 8. Open questions

1. The 15 `TPluginFormat` slot roles. Slot 0 of the base class is `ret`
   (0x5015B0), a no-op default, so the scan entry is another slot.
2. The search-path order and whether the engine caches `TPluginFileInfo` by
   file hash or by index.
3. The VST3 module-info probe order (`TVST3ModulePluginInfo`).
