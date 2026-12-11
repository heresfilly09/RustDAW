# Data structures — Phase 1 catalog

Status: **complete for the structures the module shows.** Every entry has a
byte layout, a size or a field list read from the image, plus a confidence
label. Nothing wider is inferred.

Addresses are RVAs in `reference-engine.dll` unless marked host. The engine
image base is 0x400000; stored pointers are preferred-base VAs.

## 1. ABI and host

### 1.1 `CreateEngineInstance` ABI

| Item | Value |
|------|-------|
| Call site | host `0x6F37` |
| Arguments | `rcx = 0xC0`, `rdx = 0xEDE95A`, `r8 = host descriptor`, `r9 = &instance` |
| Return | `eax` status 0 or 1 from the export; host also accepts 2 |
| Stack arguments | none (four register arguments) |

Confidence: confirmed. The export saves all four registers to locals before
any work (`0xF72A26`-`0xF72A3B`).

### 1.2 Host descriptor (0x38 bytes)

| Offset | Size | Value | Confidence |
|--------|------|-------|------------|
| `+0x00` | 8 | pointer to three thunks (rva `0x69CF0`) | confirmed |
| `+0x08` | 4 | 1 | confirmed, engine reads |
| `+0x0C` | 4 | 0 | confirmed, engine reads |
| `+0x10` | 8 | 0 | unread |
| `+0x18` | 8 | pointer to `"the reference DAW"` | confirmed |
| `+0x20` | 8 | empty string | confirmed |
| `+0x28` | 8 | same empty string | confirmed |
| `+0x30` | 8 | pointer to a 32 KB ANSI path buffer (rva `0x752F0`) | confirmed write; engine use unproven |

### 1.3 Host thunk table

| Slot | RVA | Shape |
|------|-----|-------|
| 0 | `0x7520` | sign-extend `rdx`/`r8`/`r9`, `jmp [rcx+0x10]` |
| 1 | `0x7530` | `ret 0` |
| 2 | `0x7540` | selector 2 -> 0; selector 3 -> 1 when `r8 <= 1`; otherwise 0 |

Confidence: confirmed shape; interface name open.

## 2. Delphi object model

### 2.1 VMT header (Win64)

The class reference `R` points at slot 0. The header sits at negative offsets:

| Offset | Field | Size |
|--------|-------|------|
| `-200` | `vmtSelfPtr` | 8 |
| `-192` | `vmtIntfTable` | 8 |
| `-184` | `vmtAutoTable` | 8 |
| `-176` | `vmtInitTable` | 8 |
| `-168` | `vmtTypeInfo` | 8 |
| `-160` | `vmtFieldTable` | 8 |
| `-152` | `vmtMethodTable` | 8 |
| `-144` | `vmtDynamicTable` | 8 |
| `-136` | `vmtClassName` | 8 |
| `-128` | `vmtInstanceSize` | 4 |
| `-120` | `vmtParent` | 8 |
| `-112` | `TObject` virtuals | 88 |
| `-24` | three inherited entries | 24 |
| `0` | user virtual slots | 8 each |

Confidence: confirmed on 3,504 classes (`02-rtti-vmt.md`).

### 2.2 `TTypeInfo` at `-168`

| Offset | Field | Encoding |
|--------|-------|----------|
| `+0` | `Kind` | `u8`, 7 for a class |
| `+1` | `Name` | `ShortString` (length byte, bytes) |
| variable | `ClassType` | `u64` class reference VA |
| variable | `ParentInfo` | `u64` pointer to the parent type-info pointer |
| variable | `PropCount` | `u16` |
| variable | `UnitName` | `ShortString` |

Confidence: confirmed on 3,504/3,504 classes.

### 2.3 Virtual-slot attribution

| Measure | Value |
|---------|-------|
| Slot pointers | 51,931 |
| Distinct targets | 9,981 |
| Exact function starts | 9,981 (100%) |
| Shared through inheritance | 2,757 |

Confidence: confirmed (`code-attribution.md`).

## 3. Engine instance

