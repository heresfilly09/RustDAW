# Plugin Host — scanning, processing, CLAP, parameters, state, sandbox, GUI

Scope: the seven Plugin Host components in the RustDAW plan. The evidence is
from `reference-engine.dll` (MD5 `60a4e5191250b2f4dbaf33c1bc11ca7b`, preferred
base 0x400000). RVAs below are evidence labels. The Rust crate is
`crates/rustdaw-plugins`.

| Layer | Reference evidence | Rust module | Confidence |
|-------|--------------------|-------------|------------|
| VST3 scanning | `TPluginFormat` 40 B / 15 slots, `TPluginFormatVST3` 48 B, `TPluginFormatList` 96 B, `TPluginFileInfo` 120 B, `TPluginLocator` 56 B, `TPluginSearchPathList` 40 B; `LoadLibraryW` / `GetProcAddress` imports | `scan.rs` | format classes and loader imports confirmed; export probe implemented; walk order candidate |
| VST3 processing | `TBaseAudioPlugin` 1960 B / 119 slots, `TVST3Plugin` 2432 B / 119 slots / 47 overrides, `TVSTPlugin` 2528 B / 121 slots / 42, `TCLAPPlugin` 2504 B / 119 slots / 22; `IComponent` 14 slots, `IAudioPluginStream` 5 slots | `process.rs`, `vst3.rs` | shared base and ABI slot counts confirmed; real `IPluginFactory` / `IComponent` / `IAudioProcessor` calls implemented; slot roles candidate |
| CLAP support | `TCLAPPlugin` 2504 B / 119 slots / 22 overrides, `TCLAPPluginEditor` 128 B, `TCLAPPanel` 1432 B, `TCLAPPlugin.TEventList` 40 B, `TPluginFormatCLAP` 48 B; `clap_entry`; CLAP failure strings | `clap.rs` | classes and strings confirmed; id rules candidate |
| Parameter automation | `TVST3ParameterChanges` 32 B / 6 slots, `TVST3ParamValueQueue` 40 B / 7 slots, `TVST3ParamValue` record, `IComponentHandler` 7 slots, `IAudioPluginHost` 28 slots, `TVST3ParamMenuInfo` 312 B | `param.rs` | interface slots confirmed; ramp shape candidate |
| State save/restore | `TVST3BStream` 32 B / 7 slots (`IBStream`), read body 0x761CE0, `TExtractedPluginState` 64 B, `TVSTPresetFile` 2616 B, `TBStream` 56 B / 7 slots | `state.rs` | stream forwarding and interface confirmed; container layout is Rust's |
| Sandboxing | `IPC.Bridge`: `TBridge` 216 B / 8 slots, `TBridgeMessageShare` 120 B / 14 slots, `TBridgePingThread` 96 B, `TBridgeProcessingThread` 120 B; `CreateProcessW`, `CreateFileMappingW`, `CreateEventW` | `sandbox.rs` | classes and imports confirmed; message layout candidate |
| GUI hosting | `TBaseAudioPluginEditor` 88 B / 14 slots, `TVST3Editor` 136 B / 14 slots, `TCLAPPluginEditor` 128 B, `TVST3Panel` 1432 B / 82 slots; `IPlugView` 15 slots, `IPlugFrame` 4 slots, `TVST3EditorFrame` 32 B | `gui.rs` | editor classes confirmed; callback order follows the VST3 spec, candidate |
| Hosted instance | `TBaseAudioPlugin` keeps its editor, parameter list and state stream in one 1960 B object | `host.rs` | Rust composition; reference grouping confirmed |

The module imports `LoadLibraryA`, `LoadLibraryW`, `LoadLibraryExW`,
`GetProcAddress` and `FreeLibrary` from `kernel32.dll`, so it opens plugin
modules by path at run time. It also imports `CreateProcessW`,
`CreateFileMappingW`, `OpenFileMappingW` and `CreateEventW`; those belong to the
out-of-process bridge in section 6.

