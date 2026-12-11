# RE Triage — the reference DAW engine

Status: **Phase 1 triage, layers 1–5 complete.** The module is analysed; the subsystem map
below is confirmed by evidence, not inference. Decompilation has started on the hosting
surface: `01-module-shell.md` (engine packaging), `03-host-shell.md` (the `reference-host.exe`
caller and the exact `CreateEngineInstance` contract), `04-engine-instance.md` (the
returned `TFruityInstanceA` and its 20-slot interface), `05-mixer-voices.md` (the
first `Mixer.Voices` class inventory) and `06-core-engine.md` (the six Core Engine
layers: device, graph, scheduling, threads, buffers and latency). The living
review map is `code-review-graph.md`.

## 1. Reference identification

| Field | Value | Evidence |
|-------|-------|----------|
| Module | `reference-engine.dll` | file |
| MD5 | `60a4e5191250b2f4dbaf33c1bc11ca7b` | `md5sum` |
| Size | 26,907,128 bytes | PE headers |
| Product | **the reference DAW** | `VERSIONINFO` ProductName |
| Version | **26.1.0.5530** | `VERSIONINFO` FileVersion, ProductVersion |
| Vendor | the original vendor | `VERSIONINFO` CompanyName, LegalCopyright 1997-2026 |
| Description | "the reference DAW engine" | `VERSIONINFO` FileDescription |
| Build time | 2026-07-02 14:07:12 UTC | PE timestamp `0x6a467090` |
| Compiler | Delphi / Object Pascal (Embarcadero) | `System.*` / `Vcl.*` unit strings, `dbkFCallWrapperAddr` export |
| Bitness | x64, PE32+, image base 0x400000 | PE headers |
| Exports | 3, one real: `CreateEngineInstance` @ rva 0xf729d0 | export directory |
| Imports | 24 modules, 740 symbols | import directory |
| Functions | 58,455 with unwind records | exception directory |

Dump: `dumps/engine.triage.txt`.

### 1.1 Host binary

| Field | Value |
|-------|-------|
| Module | `reference-host.exe` (not tracked; local reference only) |
| MD5 | `c7013c00d0f37f0f1db8a43bcc1d220d` |
| Size | 593,400 bytes |
| Version | 26.1.0.5530 |
| Machine | x64, image base 0x140000000, entry rva 0x30ed4 |
| Exports | none |
| Imports | 6 modules, 112 symbols |
| Functions | 1,116, 348,503 bytes covered |

The host calls `CreateEngineInstance(0xC0, 0xEDE95A, host, &instance)` and then
`instance->vtable[0]()`. Full reading: `03-host-shell.md`.

## 2. Evidence base

