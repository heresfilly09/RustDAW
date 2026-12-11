# RTTI and VMT — the Delphi object model

Status: **decoded and verified on the whole image.** `tools/rtti_map.py` reads 3,504 class
VMTs with name, instance size, ancestor, unit and virtual-slot pointers.

## 1. Why the first attempt found nothing

The reader started with the Win32 header constants (`SelfPtr` at −88, `ClassName` at −24).
That layout does not exist in this module: `reference-engine.dll` is Win64, and the header is
200 bytes long, not 88. A second error was the pointer encoding: the image base is
0x400000 and stored pointers are **preferred-base VAs** (`RVA + 0x400000`), not bare RVAs.
The loader relocates them at load time.

With both corrections there are 3,699 self-pointer hits. 195 fail the name or type-info
check (one is a false positive inside a slot array); 3,504 classes remain. The first version
capped class names at 80 characters and lost 227 long generic names, so the cap is now the
255-byte `ShortString` maximum.

## 2. Win64 VMT layout (confirmed)

A Delphi class reference `R` points at the first user virtual slot. The header is at
negative offsets (`System.pas`, Win64 column):

| Offset | Field | Meaning |
|--------|-------|---------|
| −200 | `vmtSelfPtr` | pointer to the class reference `R` (VA) |
| −192 | `vmtIntfTable` | implemented interfaces, or nil |
| −184 | `vmtAutoTable` | automation table, or nil |
| −176 | `vmtInitTable` | fields that need initialization, or nil |
| −168 | `vmtTypeInfo` | `TTypeInfo` record |
| −160 | `vmtFieldTable` | published field table, or nil |
| −152 | `vmtMethodTable` | per-class RTTI header (see §5) |
| −144 | `vmtDynamicTable` | message methods, or nil |
| −136 | `vmtClassName` | pointer to a `ShortString` class name |
| −128 | `vmtInstanceSize` | instance size in bytes (`u32`) |
| −120 | `vmtParent` | pointer to the parent's `vmtSelfPtr` slot |
| −112…−32 | TObject virtuals | `Equals`, `GetHashCode`, `ToString`, `SafeCallException`, `AfterConstruction`, `BeforeDestruction`, `Dispatch`, `DefaultHandler`, `NewInstance`, `FreeInstance`, `Destroy` |
| −24…−8 | inherited entries | three more code pointers before slot 0; the Win64 layout table does not name them |
| 0… | user virtuals | one 8-byte code pointer per virtual method |

`vmtParent` is a pointer to a pointer: the stored value is the address of the parent's
`vmtSelfPtr` slot, and the class reference at that slot is the parent `R`. Adding 200 to the
stored value gives the parent's slot 0.

## 3. `TTypeInfo` at −168 (confirmed)

A class type info record, byte-packed:

| Field | Type | Meaning |
|-------|------|---------|
| `Kind` | `u8` | `tkClass` = 7 |
| `Name` | `ShortString` | class name, equal to `vmtClassName` |
| `ClassType` | `u64` | class reference (VA) |
| `ParentInfo` | `u64` | pointer to the ancestor's type info pointer |
| `PropCount` | `u16` | published property count |
| `UnitName` | `ShortString` | declaring unit |

All 3,504 classes pass the three-way check: kind is 7, `Name` equals the VMT class name, and
`ClassType` equals the VMT class reference plus the image base. Unit names need no separate
lookup, so the class and its subsystem come from one record.

## 4. Results

`python3 tools/rtti_map.py reference/reference-engine.dll` prints the full table; the checked
copy is `dumps/rtti-classes.txt`.

| Measure | Value |
|---------|-------|
| Classes | 3,504 |
| Names starting with `T` | 3,283 |
| Distinct units | 529 |
| Classes with a parent in this image | 3,503 |
| Classes with at least one virtual slot | 3,050 |
| Virtual slots (contiguous, up to 1,024 read) | 51,931 |
| Largest slot count | 297 (`TCustomVirtualStringTree`) |
| Classes with no virtual slot | 454 |
| Largest instance | 1,048,672 bytes (`TEventsHandler_Read`), then 525,040 (`TNjDecoder`) |
| Median instance | 56 bytes |
| Deepest ancestor chain | 13 |

