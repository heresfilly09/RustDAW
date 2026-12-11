# Plugin Host — scanning, processing, CLAP, parameters, state, sandbox, GUI

Scope: the seven Plugin Host components in the RustDAW plan. The evidence is
from `reference-engine.dll` (MD5 `60a4e5191250b2f4dbaf33c1bc11ca7b`, preferred
base 0x400000). RVAs below are evidence labels. The Rust crate is
`crates/rustdaw-plugins`.

| Layer | Reference evidence | Rust module | Confidence |
|-------|--------------------|-------------|------------|
| VST3 scanning | `TPluginFormat` 40 B / 15 slots, `TPluginFormatVST3` 48 B, `TPluginFormatList` 96 B, `TPluginFileInfo` 120 B, `TPluginLocator` 56 B, `TPluginSearchPathList` 40 B; `LoadLibraryW` / `GetProcAddress` imports | `scan.rs` | format classes and loader imports confirmed; walk order candidate |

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

## 7. Rust tests

`cargo test -p rustdaw-plugins` covers:

- extension mapping and kind properties;
- bundle, CLAP and VST2 discovery, with non-plugin files skipped;
- the depth limit and a missing root;
- duplicate roots and nameless paths.

## 8. Open questions

1. The 15 `TPluginFormat` slot roles. Slot 0 of the base class is `ret`
   (0x5015B0), a no-op default, so the scan entry is another slot.
2. The search-path order and whether the engine caches `TPluginFileInfo` by
   file hash or by index.
3. The VST3 module-info probe order (`TVST3ModulePluginInfo`).