The Rust crate crosses the same boundary. `scan::probe_module` loads a module
and resolves its entry points; `Vst3Instance` in `vst3.rs` keeps the module
loaded and drives the VST3 objects. Section 9 lists the ABI subset.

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
- `scan_dir_cached` probes each new or changed module in
  `rustdaw-plugin-worker` and caches path, size, modification time and entry
  point in JSON. A bundle is fingerprinted by its inner module, so replacing
  that module forces a new probe. A matching file skips the probe; a changed
  file is probed again. A crashed probe is recorded as no entry point and
  does not stop the scan.
- A missing root is `PluginError::NotFound`. A file error is
  `PluginError::Io`.

The scan order inside one directory follows the file system, then the whole
list is sorted, so the result is stable. The reference order is not observed;
that is candidate.

The scan now opens each found file and probes its exports with `libloading`:
`GetPluginFactory` for VST3, `VSTPluginMain` for VST2 and the `clap_entry`
data symbol for CLAP. The result is an `Option<EntryPoint>` on `PluginInfo`.
A file that does not load, or that exports none of the three names, stays in
the list with `entry: None`, so one broken file does not stop a scan.

A VST3 bundle is resolved to its inner module before the load: the host looks
in `Contents/<arch>/` first, then in `Contents` and one level below it. The
bundle path stays the identity of the plugin; the inner file is only the
module.

The probe only reads the export table. It does not call the entry point; the
loader does that in section 9.

## 2. VST3 audio processing

The host has one plugin base and one subclass per format:

| Class | Size | Slots | Parent | Unit | Overrides |
|-------|------|-------|--------|------|-----------|
| `TBaseAudioPlugin` | 1960 | 119 | `TObject` | `AudioPlug` | 119 (base table) |
| `TVST3Plugin` | 2432 | 119 | `TBaseAudioPlugin` | `VST3Plug` | 47 |
| `TVSTPlugin` | 2528 | 121 | `TBaseAudioPlugin` | `VSTPlug` | 42 |
| `TCLAPPlugin` | 2504 | 119 | `TBaseAudioPlugin` | `CLAPPlug` | 22 |

The base class owns the 119-slot call shape. A format subclass replaces only
the slots it needs: VST3 replaces 47 of them, at indices 12, 25, 27, 30, 32-34,
36, 38, 39, 44-46, 53-55, 57-62, 65, 67, 68, 70, 72-75, 78-81, 83-87, 91, 92,
106-108, 110, 112 and 118. CLAP replaces 22, so the host can drive both through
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
  without a new allocation. A loaded `Vst3Instance` also sizes its two channel
  pointer lists at load and fills them in place, so a prepared block does not
  allocate. A bypassed stage copies its input. An empty chain passes the input
  through. Latency and tail are sums.
- `set_active` models `IComponent::setActive`; an inactive chain returns
  `PluginError::NotActive`.
- Shape errors are `PluginError::ShapeMismatch`; a bad stage index is
  `PluginError::InvalidStage`.

Which base slot runs `process` is not named in the image, so the mapping is
candidate. The 47 VST3 overrides and the 42 VST2 overrides are counted from
their vtables, which is confirmed.

The safe chain above and the real module share one trait. `Vst3Instance`
implements `PluginProcessor`, so `Chain::add` accepts a loaded module. The
vtable call path is in section 9.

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

`TCLAPPlugin` overrides 22 base slots: 25, 32, 33, 34, 38, 39, 44, 45, 53, 55,
58, 59, 60, 61, 62, 65, 70, 84, 106, 108, 110 and 118. The overrides are fewer
than VST3's 47, so more of the base class is reused.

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

## 4. Plugin parameter automation

Automation has two directions, and the reference implements both sides of the
VST3 contract:

| Direction | Reference class | Size | Slots | VST3 interface |
|-----------|-----------------|------|-------|----------------|
| host to plugin | `TVST3ParameterChanges` | 32 | 6 | `IParameterChanges` |
| host to plugin | `TVST3ParamValueQueue` | 40 | 7 | `IParamValueQueue` |
| plugin to host | `TVST3ComponentHandler` | 32 | 7 | `IComponentHandler` |
| plugin to host | `TVST3ComponentHandler2` | 32 | 7 | `IComponentHandler2` |
| plugin to host | `TVST3ComponentHandler3` | 40 | 4 | `IComponentHandler3` |
| plugin to host | `TVST3HostInstance` | 32 | 5 | `IHostApplication` |