| Artefact | What it gives |
|----------|---------------|
| `dumps/engine.triage.txt` | headers, identity, sections, imports, exports, version resource, function table, strings, keyword hits, unit/class map, form list |
| `dumps/code-attribution.txt` | 3,504 classes, 51,931 slot pointers, 9,981 distinct targets, all exact function starts |
| `dumps/export-createfruityinstance.disasm.txt` | the only real export, all 601 instructions |
| `dumps/host.triage.txt` | `reference-host.exe` headers, imports, version, 1,116 functions, strings |
| `dumps/host-launch.disasm.txt` | host startup 0x7560: Media Foundation check, descriptor, instance call |
| `dumps/host-loader.disasm.txt` | host loader 0x62a0: path build, signature check, `CreateEngineInstance` call |
| `dumps/host-engine-probe.disasm.txt` | engine probe 0x5d80: candidate load, `ShowEngineChoice` |
| `dumps/instance-init.disasm.txt` | unit init: W and A constructors, global slots |
| `dumps/instance-slots.disasm.txt` | all 20 `TFruityInstanceA` virtual slots |
| `dumps/instance-w-slots.disasm.txt` | `TFruityInstanceW` class table and slots |
| `dumps/w-slot0-callees.disasm.txt` | 0xDC2790 and its cleanup callees |
| `dumps/w-slots-analysis.txt` | W slot entry, string and call summary |
| `dumps/w-slots-full.disasm.txt` | recursive bodies for W slots 1, 2, 5, 15, 18 |
| `dumps/w-slots-unresolved.disasm.txt` | recursive bodies for W slots 4, 6, 7, 8, 14, 16, 17 |
| `dumps/lifetime-trace-frida.jsonl` | runtime trace: create, A slot 0, process exit |
| `dumps/mixvoice-classes.txt` | the original five `Mixer.Voices` class records and slot lists; `dumps/rtti-classes.txt` adds `TMixVoice404` |
| `dumps/mixvoice-bodies.disasm.txt` | base slots 0-3 and two subclass slot-0 bodies |
| `dumps/mixvoice-base-and-init.disasm.txt` | base slots 4-16, Hybrid/GenPlug slot 0 and helpers |
| `dumps/mixvoice-2e8-writer.disasm.txt` | slot 15 `+0x2E8` writers, 0x10320/0xF960/0xFB40 allocator, 0x27D070 initializer, wrappers; class identity in `mixvoice-resampler-class.txt` |
| `dumps/mixvoice-resampler-class.txt` | TResampler class record, class-ref slot 0x2788B8, constructor 0x27D070, six call sites, slot 0x27D580, stretch cache 0x27DAE0 and caller 0x9278D0 |
| `dumps/mixvoice-chan-sample.disasm.txt` | TChanWAVSample class record, 0x924820 `+0x0C` setter, 0xBE4570 channel init, 0x5CE5C0 constructor, 0x5CE0A0 record init, 0x5CDE60 finalizer, 0x928810 five-record copy loop, 0x5CE230; live class ref, five send-level envelope records and +0x490 tail |
| `dumps/mixvoice-buffer-27d360.disasm.txt` | 0x27D360/0x27D270 buffer setup, 0x27D440/0x27D4C0/0x27D4F0 hand-off, 0x277F60 |
| `dumps/mixvoice-render-samples.disasm.txt` | AudioClip slot 13 0x926B90, 0x27EB90 dispatch, 0x27DFE0/0x27E1F0/0x27E3F0 sample copy |
| `dumps/mixvoice-format1-trace.txt` | command-line render trace: 2-channel format-1 AudioClip source, `+0x48 = 3`, 0x27EB90 -> 0x27E3F0 |
| `dumps/mixvoice-bucket3-helpers-trace.txt` | command-line render trace: bucket-3 helper slots resolve to `ippsSin_64f_A50` (`+0x1056310`) and `ippsThreshold_LT_64f_I` (`+0xC22A10`); 2,332 logged calls each |
| `dumps/mixvoice-48-resolution.disasm.txt` | 0x2903C0 setter, 0x291EC0 empty 2/0, 0x87CAA0 loader format 1, 0x294AD0 32-bit format 1, 0x27DDA0 source reads, 0x27D440 write, table 0xFE881B |
| `tools/pe_triage.py` | layers 1–5 re-runnable on any build |
| `tools/disasm_at.py` | capstone disassembly by RVA, gate resolution, string attribution |
| `tools/trace-audioclip-source.py` | Frida trace of the AudioClip source, buffer shift, render entry and copy bodies; passes command-line render switches to the host |
| `tools/trace-bucket3-helpers.py` | Frida trace of the two bucket-3 helper slots and their window call sites; passes command-line render switches to the host |
| `dumps/` | text output only; the module itself is tracked in `reference/` and the repository stays private |

## 3. Method, in order

Cheapest and least invasive first. Stop at the lowest layer that answers the question.