Unit counts are useful for task order. The ten largest are `System.Generics.Collections`
(1,273 generic instantiations), `System.Classes` (76), `Data.DBXCommon` (66), `System.Rtti`
(59), `System.SysUtils` (58), `Undo2` (51), `ZExpressions` (46), `Vcl.Controls` (35),
`Vcl.Imaging.pngimage` (33) and `Vcl.Dialogs` (32). The engine's own units are smaller:
`VST3Plug` 28, `Renderer` 25, `Plugin.Scanner`, `Mixer.Voices`, `Mixer.Modules`,
`Plugin.Formats.VST`, `NewPlayList`, `il.ChannelSample`.

Classes whose unit contains `VST` (67), `MIDI` (99), `Plugin` (42), `Mixer` (30), `DSP` (28)
and `Audio` (22) delimit the hosting and audio surfaces. `Piano`, `Sequencer` and `Synth`
produce no unit name; those features are not separate units in this build.

Examples read from the dump:

| Class | Ref | Size | Slots | Unit |
|-------|-----|------|-------|------|
| `TMixVoice` | `0x920de8` | 688 | 17 | `Mixer.Voices` |
| `TMixVoiceAudioClip` | `0x921498` | 960 | 17 | `Mixer.Voices` |
| `TMixerIntf` | `0x52e2a8` | 16 | 12 | `MixerInterface` |
| `TPluginModule` | `0x8f3988` | 64 | 1 | `Mixer.Modules` |
| `TChannelModule` | `0x8f3c00` | 80 | 1 | `Mixer.Modules` |
| `TPluginRackModule` | `0x8f3ab0` | 112 | 1 | `Mixer.Modules` |
| `TPluginHost` | `0x3b6410` | 264 | 46 | `FP_PlugClass` |
| `TPluginScanner` | `0x775170` | 296 | 6 | `Plugin.Scanner` |
| `TPluginFormatVST2` | `0x6cc598` | 48 | 15 | `Plugin.Formats.VST` |
| `TCustomVirtualStringTree` | `0x5e88d8` | 3,840 | 297 | `VirtualTrees` |
| `TChannelSample` | `0x697468` | 208 | 0 | `il.ChannelSample` |
| `TPLArrangement` | `0xedf428` | 138,400 | 0 | `NewPlayList` |
| `TMainForm` | `0xd620d0` | 13,632 | 110 | `TechUnit` |
| `TDataBrowserTree` | `0x644b88` | 3,904 | 291 | `DataBrowser.Controls.Tree` |

The slot value is an RVA into `.text`, so a class reference leads straight to code:
`tools/disasm_at.py reference/reference-engine.dll --rva <slot> --follow` disassembles it.

`tools/attribute.py` closes the reverse direction. It inverts all 51,931 slot
pointers into 9,981 distinct targets; every target is an exact function start,
and 2,757 are shared through inheritance. `--rva` lists every owner class, slot
and unit. The same scan confirmed the engine classes are `TFruityInstanceA`
(`0xE52A38`) and `TFruityInstanceW` (`0xE52BF8`), not `TEngineInstanceA/W`.
See `code-attribution.md`.

## 5. Method table and limits

The virtual slots now have a one-to-one reverse map. The published method table
is still undecoded, so a slot index, not a source method name, is the identity.

`vmtMethodTable` (−152) has at least two shapes. 1,368 classes point at a header with a
`u32`, a `u16`, the class name and then a pointer to the `TTypeInfo` from §3. The other 2,136
use a different layout; `TObject`, `Exception` and `TMultiWaitEvent` point at a `u16` count
followed by method entries. Form classes such as `TMainForm` carry named published methods with code
addresses, for example `AddToPDBMenuClick` and `MLParam_HumanizeMenuClick`. The entry
encoding is not the documented `Count/Size/Address/Name` layout in either shape, so this
note does **not** claim a published-method map. The virtual-slot count comes from the slot
array itself, not from that header.

Other limits:

- Values are the on-disk, preferred-base state. A runtime dump may differ after relocation.
- Only `TObject` has no parent. All other classes resolve to a VMT in the image, including
  the long generic names that the first version dropped.
- 454 classes have no user virtual methods. That is a real result, not a parse failure:
  their slot 0 does not point into `.text`.
- Generic instantiations inflate the count; `TList<...>` and `TDictionary<...>` instances
  are real classes with their own VMTs.

## 6. Reproduce

```bash
python3 tools/rtti_map.py reference/reference-engine.dll > docs/re-notes/dumps/rtti-classes.txt
.venv/bin/python tools/rtti_map.py reference/reference-engine.dll --class TMixVoice
.venv/bin/python tools/rtti_map.py reference/reference-engine.dll --unit Mixer.Voices
```