| Structure | Size | Layout |
|-----------|------|--------|
| `TFruityInstanceA` | 32 | 20 code pointers; class ref `0xE52A38` |
| `TFruityInstanceW` | 32 | 20 code pointers; class ref `0xE52BF8` |
| A global slot | 8 | `0x11C60E8`, zero at load, set by unit init |
| W global slot | 8 | `0x11C60F0`, zero at load, set by unit init |

Confidence: confirmed. A forwards slots 1-15 and 18-19 to W; slots 4, 16 and
17 differ. Slot 0 is teardown. See `04-engine-instance.md`.

## 4. Mixer and voices

| Structure | Size | Fields or slots |
|-----------|------|-----------------|
| `TMixVoice` | 688 | 17 slots; base |
| `TMixVoiceHybrid` | 760 | 17 slots |
| `TMixVoiceGenPlug` | 688 | 17 slots |
| `TMixVoiceAudioClip` | 960 | 17 slots |
| `TMixVoiceAutomationClip` | 920 | 17 slots |
| `TMixVoice404` | 688 | 17 slots; sixth class, role open |
| `TMixVoicePool` | 72 | voice container |
| `TPLVoice` | 136 | playlist voice |
| `TChannel` | 1,944 | 54 slots; parent `TChanPlugin` |
| `TPublicChannel` | 2,216 | 54 slots |
| `TChannelSamplePool` | 128 | pool owner |
| `TChannelSamplePoolItem` | 104 | pool item |
| `TChanWAVSample` | 0x498 | sample object |
| `TResampler` | 352 | `Buffer` prefix at `+0x2E8` of the voice |
| `TAudioMixer` | 64 | 7 slots |
| `TMixerIntf` | 16 | 12 slots |
| `TMixerImplementation` | 24 | 12 slots |

Voice fields read in `05-mixer-voices.md`: bind handle `+0x14`, sample handle
`+0x0C`, buffer `+0x2E8`, send states `+0xA8 + i*0x24`, channel `+0x260`, route
record `+0x2B0`, kind candidate `+0x22C`. The exact `TChannel` volume/pan
offsets are not read.

## 5. `Buffer` prefix (TResampler)

| Offset | Field |
|--------|-------|
| `+0x18`/`+0x20`/`+0x28`/`+0x30` | stretch-call cache (4 doubles) |
| `+0x40` | source |
| `+0x48` | frame shift (`2 * mode << shift`) |
| `+0x60`/`+0x68` | loop window (qwords) |
| `+0x70` | loop wrap counter |
| `+0x74` | loop flag |
| `+0x78` | stretch source |
| `+0x108` | sample allocation |
| `+0x110` | backward write ceiling |
| `+0x140`/`+0x148`/`+0x150` | fraction, pointer and scratch tables |
| `+0xE4` | staging count |
| `+0xE8`/`+0xF0` | mode and callback table |
| `+0xF8` | auxiliary stretch object |

Confidence: confirmed from `05` sections 4.5-4.10 and the allocation dump.

## 6. Executable and metadata structures

| Structure | Layout | Confidence |
|-----------|--------|------------|
| Call gate | `e9 rel32` (5 bytes) or `ff 25 rel32` (6 bytes) | confirmed |
| `RUNTIME_FUNCTION` | 12 bytes at `0x19F1740`, 58,455 entries | confirmed |
| DFM form stream | `TPF0` signature, property strings read by offset | confirmed |
| Published field names | `volume`, `pan`, `mute`, `solo`, `sendcount`, `sendlevel` | names only |

## 7. Limits

1. `TChannel` published-field offsets are not recovered.
2. The FLP chunk grammar is not recovered.
3. The published-method table encoding is not decoded; virtual slots are the
   method identity.
4. `TMixVoice404` has a class record but no documented role.
5. The `.wd1`/`.wd3` obfuscated functions have no structure map.

## 8. Reproduce

```bash
py -3 tools/rtti_map.py reference/reference-engine.dll > /tmp/classes.txt
py -3 tools/attribute.py reference/reference-engine.dll
py -3 tools/attribute.py reference/reference-engine.dll --rva 0x9285E0
py -3 tools/disasm_at.py reference/reference-engine.dll --rva 0xF729D0 --count 40
```