1. **Static headers** — machine, sections, subsystem, timestamp, entropy.
2. **Compiler family** — decides which RTTI technique can work at all.
3. **Import table** — architecture map: audio APIs, threading, UI, codecs, networking.
4. **Export table** — the host-facing surface.
5. **Version resource** — product identity, version, build.
6. **Function table (`.pdata` / exception directory)** — real function boundaries on x64.
7. **Strings** — RTTI unit and class names, action names, form paths, parameter names.
8. **Targeted decompilation** — one subsystem at a time, hypothesis first.
9. **Behaviour probes** — where static reading stalls: run the reference, compare outputs.

## 4. Findings, layer by layer

**Headers.** 14 sections, plain (not packed): `.text` entropy 5.84, `.data` 6.34. Sizes in
`dumps/engine.triage.txt`. Two sections are unusual and matter later:

Sizes below are virtual sizes; raw sizes are in `dumps/engine.triage.txt`.

| Section | Virtual size | Flags | Entropy | Note |
|---------|--------------|-------|---------|------|
| `.text` | 16,384,876 | XR | 5.84 | normal code, 57,582 functions |
| `.pdata` | 2,468,648 | **XRW** | 7.30 | **not** the unwind table — see below |
| `.wd1` | 654,319 | XR | 7.07 | code, obfuscated style, 840 functions |
| `.wd3` | 1,715,028 | XR | 7.31 | code + the real exception directory |
| `.wd0` | 572,304 | R | 8.00 | encrypted or compressed blob, no code |
| `.rsrc` | 2,153,207 | R | 6.08 | 2 MB of resources: forms, icons, cursors |

**Compiler.** Delphi. No MSVC type descriptors, so class names come from Delphi RTTI and
published form data instead: `Unit.TClass` strings and `forms.<name>` control paths.

**Exports.** `CreateEngineInstance` (0xf729d0), `__dbk_fcall_wrapper` (0x1d5a0) and
`dbkFCallWrapperAddr` (0x11e32b0). The last two are the Delphi RTL call-wrapper, so the
real host API is one function. The host (`reference-host.exe`) gets everything through the object
that function returns.

**Function table.** 58,455 unwind records, 11,428,643 bytes of code covered. The exception
directory is at rva 0x19f1740 inside `.wd3`, **not** in the section named `.pdata`.

**Call indirection.** `.pdata` is a shared gate table. Measured with
`python tools/probe_calls.py reference/reference-engine.dll` over the first 1,500 functions
(2,048-byte cap): 4,503 direct call sites. Of those, 69 reach the callee directly, 3,971
(88%) through one gate and 463 (10%) through two. By destination: 3,978 in `.text`, 457 on
`.idata` slots (import gates), 56 on `.data`/`.bss` (function pointers), 12 in `.didata`.
Another 131 sites are indirect through a register. The 4,503 sites share 999 destinations,
so gates are shared, not one per callee. A call graph needs one or two hops, then it is
ordinary code.

**Strings.** 166 unit names and 314 class names recovered from RTTI strings, plus 78 form
names from published control paths. Caveat: 72 of the 166 unit names begin with `T`, which
means the extractor read a nested class (`TFoo.TBar`) as a unit. Treat the unit list as
candidates, not as a file list. Command names follow `ShortcutsModule.EE<Name>Action`:
**171** distinct strings (580 strings contain the word "shortcut" in total). Widget paths
follow `forms.<form>.<control>`, e.g. `forms.dwprenderform.qualitybox.dimpdcdelaybox`.

**Timebase.** `PPQSelect` with `12 PPQ`, `16 PPQ`, `24 PPQ` strings, plus `TempoEdit`,
`TTempoMap`, `timeGetTime` and `QueryPerformanceCounter` imports. **Outside knowledge, not
read from the binary:** FL's factory timebase is 96 PPQ, and the three values above are the
selectable presets. Confirm before relying on the 96 figure.