The slot counts match the published vtables: `IParameterChanges` is 3
`FUnknown` slots plus `getParameterCount`, `getParameterData` and
`addParameterData`; `IParamValueQueue` adds `getParameterId`, `getPointCount`,
`getPoint` and `addPoint`; `IComponentHandler` adds `beginEdit`,
`performEdit`, `endEdit` and `restartComponent`. Parameters are passed as
normalized 0..1 values, and a queue belongs to one block, so every point has a
sample offset. `TVST3ParamValue` is held in a `TArray`.

Menu and display data are separate records: `TParamMenuInfo` (40 B),
`TVST3ParamMenuInfo` (312 B), `TPresonusParamMenuInfo` (304 B),
`TMenuItemList` (24 B) and `TVST3MenuItemList` (48 B). `IAudioPluginHost`
(28 slots, unit `AudioPlugIntf`) is the host side that receives edits.

The Rust model:

- `ParamInfo` keeps plain units and maps to and from normalized values, with a
  checked range and default.
- `ParamSet` refuses a duplicate id and normalizes by id.
- `ParamQueue` holds one block of points ordered by `(offset, id)`. A second
  point at the same offset and id replaces the first, and an offset outside the
  block is `PluginError::InvalidOffset`.
- `AutomationLane` holds absolute-sample points and ramps linearly between
  them; outside the points it holds the end value.

The linear ramp is the host's choice. The reference may hand the plugin a step
or a curve, so the ramp shape is candidate. The queue replacement rule follows
`addPoint`; the exact duplicate-offset behavior is candidate.

## 5. State save and restore

VST3 saves and loads a plugin through `IComponent::setState` and `getState`.
Both take an `IBStream` (7 slots: 3 `FUnknown` plus read, write, seek, tell).
The reference implements it in `TVST3BStream` (32 B, unit
`Plugin.Formats.VST3`). The `read` body at 0x761CE0 forwards the call:

```text
0x761CE0  mov rax, [rcx + 8]     ; inner stream object
0x761CF2  call [rax + 0x30]      ; its seventh vtable slot
0x761CF8  test rbx, rbx          ; out byte count
0x761CFD  mov [rbx], eax
0x761CFF  xor eax, eax           ; kResultOk
```

So the wrapper holds a second stream at `+8`, passes the buffer and the count
through, and reports the count to the caller. The same class covers both save
and load.

Other state classes:

| Class | Size | Slots | Unit | Role |
|-------|------|-------|------|------|
| `TExtractedPluginState` | 64 | 0 | `VSTPlug` | VST2 chunk holder |
| `TVSTPresetFile` | 2616 | 0 | `VstPresetFile` | preset file |
| `TBStream` | 56 | 7 | `VstPresetFile` | `IBStream` over a preset |
| `TPluginPresetInfo` | 64 | 0 | `Plugin.Info` | one preset record |
| `TPluginPresetList` | 88 | 0 | `Plugin.List` | preset list |

The Rust model:

- `ByteStream` is the `IBStream` shape: `write`, `read`, `seek` with start,
  current and end modes, and `tell`. A seek past the end is allowed; a gap is
  filled with zeros on the next write. A read at the end returns zero.
- `PluginState` is one opaque chunk with the format that wrote it.
- `StateEntry` names one chunk.
- `StateContainer` is one project chunk. Its layout is `RDPS`, a `u16`
  version, a `u32` count, then per entry the name, kind, data and a `u32`
  FNV-1a checksum. Decode checks the magic, version, lengths, UTF-8 name, kind
  code, checksum and trailing bytes. One chunk is limited to 1 MiB by default.

The reference container layout is not recovered, so the `RDPS` layout is this
project's format (candidate for the reference). The stream shape and the
forwarding body are confirmed.

## 6. Plugin sandboxing

A bridged plugin runs in a second process. The import table confirms the
mechanism: `kernel32.dll` provides `CreateProcessW`, `CreateFileMappingW`,
`OpenFileMappingW` and `CreateEventW`. Shared memory carries the data, and
named events wake the other side. Unit `IPC.Bridge` holds the classes:

| Class | Size | Slots | Role |
|-------|------|-------|------|
| `TBridge` | 216 | 8 | owner and dispatcher |
| `TBridgeShare` | 56 | 10 | one shared region |
| `TBridgeMessageShare` | 120 | 14 | message ring |
| `TBridgePingShare` | 120 | 14 | ping ring |
| `TBridgeDataShare` | 64 | 10 | bulk data |
| `TBridgeMessage` | 56 | 0 | message record |
| `TBridgeShareThread` | 88 | 5 | base thread (`TThread`) |
| `TBridgeReaderThread` | 96 | 5 | reader |
| `TBridgePingThread` | 96 | 5 | heartbeat |
| `TBridgeProcessingThread` | 120 | 5 | request worker |
| `TBridgeProcessingJob` | 32 | 0 | queued job |
| `TWaitingThreadInfo` | 64 | 0 | waiter record |

The three threads separate reading, processing and liveness. `TBridge` slot 0
at 0x893D40 is a dispatcher: it loads the callback at `[self + 0x18]`, keeps the
context at `[self + 0x20]`, and calls the callback with the context plus three
arguments. The message shape is fixed, so both sides agree on it. The unit
`ILBridgeIntf` keeps `TBridgeLoaderQueueItem`, the queue that loads a plugin
through the bridge. The strings `-wrapper` and `fruity wrapper` name the
wrapper process.

The Rust model keeps the policy and the lifecycle:

- `SandboxMode` is `InProcess` or `SharedMemory`; `SandboxPolicy` sets the
  heartbeat, the timeout and the restart limit.
- `BridgeMessage` has a kind, a request number and a payload length of at most
  1 MiB. A shutdown carries no payload.
- `BridgeChannel` is a fixed ring. A full ring drops the oldest message and
  counts the drop; a shared region cannot grow.
- `Sandbox` moves `Stopped -> Starting -> Running`. A late heartbeat gives
  `TimedOut`; `restart` counts up to the limit and then gives `Failed`.
- Every refusal is `PluginError::Sandbox`.

`async_host.rs` has the real-time child process path. `AsyncSandboxedVst3`
starts `rustdaw-plugin-worker host <path> <rate> <frames> <channels>`, then
returns while a worker thread loads the module and waits for `READY <latency>
<tail>`. The audio callback copies input into a free planar buffer, calls
`try_send` on a bounded queue, and copies a finished block if one waits. It
never reads or writes the child pipe. A free buffer or a full queue drops the
newest block and counts it. The bridge adds one block of latency, reported by
`latency()` so PDC can align it. A load has a 10 s bound. A block that does not
answer within the policy timeout (250 ms in the app) gets the child killed and
returns `PluginError::Sandbox`; the host continues. `--sandbox-effect` uses this
route. `SandboxedVst3` remains the synchronous reference used by the protocol
tests.

The message field layout is not recovered from the image; the kind, request and
payload fields are the host's contract, so they are candidate. The classes,
threads, imports and wrapper strings are confirmed.

## 7. Plugin GUI hosting

Every format has an editor subclass of one base, and every editor is attached
to a `TWPControl` panel:

| Class | Size | Slots | Parent | Unit |
|-------|------|-------|--------|------|
| `TBaseAudioPluginEditor` | 88 | 14 | `TObject` | `AudioPlug` |
| `TVST3Editor` | 136 | 14 | `TBaseAudioPluginEditor` | `VST3Plug` |
| `TCLAPPluginEditor` | 128 | 14 | `TBaseAudioPluginEditor` | `CLAPPlug` |
| `TVSTPluginEditor` | 104 | 14 | `TBaseAudioPluginEditor` | `VSTPlug` |
| `TGenericPluginEditor` | 104 | 14 | `TBaseAudioPluginEditor` | `GenericPlug` |
| `TVST3Panel` | 1432 | 82 | `TWPControl` | `VST3Plug` |
| `TCLAPPanel` | 1432 | 82 | `TWPControl` | `CLAPPlug` |

The 14-slot editor shape is shared, so the host opens and closes a window the
same way for every format. `TVST3Editor` replaces slots 0-4, 6, 7, 9, 10 and
13; the other editors replace a similar prefix.

VST3 uses `IPlugView` (15 slots) and `IPlugFrame` (4 slots):

