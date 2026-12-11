# Module shell — packaging and hosting surface

Scope: what `reference-engine.dll` is as a module, not what it computes. Everything here is
static evidence from the file in `reference/`.

## Identity

the reference DAW engine, the original vendor, built 2026-07-02 14:07:12 UTC, x64 Delphi.
Full table: `00-triage.md` section 1.

The host loads one function, `CreateEngineInstance` at rva 0xf729d0:

```
0x00f729d0  55                   push rbp
0x00f729d1  57                   push rdi
0x00f729d2  56                   push rsi
0x00f729d3  53                   push rbx
0x00f729d4  48 81 ec f8 05 00 00 sub rsp, 0x5f8
0x00f729db  48 8b ec             mov rbp, rsp
...
0x00f72a26  48 89 8d 20 06 00 00 mov [rbp + 0x620], rcx
0x00f72a2d  48 89 95 28 06 00 00 mov [rbp + 0x628], rdx
0x00f72a34  4c 89 85 30 06 00 00 mov [rbp + 0x630], r8
0x00f72a3b  4c 89 8d 38 06 00 00 mov [rbp + 0x638], r9
0x00f72a43  e8 9a 46 8e 00       call 0x1c570e2  ; .pdata -> gate x1 to 0x263420 (.text)
```

Facts read off the prologue:

- 0x5f8 bytes of stack frame, `rbp` frame pointer. This is a Delphi procedure, not a C ABI
  leaf.
- All four Win64 argument registers are saved to locals before anything runs, so the
  signature takes up to four arguments and keeps them.
- The third argument (`r8`, saved at `[rbp+0x630]`) is dereferenced later as a pointer to a
  struct with 32-bit fields at offsets 8 and 12 (`mov eax, [rax+8]`, `mov eax, [rax+0xc]`).
  Candidate: a host-supplied configuration record.

Full listing: `dumps/export-createfruityinstance.disasm.txt` (601 instructions, 3,213 bytes,
ends in `ret` at rva 0xf7365c).

## Section layout

14 sections. Three of them break the usual conventions and cost analysis time:

| Section | Raw size | Flags | Role |
|---------|----------|-------|------|
| `.text` | 16,385,024 | XR | code, 57,582 functions |
| `.pdata` | 2,467,840 | **XRW** | shared gate table: `e9 rel32` and `ff 25 rel32` entries |
| `.wd0` | 572,416 | R | entropy 8.00, encrypted or compressed, no code, not referenced yet |
| `.wd1` | 654,336 | XR | 840 functions, obfuscated style |
| `.wd2` | 6,656 | RW | small data |
| `.wd3` | 1,715,200 | XR | 33 functions, obfuscated style, holds the exception directory |
| `.rsrc` | 2,153,472 | R | 2 MB of UI resources |

Consequences:

1. **`.pdata` is not the unwind table.** The exception directory is at rva 0x19f1740, inside
   `.wd3`, size 701,460 bytes = 58,455 entries of 12. The section named `.pdata` is
   read/write/execute and holds a call gate for each function.
2. **Internal calls are indirected, and gates are shared.** 4,503 direct call sites in the
   first 1,500 functions: 69 direct, 3,971 through one gate, 463 through two. They share 999
   destinations, so one gate serves several call sites. After one or two hops it is ordinary
   code. `tools/probe_calls.py` prints the table.
3. **The entry point is not readable.** rva 0x1912516 disassembles as `syscall`, `pushfq`,
   junk `movabs`, stack pointer relocation and `popfq` — a stub that hides its target.

## Why the indirection exists

Two plausible readings, neither confirmed:

- Build-system choice: routing calls through a shared gate table lets a callee be replaced
  or hot-patched without relinking, and it defeats naive `call .text` graphs.
- Protection: the gate table lives in a writable page, so entries can be rewritten at load.

Not decided by evidence. It does not block analysis, because the gate is a plain relative
jump with no state.

## Import calls are scrambled

The import descriptor table is intact: 24 modules, 740 symbols, each with a name and an
OriginalFirstThunk list in `.wd3`. What is hidden is the *binding from call site to symbol*.

- The loader IAT that the descriptors describe is at rva 0x18f8000 (`.wd2`).
- 834 `jmp qword ptr [rip+...]` instructions point into `.idata`, not into that IAT.
- Each of those `.idata` slots holds a pointer to another `.idata` address, and the bytes at
  that address are high-entropy, not a hint/name record:

```
slot 0x15679d8 -> 0x15691c4 -> c4 91 56 01 00 00 00 00 | hint 24032, name <random bytes>
```

So import attribution by call site needs a resolver that runs on Windows, or the name table
recovered at load time. The import *list* is still usable as an architecture map.

## Layers recovered without reading code

- **Object model.** Delphi RTTI strings give 166 unit names and 314 class names (72 of the
  unit names start with `T`, so they are nested classes, not units). The VMT reader in
  `02-rtti-vmt.md` supersedes this string count: 3,504 classes in 529 units, each with a
  validated name, size and parent. Engine-relevant units:
  `Voices` (`TMixVoice`, `TMixVoiceHybrid`, `TMixVoiceGenPlug`, `TMixVoiceAudioClip`,
  `TMixVoiceAutomationClip`), `ChannelSamplePool`, `Channels`, `AutomationDelay`,
  `AudioPlug` (`TBaseAudioPlugin`), `TCLAPPlugin`, `FlpLoad`, `Info` (`TPluginFileInfo`),
  `MissingPluginsDlg`, `Recording`, `RenderWindow`, `TRenderIntf`, `Undo2`,
  `WaveformCacheProcessor`, `SongStarter`, `CloudStorage`.
- **UI surface.** 78 form names, from `main` and `toolbar` through `mixer`, `playlist`,
  `pianoroll`, `stepseq`, `channelrack`, `browser`, `pluginform`, `prform` (piano roll base)
  and the tool dialogs (`prquantizeform`, `prstrumform`, `prflipform`, ...). Published
  control paths (`forms.<form>.<control>`) give widget names without touching the UI code.
- **Command set.** `ShortcutsModule.EE<Name>Action` naming, 171 distinct strings. This is the
  action list the shortcut map binds to.
- **Field names.** Short length-prefixed literals include `volume`, `pan`, `mute`, `solo`,
  `sendcount`, `sendlevel`, `name`, `index`, `color`, `selected`, `focused`.

## What is still unknown

1. The returned object is `TFruityInstanceA`; its 20 slots and the `TFruityInstanceW`
   object it forwards to are in `04-engine-instance.md`. 0xDC2790 is a finalizer.
2. Whether `.wd0` is keyed by the host, and what it holds (licence data or a code blob).
3. The purpose of the obfuscated stubs in `.wd1`/`.wd3`: 873 functions, plus the entry point.
4. The `r8` struct is the 0x38-byte host descriptor (`03-host-shell.md` §4). Only +8/+0xC
   are read by the export; the other fields are host-side writes.

## Next steps in this subsystem

1. The instance classes are mapped (`04-engine-instance.md`); next are W's remaining
   slots, then `Mixer.Voices` (`05-mixer-voices.md`).
2. Enumerate every `mov [reg], <addr>` of a `.data` slot to find the singleton objects the
   host can touch.
3. The singleton is matched (`TFruityInstanceA`); the W class is matched too. Next match
   the 0x11DC110 object against the class map; 0xDC2790 is a finalizer.