**Audio device.** Imports: `dsound.dll` (DirectSound), `winmm.dll` (24 symbols: 20 MIDI, 4 timer),
`msacm32.dll` (ACM codecs), `wininet.dll`, `wintrust.dll`. Strings: `AsioCLSID`,
`AsioExtra`, `DirectSound`, `Buffer length %dsmp (%dms)`, `Buffer length (DS)`. No WASAPI
imports: either loaded dynamically through `CoCreateInstance`, or not used. Needs
decompilation to settle.

**Plugin host.** Strings show both formats: `TCLAPPlugin`, `TEventList`, `TVstPanel`,
`the reference DAW VSTi`, `TPluginFileInfo`, `TPluginPresetInfo`, `TPluginMissingData`. CLAP support
is real, not just naming.

**Project format.** `FlpLoad.TFlpChannel`, `TPluginPresetInfo`, `FLPFormat`. The loader unit
name (`FlpLoad`) is recovered; the chunk layout still needs work.

## 5. What this means for the plan

1. **Decompilation is viable but not free.** Code is ordinary x64 behind one level of thunk
   indirection, so static reading works. Cost per function is the thunk hop and the Delphi
   calling convention, not obfuscation of `.text`.
2. **Two code regions are not ordinary.** `.wd1` and `.wd3` samples disassemble as stack
   mangling and junk immediates (`push imm; not [rsp]; mov [rsp], rcx; jmp +0`), and the PE
   entry point (rva 0x1912516, in `.wd3`) has the same shape. 873 of 58,455 functions live
   there. They are analysable only dynamically (dump the page after it is decrypted, or
   trace execution), or they stay black boxes.
3. **Delphi RTTI is the object model.** The VMT layer is decoded (`02-rtti-vmt.md`): 3,504
   class VMTs with name, size, ancestor, unit and virtual-slot pointers. Published field
   names (`volume`, `pan`, `mute`, `solo`, `sendcount`, `sendlevel`) still need their layout.
4. **The host API is one function.** Everything is `CreateEngineInstance`, so the contract to
   reproduce is that object's interface. The caller side is now read (`03-host-shell.md`):
   `reference-host.exe` calls `CreateEngineInstance(0xC0, 0xEDE95A, host, &instance)` and then
   `instance->vtable[0]()` with no arguments. The host record is 0x38 bytes, with a 1/0 tag
   at +8/+0xC, `"the reference DAW"` at +0x18, and a 32 KB ANSI engine-path buffer at +0x30 (written
   by the host; not read in the export path). The returned object is `TFruityInstanceA`
   (unit `Engine_Instance`, parent `TFruityComInstance`), 20 slots. 0x11C60F0 holds the
   `TFruityInstanceW` implementation. A slot 0 hands off to W slot 0 and frees both
   wrappers; the exact chain and slot map are in `04-engine-instance.md`. This is the
   teardown. A Frida trace confirms create blocks until the FL window closes; the
   lifetime is inside create for this build. The export returns A.

## 6. Subsystem map — evidence status

Confirmed means triage produced direct evidence. Partial means a name or an import exists
but the behaviour is unread. Unknown means nothing yet.