| Class | Size | Slots | Interface |
|-------|------|-------|-----------|
| `TVST3EditorFrame` | 32 | 4 | `IPlugFrame` |
| `TVST3AttributeList` | 32 | 11 | `IAttributeList` |

The host side of the flow follows the published VST3 order: check
`isPlatformTypeSupported` for `HWND`, call `attached` with the parent handle,
read `getSize`, call `onSize` on a resize, set the frame with `setFrame`, and
call `removed` on close. The reference runs on Windows, so `HWND` is the
platform string. Attribute lists carry the view attributes.

The Rust model:

- `EditorSize` limits each side to 1..8192 pixels.
- `EditorState` is `Closed`, `Attached` or `Focused`.
- `EditorHost` receives `editor_opened`, `editor_resized`, `editor_focus` and
  `editor_closed`.
- `PluginEditor` attaches to a non-zero parent handle, refuses a second attach,
  resizes only when open and resizable, focuses only when open, and applies a
  content scale of 0.5 to 4.0 by scaling the current size.
- Refusals are `PluginError::Editor`.
- `PluginView` wraps a real `IPlugView`: it checks `isPlatformTypeSupported`,
  calls `attached` with the parent `HWND`, reads `getSize`, forwards `onSize`
  and `onFocus`, gives the view an `IPlugFrame`, and calls `removed` before it
  releases the view.
- `Vst3EditorWindow` creates the native parent window, attaches the vendor
  view to it, sizes the client area to the preferred size and runs the Win32
  message loop. The plugin creates its own child window and draws its own
  controls.

The class shapes and slot counts are confirmed. The exact slot roles are not
named in the image; the callback order is the VST3 specification, so it is
candidate.

## 8. Hosted plugin

`host.rs` joins the layers into one object. `HostedPlugin` owns the scan
result, one `PluginProcessor` and the editor. The reference keeps the same set
on `TBaseAudioPlugin`: the editor subclass, the parameter list and the state
stream are fields of the one plugin object, not of separate owners.

- `process` and `latency` forward to the processor.
- `save` asks the processor for its bytes and stamps the plugin format.
  `load` refuses a chunk from another format.
- `open_editor` creates one editor from the plugin name and refuses a second
  attach; `close_editor` needs an open editor.

The processor trait has default state methods. A plugin without state saves an
empty chunk and accepts only an empty load. A real module replaces both. A
`HostedPlugin` can now hold a `Vst3Instance`, but the state methods are still
the trait default: the component's `getState` and `setState` are not wired yet
(section 11).

## 9. Real module loading

`vst3.rs` holds every vtable call. `scan.rs::probe_module` has one small
unsafe block for the export table; the rest of the crate is safe. It opens a
module with `libloading` (which
calls `LoadLibraryW` and `GetProcAddress` on Windows) and drives the published
VST3 ABI. The layouts and interface ids come from the VST3 SDK headers
`ivstcomponent.h`, `ivstaudioprocessor.h`, `ivsthostapplication.h` and
`ipluginbase.h`. Windows uses COM GUID byte order for the interface ids; the
other platforms use the big-endian TUID order. Surge XT rejects the wrong order
with `kNoInterface`, so `real_vst3` covers the real module.

The load order:

1. `GetPluginFactory()` returns `IPluginFactory`.
2. `countClasses` and `getClassInfo` walk the class table. The host keeps the
   entry whose category starts with `Audio Module Class`.
3. `createInstance(cid, IID_IComponent)` returns the component.
4. `IComponent::initialize` receives a minimal `IHostApplication` named
   `RustDAW`.
5. `queryInterface(IID_IAudioProcessor)` returns the audio processor.
6. The host uses the main audio bus in each direction, deactivates auxiliary
   buses such as Surge's sidechain, checks `canProcessSampleSize(kSample32)`,
   reads the input arrangement, then calls `setBusArrangements`,
   `setupProcessing`, `setActive(true)` and `setProcessing(true)`.

`process_block` builds one `ProcessData` with one `AudioBusBuffers` per
component bus in each direction. Bus 0 holds one pointer per channel; the
auxiliary buses carry zero channels and a silence flag. The block is planar
f32. The sample rate must match the prepared rate. `prepare` stops the
component, changes the rate or block size and starts it again.

The field order of `ProcessData` is the ABI, not the constructor call list:
`processMode`, `symbolicSampleSize`, `numSamples`, `numInputs`, `numOutputs`,
then `inputs`, `outputs`, the two parameter-change pointers, the two event
pointers and `processContext`. The Rust struct matches that order.

The wrappers in `vst3.rs` own one reference each and call `release` on drop.
`Vst3Instance` declares the processor, component, factory and library in that
order, so the module unloads last. Every pointer comes from one module call
and is checked for null. A successful `initialize` sets a flag on the
component, so its drop calls `terminate` exactly once, including when a later
load step fails. The input and output arrangements must have the same channel
count; the host rejects a mismatch with a message that names both counts.

`ProcessData` and its neighbors have compile-time size asserts (80, 24, 24 and
116 bytes), so a field change fails the build instead of drifting from the
SDK.

Limits: no edit controller, no parameter changes, no process context, no
`getState` or `setState`, and only the main bus pair is driven; auxiliary
buses are deactivated. A module that needs a controller before `setActive` can
fail. CLAP modules are probed only; CLAP
processing still belongs to the model in section 3. The error is
`PluginError::Ffi` or `PluginError::Module`, with the failing call and result
code where the call returns one.

Tests use a mock module built by `build.rs` from
`tests/fixture/mock_plugin.rs`. It is a real DLL with a factory, a component
and a stereo gain processor, so the tests exercise the ABI and not a Rust
trait. On Windows, `real_vst3` also loads Surge XT Effects from the standard
VST3 folder and fails when the module is missing; it checks a non-silent
stereo block through the main bus with the sidechain deactivated.

## 10. Rust tests

`cargo test -p rustdaw-plugins` covers:

- extension mapping and kind properties;
- bundle, CLAP and VST2 discovery, with non-plugin files skipped;
- the depth limit and a missing root;
- duplicate roots and nameless paths;
- chain order, empty pass-through, bypass and its index check;
- block shape checks, context delivery, inactive refusal, latency/tail sums and
  reset;
- CLAP version compatibility, feature mapping, descriptor validation, duplicate
  ids and registry lookup;
- normalized parameter ranges, range checks, unique ids and defaults;
- queue order, replacement, block bounds and lane ramps;
- stream read, write, seek and the zero gap;
- state round-trip, replacement, size limit, bad magic/version, truncation,
  checksum and trailing bytes;
- sandbox lifecycle, heartbeat timeout, restart limit and out-of-order calls;
- message validation, ring overflow and refusal without a drop;
- editor attach, detach, double attach and a zero handle;
- resize and focus guards, content scale changes and size limits;
- hosted instance processing, save and load, a format mismatch, editor open
  and close;
- non-finite parameter, queue and lane values;
- probing a real module for all three entry points;
- a scan that marks a real module as a VST3 plugin;
- loading the mock module, two-channel gain flow, latency, shape refusal and
  `prepare`;
- a chain that runs a loaded module;
- a steady block through a loaded module with no allocation;
- `real_vst3` loading Surge XT Effects from the standard Windows VST3 folder,
  processing one non-silent stereo buffer with the sidechain deactivated; a
  missing Surge install fails the test.

## 11. Open questions

1. The 15 `TPluginFormat` slot roles. Slot 0 of the base class is `ret`
   (0x5015B0), a no-op default, so the scan entry is another slot.
2. The search-path order and whether the engine caches `TPluginFileInfo` by
   file hash or by index.
3. The VST3 module-info probe order (`TVST3ModulePluginInfo`).
4. The edit controller path: `getControllerClassId`, `IEditController` and
   `IConnectionPoint`. The crate does not create a controller yet.
5. Parameter automation over the ABI: `IParameterChanges`, `IParamValueQueue`
   and `IComponentHandler`. The `param.rs` model is not wired to a module.
6. The process context: tempo, transport state and sample position. The host
   passes a null `processContext`.
7. Auxiliary bus layouts and side-chain routing. The host drives bus 0 and
deactivates the remaining input and output buses.
8. Module state over `IBStream`. `getState` and `setState` are not called.