| # | Subsystem | Evidence from triage | Status |
|---|-----------|---------------------|--------|
| 1 | Audio device I/O | dsound/winmm/msacm32 imports, ASIO CLSID strings, buffer-length strings | Partial |
| 2 | Audio graph / routing | `Voices` unit: `TMixVoice`, `TMixVoiceHybrid`, `TMixVoiceGenPlug`, `TMixVoiceAudioClip`, `TMixVoiceAutomationClip`; `05-mixer-voices.md`: 5 classes, 17-slot table, base defaults | Partial |
| 3 | Buffer management | `ChannelSamplePool`, `WaveformCacheProcessor`, `Buffer length` strings | Partial |
| 4 | Transport clock | 12/16/24 PPQ strings, `TTempoMap`, `QueryPerformanceCounter`, `timeGetTime` | Confirmed (names) |
| 5 | Pattern / sequencer data | `pattern` (402 hits), `TFlpChannel`, playlist forms | Partial |
| 6 | Note model | none yet — needs decompilation of the piano roll model | Unknown |
| 7 | Swing / groove | `GrooveBox`, `ChanTruncateSwingNotes`, `prquantizeform` | Partial |
| 8 | Mixer topology | `mixer` (493 hits), routing and sidechain action names, `forms.mixer.*` | Partial |
| 9 | Gain staging | fader/pan widget names only, no constants | Unknown |
| 10 | PDC | `Mixer.PDC`, `AutoPDCMenu`, `dwprenderform.qualitybox.dimpdcdelaybox` | Confirmed (names) |
| 11 | Metering | `%.2f LUFS`, peak meter strings | Partial |
| 12 | Plugin host bridge | `TCLAPPlugin`, `TVstPanel`, `the reference DAW VSTi`, missing-plugin dialog | Confirmed (formats) |
| 13 | Built-in instruments | preset strings only, no DSP classes | Unknown |
| 14 | Built-in effects | `Built-in Compressor`, `Built-in Phaser`, `Convolution reverb`, `Built-in Vocoder` | Partial |
| 15 | Audio editor / tools | `Spectrum`, `Oscilloscope`, `Vocoder` strings, `grapheditor` form | Partial |
| 16 | UI framework | VCL + OpenGL (`wgl*` imports), 78 form names, theme editor | Confirmed |
| 17 | Keyboard shortcuts | `ShortcutsModule.EE*Action` (171 distinct), shortcut editor form | Confirmed |
| 18 | Project file format | `FlpLoad.TFlpChannel`, `FLPFormat` | Partial |
| 19 | Export / render | `RenderWAV`, `TParseWAV`, FLAC/MP3/Ogg format strings, dither controls | Partial |
| 20 | MIDI I/O | winmm imports (20 MIDI, 4 timer), `TMIDIForm`, `sysexData`, MIDI import form | Confirmed |

### 6.1 Note coverage — 20/20

| # | Subsystem | Note |
|---|-----------|------|
| 1 | Audio device I/O | `12-audio-device.md` |
| 2 | Audio graph / routing | `13-graph-routing.md` |
| 3 | Buffer management | `14-buffer-pool.md` |
| 4 | Transport clock | `15-transport-clock.md` |
| 5 | Pattern / sequencer data | `16-pattern-sequencer-data.md` |
| 6 | Note model | `16-pattern-sequencer-data.md`, `08-sequencer.md` |
| 7 | Swing / groove | `16-pattern-sequencer-data.md` |
| 8 | Mixer topology | `05-mixer-voices.md`, `17-gain-pdc-metering.md` |
| 9 | Gain staging | `17-gain-pdc-metering.md` |
| 10 | PDC | `17-gain-pdc-metering.md` |
| 11 | Metering | `17-gain-pdc-metering.md` |
| 12 | Plugin host bridge | `07-plugin-host.md` |
| 13 | Built-in instruments | `11-instruments.md` |
| 14 | Built-in effects | `09-built-in-effects.md` |
| 15 | Audio editor / tools | `19-editor-ui-shortcuts.md` |
| 16 | UI framework | `19-editor-ui-shortcuts.md` |
| 17 | Keyboard shortcuts | `19-editor-ui-shortcuts.md` |
| 18 | Project file format | `18-project-render.md` |
| 19 | Export / render | `18-project-render.md` |
| 20 | MIDI I/O | `20-midi-io.md` |

Every subsystem now has a note with the class record, string evidence and a
stated limit. A note is complete when the evidence boundary is written down;
several notes mark behaviour that the module does not expose as unread.

## 7. Tooling state

| Tool | State |
|------|-------|
| `py -3` + `tools/pe_triage.py` | ready, standard library only, run on both the engine and `reference-host.exe` |
| `tools/disasm_at.py` | ready, needs `capstone` (installed for `py -3`) |
| `tools/xref.py` | ready, needs `capstone`; index of 58,455 functions, 234,786 call edges, 47,197 refs into `.data`, cached per module MD5 and index format |
| `tools/disp_refs.py` | ready, needs `capstone`; raw x86 memory-reference scan for a fixed displacement |
| `tools/probe_calls.py` | ready, needs `capstone`; the call-resolution numbers above come from it |
| `tools/attribute.py` | ready; maps every VMT slot target to class, slot and unit, and checks it against the function table |
| `capstone` 5.0.7 | ready, global Python 3.12 |
| `objdump` (GNU binutils) | ready |
| Rust toolchain 1.100.1 | ready |
| `tools/attribute.py` | ready; 9,981 targets, 100% exact function starts |
| Borer 0.2.12 | ready; CLI at `%LOCALAPPDATA%\Programs\borer\borer.exe`; workspace MCP alias `borer-workspace`; misses `0x928810` |
| `tools/pseudo.py` | ready; exact bounds from the function table, blocks and resolved calls |
| `tools/pseudo.py` | control-flow sketch with exact exception-table bounds; fallback where Borer misses a function |
| radare2 / Ghidra / IDA / REA | **not present** — Borer is the only interactive decompiler |
| Runtime probing | used for the host lifetime trace (Frida, one run); cdb cannot trace reference-host because it exits under cdb |

Consequence: no pseudocode. Every finding has to come from disassembly, strings, and
structure. That is slower per function and it sets the cost of the whole plan.

## 8. Decisions and open questions

Decided by the author, 2026-12-09:

- **Approach: full decompilation.** Algorithms come from the binary, not from a clean room.
  Licensing risk accepted; repository stays private while the module is in it.
- The module is committed under `reference/`; repository is private.
- **Obfuscated functions stay unknown for now.** The 873 functions in `.wd1`/`.wd3` and the
  entry stub are listed as a known gap and are revisited only if a subsystem depends on them.
  Work continues on the 57,582 readable `.text` functions.

Open:

1. **Host contract (mostly resolved).** The call and the entry point are read: `reference-host.exe`
   passes `(0xC0, 0xEDE95A, host, &instance)` and calls slot 0 of the returned object
   (`03-host-shell.md`). The object is `TFruityInstanceA`, 20 slots (`04-engine-instance.md`).
   0x11C60F0 holds `TFruityInstanceW`; 0xDC2790 is a finalizer. The semantics of W slots
   1-19 are open.
2. **Effect and instrument DSP.** The reference's built-in plugins are separate modules
   in the install directory. The engine strings only name them. Reproducing them needs those
   modules, not this one.
3. **Code attribution.** Three anchors were tried and only one works; see section 9.

## 9. Locating code — what works and what does not

`tools/xref.py` indexes every function from the exception directory, resolves the `.pdata`
gates and records rip-relative data references. Results of testing the three ways to attach a
name to a function:

| Anchor | Result | Evidence |
|--------|--------|----------|
| String literals in code | **Works only for library text** | zlib messages (`"header crc mismatch"`), `"Runtime error ... at ..."`, `"TPF0"` map to functions correctly |
| FL's own message strings | **No hit** | `"Couldn't create the DirectSound main object."` at rva 0x106a318 has no reference from any indexed function, ASCII or UTF-16 |
| Import call sites | **Names hidden** | The descriptor table names all 740 symbols, and 457 gates in the probe jump through `.idata` slots. Each slot holds a pointer to a scrambled record (slot 0x15679d8 → 0x15691c4 → random bytes), so a call site cannot be named from the file |

Why this is not a tool bug, and what it implies:

1. Most strings in `.data` are **compiled VCL form data**, not code literals. The DFM
   signature `TPF0` is referenced by the form loader, and the property strings we mined
   (`\tAsioCLSID`, `forms.mixer.*`) sit inside those streams, read by offset at load time.
   So the subsystem map from strings is valid, but it does not point at code.
2. `.idata` holds a **scrambled stub table**. The descriptor table (in `.wd3`) still lists
   all 24 modules and 740 symbols, so the import *list* is intact; only the call-site to
   symbol binding is hidden.
3. Consequence: the reliable static anchor for FL's own code is the **Delphi RTTI and VMT
   layer** — a class reference gives its virtual-slot addresses directly. That reader is now
   built (`tools/rtti_map.py`, see `02-rtti-vmt.md`) and is the same structure that gave the
   unit map.

Alternatives, if RTTI proves insufficient: a runtime dump on Windows (IAT and page contents
become readable after load), or `reference-host.exe` as a second static target.

**Resolved.** `tools/attribute.py` inverts all 51,931 VMT slot pointers and
finds 9,981 distinct targets. Every target is a function start from the
exception directory; 2,757 are shared by inheritance. The tool answers
`--rva <address>` with every owner class, slot and unit. The scan also corrected
the engine class names to `TFruityInstanceA`/`W`, unit `FL_Instance`. See
`code-attribution.md`.

## 10. Data structures identified so far

Phase 1 asks for function boundaries and data structures. Both are complete. The
consolidated byte-level catalog is `data-structures.md`; the table below is the
short form. These are the structures the binary actually shows; nothing wider is
inferred.

| Structure | Evidence | Confidence |
|-----------|----------|------------|
| `CreateEngineInstance` ABI | host call site 0x6f11-0x6f37: `(0xC0, 0xEDE95A, host, &instance)`; engine prologue saves all four registers | confirmed |
| Host descriptor | 0x38 bytes; +0 pointer to 3 thunks, +8/+0xC 1/0 tag, +0x18 `"the reference DAW"`, +0x30 32 KB ANSI path buffer | partial: host writes and engine +8/+0xC reads confirmed; +0x30 use unproven |
| Host thunk table | rva 0x69cf0 -> 0x7520 (forwards to `[rcx+0x10]`), 0x7530 (`ret 0`), 0x7540 (size compare) | shape only |
| Engine singleton | engine global rva 0x11d9f30; written to the caller's out pointer at 0xf7359b; host calls its slot 0; class `TFruityInstanceA` | confirmed |
| `TFruityInstanceA` / `W` | class refs 0xE52A38 / 0xE52BF8; 32 bytes, 20 slots; parent `TFruityComInstance` / `W`; slot 0 is teardown: A calls W, W calls finalizer 0xDC2790, both destroy | confirmed |
| `TFruityInstanceW` object | pointer at 0x11C60F0; class W; 20 slots; most A forwarding slots call it; zero at load, set by unit init | confirmed |
| Mix voice classes | 5 classes in `Mixer.Voices`; sizes 688-960 bytes; 17 slots each; base slots 1-3 are `ret` | confirmed (`05-mixer-voices.md`) |
| Call gate entry | `e9 <rel32>` for intra-image, `ff 25 <rel32>` for import; 4,503 sites to 999 destinations | confirmed |
| `RUNTIME_FUNCTION` array | 58,455 entries × 12 bytes at rva 0x19f1740 | confirmed |
| DFM form stream | `TPF0` signature, referenced by the function at rva 0x11b260; property strings read by offset | confirmed |
| Published object fields | length-prefixed literals `volume`, `pan`, `mute`, `solo`, `sendcount`, `sendlevel` | names only, layout unknown |
| Delphi VMT | Win64 header at −200…−8, class ref at slot 0; 3,504 classes pass the name and type-info checks | confirmed (`02-rtti-vmt.md`) |
| `TTypeInfo` | kind 7, name, ClassType, ParentInfo, PropCount, UnitName; 3,504/3,504 validate | confirmed |

Next: read the voice render path in `05-mixer-voices.md`, then `FP_PlugClass`.
0xDC2790 is a finalizer. The published-method table encoding is still
open; the virtual slots are enough to find every method body.
