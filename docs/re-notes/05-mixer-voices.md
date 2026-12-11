# Mixer voices — class inventory, slots and field map

Scope: `Mixer.Voices`. This note covers the six classes, all 17 slot
addresses, the base slot bodies 4-16, the Hybrid/GenPlug constructors, the
fields those bodies touch, the slot 15 writer and `TResampler` class of
`+0x2E8`, the first proven
audio-sample access through the AudioClip render bridge, the per-frame copy
body, the two-pass staging fill, the loop wrap, the `+0xF0` callback tables,
the per-frame table contract of the bucket-3 callbacks and the `+0xF8`
stretch object.

Addresses are RVAs in `reference-engine.dll` (preferred base 0x400000). The living
review map is in `code-review-graph.md`.

## 1. Classes

All six classes are in unit `Mixer.Voices`. They share a 17-slot virtual
table; five derive from `TMixVoice`.

| Class | Class ref | Size | Parent | Slots |
|-------|-----------|------|--------|-------|
| `TMixVoice` | 0x920DE8 | 688 | `TObject` | 17 |
| `TMixVoiceHybrid` | 0x921678 | 760 | `TMixVoice` | 17 |
| `TMixVoiceGenPlug` | 0x921140 | 688 | `TMixVoice` | 17 |
| `TMixVoiceAudioClip` | 0x921498 | 960 | `TMixVoice` | 17 |
| `TMixVoiceAutomationClip` | 0x920F88 | 920 | `TMixVoice` | 17 |
| `TMixVoice404` | 0x9212F0 | 688 | `TMixVoice` | 17 |

The class map gives 0 published properties for each class, so the field names
are not available from RTTI. The sizes are the Delphi instance sizes.

## 2. Slot map

| Slot | `TMixVoice` | `Hybrid` | `GenPlug` | `AudioClip` | `AutomationClip` |
|------|-------------|----------|-----------|-------------|------------------|
| 0 | 0x9285E0 | 0x928810 | 0x9285F0 | 0x928D30 | 0x928630 |
| 1 | 0x924E90 | 0x924E90 | 0x924E90 | 0x924EE0 | 0x924ED0 |
| 2 | 0x924EA0 | 0x924EA0 | 0x924EA0 | 0x924EA0 | 0x9250D0 |
| 3 | 0x925430 | 0x926A90 | 0x925430 | 0x925440 | 0x925430 |
| 4 | 0x925190 | 0x9251E0 | 0x925190 | 0x9251A0 | 0x925190 |
| 5 | 0x92BA00 | 0x92BA00 | 0x92BA00 | 0x92BA30 | 0x92BA00 |
| 6 | 0x92BA20 | 0x92BA20 | 0x92BA20 | 0x92BA40 | 0x92BA20 |
| 7 | 0x92BD10 | 0x92BD10 | 0x92BD10 | 0x92BD20 | 0x92BD10 |
| 8 | 0x924690 | 0x924690 | 0x924690 | 0x926150 | 0x924690 |
| 9 | 0x927040 | 0x927040 | 0x927040 | 0x925E30 | 0x925DC0 |
| 10 | 0x92BCD0 | 0x92BD00 | 0x92BCD0 | 0x92BCD0 | 0x92BCD0 |
| 11 | 0x92B800 | 0x92B800 | 0x92B800 | 0x92B980 | 0x92B990 |
| 12 | 0x92B7B0 | 0x926A60 | 0x92B7B0 | 0x926950 | 0x92B7B0 |
| 13 | 0x924EB0 | 0x928A10 | 0x924EB0 | 0x926B90 (render bridge) | 0x924EB0 |
| 14 | 0x924EC0 | 0x928BE0 | 0x924EC0 | 0x927030 | 0x924EC0 |
| 15 | 0x9245E0 | 0x928700 | 0x9245E0 | 0x928C00 | 0x9245E0 |
| 16 | 0x92BD40 | 0x92BD40 | 0x92BD40 | 0x92BD60 | 0x92BD40 |

`TMixVoice404` uses base slots 1-16 and overrides slot 0 at `0x9286C0`; its full
row is in `dumps/rtti-classes.txt`. The Rust `VoiceKind` still models the five
original classes, so the 404 record is RE evidence, not a Rust variant.

Shared entries are real evidence of the inheritance, but no slot is shared by
all six classes. Slot 2 is shared by four; AutomationClip overrides it at
0x9250D0. Slot 16 is shared by four; AudioClip overrides it at 0x92BD60. Slots
0, 1, 3-16 have at least one override. The base class does
not define a pure-virtual table; most base slots are defaults.

`MixVoice::state()` now exposes the resolved fields as one `VoiceState` value:
owner, bind handle, sample handle, buffer handle, kind, mode, the two table
bytes, the bind branch, all five send records and the route record. The field
names still candidate in this section keep that label in the code.

Slot 13 is the first non-default slot with a proven downstream path:
`TMixVoiceAudioClip` 0x926B90 calls 0x27EB90 and reaches the sample-copy
bodies. The render-bridge role is a candidate; the call path and sample
accesses are confirmed.

## 3. Base slot bodies 4-16

Each body below is the full function. Six slots are bare `ret`; two return a
double constant; one clears state; one returns a small mode value; one is a
setup/cleanup path. The Hybrid and AudioClip overrides of slot 15 also write
`+0x2E8`.

| Slot | RVA | Body |
|------|-----|------|
| 4 | 0x925190 | `ret` |
| 5 | 0x92BA00 | `movsd xmm0, [0x92BA10]; ret` — returns the double 0.0 |
| 6 | 0x92BA20 | `xor eax, eax; ret` — returns 0 |
| 7 | 0x92BD10 | `xor eax, eax; ret` — returns 0 |
| 8 | 0x924690 | clears 13 fields (list below) |
| 9 | 0x927040 | `ret` |
| 10 | 0x92BCD0 | returns 1, or 2 when a global byte is set |
| 11 | 0x92B800 | `ret` |
| 12 | 0x92B7B0 | `ret` |
| 13 | 0x924EB0 | `ret` |
| 14 | 0x924EC0 | `ret` |
| 15 | 0x9245E0 | setup/cleanup sequence (call order below) |
| 16 | 0x92BD40 | `movsd xmm0, [0x92BD50]; ret` — returns the double 0.0 |

Slot 8 writes, in this order:

```
+0x260 = 0          qword
+0x14  = -1         qword
+0x0C  = 0          qword
+0x23C = 0          dword
+0x208 = 0          qword
+0x236 = 0          byte
+0x240 = 1          byte
+0x8C  = 0          dword
+0x238 = 0          byte
+0x22C = 0          dword
+0x1CC = 0          dword
+0x1C8 = -1         dword (0xFFFFFFFF)
+0x25C = 0          dword
```

Slot 10:

```
owner = [self+0x260]
if [owner+0x160] == 3: return 1
if byte [0x11DC450] != 0: return 2
return 1
```

The global byte at 0x11DC450 is read at call time. The body does not show what
sets it.

Slot 15 takes the flag in `dl`. The normal path is:

1. If `dl != 0`, call 0x10320(self, dl).
2. Call 0xF9E0(self, 0). With a zero flag this calls 0x11EA0 and returns self.
3. Call self slot 8 (`call [vtable+0x40]`).
4. If `dl != 0`, call 0x10360(self), then jump to the epilogue.
5. Return self.

The block at 0x92463D is not on the normal path; the jump at 0x924635 goes over
it. If that block is entered (for example on an exception), it calls
`[vtable-0x20](self, 0x81)` and 0x10340(self) when `dl != 0` and self is
non-null, then calls 0x11EA0. 0x10320, 0x10340 and 0x10360 call VMT entries at
-0x30, -0x28 and -0x50.

The base body is a setup/cleanup sequence, not a render call. With `dl != 0`,
step 1 replaces `self` with a new instance (`0x10320` calls `[self-0x30]`); the
later steps use that instance.

`Buffer::geometry()` returns the allocation base, backward write ceiling, byte
size, mode, frame shift, `2*mode` staging element count and cached range in one
checked value. The tests cover the 32-byte rounding and the cached window.
`Buffer::stage_block` is the full copy primitive: both passes, loop wrap, range
clamp and a stereo qword test that keeps each channel pair together.

## 4. Constructors

### 4.1 `TMixVoiceGenPlug` slot 0 (0x9285F0)

Call order:

1. `TMixVoice` slot 0 (0x9285E0) with the same `rcx`, `rdx`, `r8`. The base
   writes `byte [r8] = 0`.
2. Set `[self+0x22C] = 1`.
3. Call 0x927100(self).
4. Write the returned `al` to `byte [r8]`.
5. Tail-jump to the epilogue.

The GenPlug body is 50 bytes. It does no send setup and no buffer setup.

### 4.2 `TMixVoiceHybrid` slot 0 (0x928810)

Call order:

1. `TMixVoice` slot 0 (0x9285E0). The base writes `byte [r8] = 0`.
2. Call 0x927100(self). If it returns false, jump to the epilogue. The out byte
   stays 0.
3. Read `owner = [self+0x260]`. Select `table[owner+0x2D7]` from the qword table
   at 0x12B1098 and store it at `[self+0x2A8]`.
4. Call 0x5774F0(entry, &self+0x2B0, 0). This writes the default record:
   `+0x2B0 = 0x7FFFFFFF`, `+0x2B4 = -1`, `+0x2BC = 0`, `+0x2C0 = 0`,
   `+0x2C4 = 0`, `+0x2C8 = 0`, `+0x2DC = -1`.
5. Set `[self+0x2E0] = 0` and `[self+0x2E4] = 0`.
6. If `owner+0x2D7 >= 2`, set `[[self+0x2E8]+0x100] = [entry+0x38]`; otherwise
   set it to 0.
7. Call 0x27D360([self+0x2E8], mode). `mode` comes from a global dword table
   selected by a global byte. Then read `owner+0x2F0`: if it is negative, write
   its absolute value to `[[self+0x2E8]+0x38]`; otherwise write 0.
8. Set `[self+0x228] = 1`, `[self+0x28] = 0`, `[self+0x2C] = 0`.
9. Loop `i = 0..4`:
   `0x5CE230(&self+0xA8+0x24*i, [self+0x0C]+0x170+0xA0*i)`.
   This copies the five send-level envelope records from the `TChanWAVSample` at `+0x0C`
   (section 4.5.2).
10. The source sets `[self+0x274] = 0x7FFFFFFE` only when `[self+0x228] == 0`,
    `[[self+0x0C]+0x214] == 0` and `[self+0x1CC] == 0`. `+0x214` is the gate
    of envelope record 1. Step 8 just set
    `+0x228 = 1`, so this branch is not taken on this path.
11. Set `[self+0x230] = 1 + ([self+0xD8] > 1)`, so the value is 1 or 2.
12. Read the signed byte `tableA[owner+0x180]` at 0x110D694 and store it at
    `[self+0x15C]`. Read the unsigned byte `tableB[owner+0x180]` at 0x110D695
    and store it at `[self+0x235]`. The two tables are adjacent byte pairs with
    stride 2.
13. Call 0x2A0250(&self+0x15C). This calls a global function pointer with
    `(&self+0x184, 0x40)`.
14. Set `[self+0x234] = ([self+0x15C] > 0)` and `byte [r8] = 1`.
15. Tail-jump to the epilogue.

The Hybrid body is 501 bytes. It sets up the selected entry, one 0x30-byte
record, five send-level envelopes and the buffer/mode fields.

### 4.3 `TMixVoiceAudioClip` slot 0 (0x928D30)

The body calls `TMixVoice` slot 0 through the gate at 0x17934B2 (target
0x9285E0). It then:

- selects `table[owner+0x2D7]` from the qword table at 0x12B1098 and stores it
  at `+0x2A8`;
- calls 0x5774F0(entry, &self+0x2B0, 0);
- sets `+0x2E0 = 0` and `+0x2E4 = 0`;
- if the selector is at least 2, writes `[entry+0x38]` to
  `[[self+0x2E8]+0x100]`, otherwise writes 0.

The body is 2,945 bytes and continues into clip setup. It is not fully read.
It reads `[self+0x0C]` at 0x92908C and passes it to 0x27DDA0. Section 4.8.1
proves this is the sample object; section 4.5.2 identifies its class as
`TChanWAVSample`.

### 4.4 `TMixVoiceAutomationClip` slot 0 (0x928630)

The body calls `TMixVoice` slot 0 through the gate at 0x1793386 (target
0x9285E0). It then:

- sets `[self+0x22C] = -1`;
- reads `[owner+0x360]` into `r13`;
- calls 0x179338D with `&self+0x2A8`;
- sets `[self+0x374] = 0`;
- calls `[r13.vtable+0x28]` and stores the returned double at `+0x37C`;
- copies `[rdx+0x50]` to `+0x384`;
- sets `[self+0x370] = 0x7FFFFFFF` and `byte [r8] = 1`;
- tail-jumps to 0x1793394, which is `ret`.

### 4.5 Slot 15 allocation and writer of `+0x2E8`

Borer `fieldrefs` for 0x2E8 lists 485 sites for the module. None is in
0x928700 or 0x928C00 because Borer has no discovered function covering either
address; the nearest preceding function is the 58-byte `sub_9281E0`. A raw
x86 displacement scan over `.text` found exactly two writes of `[reg+0x2E8]`
in 0x92xxxx: 0x92873F and 0x928C3F. Both are slot 15 overrides.
`tools/disasm_at.py` confirms the bodies.

`TMixVoiceHybrid` slot 15 (0x928700):

1. If `dl != 0`, call 0x10320(self, dl). 0x10320 calls `[self-0x30]` only
   when `dl` is non-negative (0x10329 `jl`). For both classes that entry is
   0xF960. It reads the size at
   `[classref-0x80]`, allocates that many bytes with 0x9410, then runs 0xFB40
   to install the class ref at `[new]` and zero the storage. It returns the
   new object; 0x928728 replaces `self` with it.
2. Load `rcx = qword [0x2788B8]` and call 0x27D070(rcx, 1). The return is the
   object pointer in `rax`.
3. Store `rax` at `[self+0x2E8]` (0x92873F).
4. Set `[rax+0xB8] = qword [0x11D97E0]`.
5. Call base slot 15 (0x9245E0) with `(self, 0)` and return self.

`TMixVoiceAudioClip` slot 15 (0x928C00) runs the same steps, plus
`[self+0x39C] = 1.0` before the base call.

The caller passes a class ref and `dl = 1`. Step 1 turns it into a new voice
instance; steps 3-5 use that instance. The stores at 0x92873F/0x928C3F
therefore write the instance field `+0x2E8`. Slot 15 receives a class ref, then
continues on the new instance; the store is not a class-VMT write.

0x27D070 initializes the object it receives:

```
if dl != 0: 0x10320(obj, dl)
0xF9E0(obj, 0)
byte [obj+0xE0] = 1
qword [obj+0xB0] = &obj+0xA2
0x291C70(&obj+0x80)
qword [obj+0x20] = -1.0
qword [obj+0x28] = -1.0
qword [obj+0x30] = 0.5
qword [obj+0x18] = 1.0
dword [obj+0x100] = 0
return obj
```

Section 4.5.3 gives the role of the four doubles.

Direct callers of the two slot 15 bodies:

- 0x92BDE0 loads class ref 0xD21678, calls 0x928700(..., 1).
- 0x92BD80 loads class ref 0xD21498, calls 0x928C00(..., 1).

Both callers are 23-byte factory/initializer wrappers (candidate API name);
`tools/xref.py` finds no direct caller of either wrapper. The instance path is
proven by the 0x10320 allocation. Section 4.5.1 identifies the object.

### 4.5.1 The `+0x2E8` object is a `TResampler`

Class-ref slot 0x2788B8 holds the preferred-base VA of class ref 0x278980.
RTTI reads the record as:

| Item | Value |
|------|-------|
| class | `TResampler` |
| class ref | 0x278980 |
| class-ref slot | 0x2788B8, a qword in `.text` |
| instance size | 352 (0x160) |
| unit | `DSP_Resample` |
| parent | `TElastiqueResampleSourceInputProvider` (0x277B38, 16 bytes, unit `ElastiqueAPI`) |
| user virtual slots | 1, at 0x27D580 |
| constructor | 0x27D070 |

0x27D070 is the constructor. When `dl != 0` it calls 0x10320, which calls
`[classref-0x30]` only when `dl` is non-negative (0x10329 `jl`); for
`TResampler` that entry is RVA 0xF960 (stored VA 0x40F960), the same
NewInstance path as the voice classes. Six functions call 0x27D070, and each
one loads `rcx` from 0x2788B8: 0x294AD0 (0x294B30), 0x372C20 (0x372CBC),
0x868A30 (0x868A9D and 0x868ACA), 0x8E38A0 (0x8E39E5), Hybrid slot 15
(0x928700) and AudioClip slot 15 (0x928C00). The two voice callers store the
returned object at `+0x2E8`, then set `[obj+0xB8]` from the `.data` slot
0x11D97E0, whose value points into `.bss` at 0x11E9780.

Role: `TResampler` is the voice's resampler and render object. The class unit
`DSP_Resample`, the source, mode and frame-shift fields, the `+0xF0` copy
callback and the `+0x140`/`+0x148` fraction and pointer tables all match that
role. AudioClip slot 13 passes this object to 0x27EB90 as the
render source, and 0x27D360 configures it. The 352-byte instance covers every
documented field: the last one, the `+0x150` scratch pointer, ends at 0x158.

### 4.5.2 The `+0x0C` object is a `TChanWAVSample`

`+0x0C` is set while 0x924820 copies a voice descriptor into a new voice:

```
0x924863  rax = [descriptor+0x14]
0x92486B  [voice+0x260] = rax          ; channel
0x924899  rax = [voice+0x260]
0x9248A0  rax = [rax+0x330]
0x9248AB  [voice+0x0C] = rax           ; TChanWAVSample
```

The channel init 0xBE4570 releases the old pointer and creates the new one:

```
0xBE45A1  rcx = [channel+0x330]
0xBE45A8  call 0xFAA0                  ; release
0xBE45AD  rcx = qword [0x5CE488]       ; class ref 0x5CE550
0xBE45B4  dl = 1
0xBE45B6  call 0x5CE5C0                ; constructor
0xBE45BF  [channel+0x330] = rax
```

RTTI reads class ref 0x5CE550 as:

| Item | Value |
|------|-------|
| class | `TChanWAVSample` |
| class ref | 0x5CE550 |
| class-ref slot | 0x5CE488, a qword in `.text` |
| instance size | 1176 (0x498) |
| unit | `Instruments` |
| parent | `TWAVSample` (0x28FED8) |
| virtual slots | 3: 0x290400, 0x291550, 0x5CE860 |
| constructor | 0x5CE5C0 |

0x5CE5C0 calls 0x10320 when `dl != 0` at 0x5CE5E3, then calls
0x290030(instance, 0) at 0x5CE5F3. It then loops `i = 0..4` at
0x5CE5FF-0x5CE624:

```
rcx = instance + 0x170 + i*0xA0
0x5CE0A0(rcx)                          ; init one envelope record
```

0x5CE0A0 writes the flag byte at `+0x00`, zeros `+0x04`, writes the default
fields from `+0x08` through `+0x34`, zeros the three breakpoints and `+0x78`,
and calls 0x5CDE60. The last record ends at `0x170 + 5*0xA0 = 0x490`, eight
bytes before the 1176-byte instance end.

After the loop, 0x5CE5C0 finalizes record 1 again at `+0x210`. It ORs its flag byte
with 4 at 0x5CE642, writes `+0x250 = -101` (the third breakpoint at record
`+0x40`), and calls 0x5CDE60 at 0x5CE660. The other four records keep the
default field values; only record 1 gets the extra flag and the -101
breakpoint.

Hybrid slot 0 copies each record into the voice:

```
0x928925  rax = [voice+0x0C]
0x928929  r13 = rax + 0x170
0x928932  i = 0
0x928951  0x5CE230(voice+0xA8+i*0x24, r13+i*0xA0)
0x928959  i += 1; if i != 5 repeat
```

0x5CE230 reads source `+0x00`, `+0x04`, `+0x0C`, `+0x58`, `+0x5C` and
`+0x60`. The branch at 0x928968 reads `[r13+0xA4]`, which is envelope record
1 plus 0x04, not a voice field. The five records at voice `+0xA8..+0x15B`
are copies.

#### 4.5.2.1 Live class-ref read

`tools/trace-chan-sample.py` spawned `reference-host.exe` with the offline
render switches (`/R /Ewav /F<folder>`), attached Frida 17.31.1 and hooked
0x5CE5C0, 0x5CE860, 0x928D30, 0x928810, 0xBE4570, 0x5CDE60 and 0x5CE230.
The engine base was 0x628A0000. The triage image MD5 is
`60a4e5191250b2f4dbaf33c1bc11ca7b`; this run logged the base, not the module
path or hash. The 12 s run logged 45 AudioClip constructors (no cap hit) and
8 unique sample objects.

For every event:

- `[voice+0x260]` was the channel, and `[channel+0x330]` and `[voice+0x0C]`
  were the same pointer.
- `[sample]` was 0x62E6E550, so the VMT RVA was 0x5CE550.
- The class-name pointer at VMT-0x88 read `TChanWAVSample`.
- `[0x5CE488]` was 0x62E6E550, the same runtime VMT (decimal 1659299152).
- The 8-byte tail at `+0x490` was zero in all 45 constructors and in the
  first 30 logged channel inits and 0x5CE860 calls (cap 30).

This closes the static-only identity: the live object at `[channel+0x330]`
is `TChanWAVSample`.

#### 4.5.2.2 The five records are send-level envelopes (working name)

The five 0xA0 records start at `+0x170`. Record `i` is `+0x170 + i*0xA0`;
the last record ends at 0x490. Each record holds:

| Field | Use |
|-------|-----|
| +0x00 byte | flags; record 1 gets bit 2 (value 4) in the constructor |
| +0x04 dword | enable/gate; Hybrid tests record 1 `+0x04` at 0x928968 |
| +0x08 / +0x0C / +0x10 / +0x14 | four stage time settings (defaults 100, 20000, 20000, 30000) |
| +0x18 | 50 (sustain-level candidate) |
| +0x1C / +0x24 / +0x28 | more time settings (defaults 20000, 100, 20000) |
| +0x20 / +0x2C | 0 |
| +0x30 / +0x34 | 32950 and 0 |
| +0x38..+0x40 | three breakpoints; record 1 ends with -101 |
| +0x44..+0x54 | four coefficients computed by 0x5CDE60 |
| +0x58 / +0x5C / +0x60 / +0x64 | converted times computed by 0x5CDE60 |
| +0x70 / +0x74 / +0x78 | scaled values and a counter |
| +0x7C..+0x9F | three 0xC-byte curve points |

0x5CDE60 converts the time settings with 0x5CDDD0, derives four smoothing
coefficients (`1/(time+1)`), and fills the three points through 0x5CDD10.
That shape fits an envelope: stage times, a negative breakpoint (sustain
candidate) and a curve.

0x5CE230 copies one record into a 0x24-byte voice state:

| Voice state | Source | Runtime value |
|-------------|--------|---------------|
| +0x08 | record +0x60 | 0 |
| +0x0C | stage | 1 (idle) or 2 (active) |
| +0x10 | current value | 1.0 for record 1, 0.0 for the rest |
| +0x14 | start value | same as +0x10 |
| +0x18 / +0x1C / +0x20 | counters | 0, 0, 1.0 (record 1) |

The runtime trace saw the same pattern in all 45 voices: record 1 state
`(2, 1.0, 1.0)`, records 0/2/3/4 `(1, 0, 0)`. Record `i` is the send-level
envelope for voice send slot `i` (working name); record 1 is active and the
other four are idle. All five records are finalized by 0x5CE0A0; record 1 is
finalized a second time at 0x5CE660, and only record 1 gets flag 4 and the
-101 breakpoint.

Working name: **five send-level envelope records**. The five voice states are
the send-level ramps. The image does not name the bus or parameter that each
send feeds, so the five targets stay open. The old "send record" label was a
working name; it did not describe the envelope data.

#### 4.5.2.3 The +0x490 tail is an alignment-padding candidate

Five 0xA0 records end at 0x490. The class instance size is 0x498, so the last
8 bytes are `+0x490..+0x497`. The runtime trace read zero there in all 45
AudioClip constructors and in the first 30 logged channel inits and
0x5CE860 calls (cap 30). A `.pdata`-only scan of every function found no fixed
+0x490 access in the sample code. Working name: **8-byte alignment tail**. The padding role is
candidate because the scan cannot rule out a computed pointer.

Role: `TChanWAVSample` is the channel's WAV sample/source object and the
owner of the five send-level envelope records. AudioClip slot 0 passes the
same pointer to 0x27DDA0 for the source channels and format at
`+0x4C`/`+0x4D`. The runtime read in 4.5.2.1 proves the class at
`[channel+0x330]`; 4.5.2.2 names the records and 4.5.2.3 names the tail.

### 4.5.3 The four constructor doubles are the stretch-parameter cache

0x27DAE0 is the only reader found in `TResampler`; the constructor 0x27D070
and the source setter 0x27DDA0 also write the four fields. It has one direct
caller, 0x9278D0, the AudioClip pitch/rate step that runs before 0x27EB90.
The function takes three doubles in `xmm1`, `xmm2` and `xmm3`:

```
if [+0xF8] == 0: jump to the epilogue
xmm6 = xmm1; xmm7 = xmm2; xmm8 = xmm3
+0x18 = 1.0, or xmm6 * [global] when xmm6 != 0.0
if xmm7 == +0x28 and +0x18 == +0x20 and xmm8 == +0x30: return
clamp xmm7 to [1e-5, 32.0]
clamp +0x18 between 1e-5/xmm7 and 32.0/xmm7
clamp +0x18 to [0.01, 32.0]
factor = power(2.0, 1.0 - 2.0 * xmm8)
[+0xF8].vtable+8(xmm7, +0x18, +0x18 * factor)
+0x20 = +0x18; +0x28 = xmm7; +0x30 = xmm8
```

So the four fields cache the last stretch call:

| Offset | Role | Evidence |
|--------|------|----------|
| +0x18 | current stretch rate | computed at 0x27DB3B/0x27DC0C, compared with +0x20 at 0x27DB5E, passed as the second SDK argument at 0x27DC66 |
| +0x20 | last applied rate | copy of +0x18 at 0x27DC75; the entry test fails while it holds -1.0 |
| +0x28 | last speed/time ratio | `xmm2` is compared at 0x27DB50 and stored at 0x27DC7D |
| +0x30 | last third rate argument | `xmm3` from `[channel+0x324]` is compared at 0x27DB67 and stored at 0x27DC82 |

At the constructor default `+0x30 = 0.5`, the factor is `power(2.0, 0) = 1.0`,
so the third SDK argument equals `+0x18`.

0x9278D0 fills the three arguments. `xmm2` is `[global] / ([channel+0x6F4]
* [voice+0x39C])`, or `[sample+0x7C] / ...` on its other branch. `xmm3` is
`[channel+0x324]`. `xmm1` is `[voice+0x294] + [voice+0x158] +
int([channel+0x2E8])`. Those source fields are not named, so the argument
labels stay neutral.

The constructor writes `+0x18 = 1.0`, `+0x20 = -1.0`, `+0x28 = -1.0` and
`+0x30 = 0.5`. The source setter 0x27DDA0 writes `+0x20 = -1.0`,
`+0x28 = -1.0` and `+0x18 = 1.0` at 0x27DEF4-0x27DF1A and leaves `+0x30`
unchanged. The `-1.0` values do not match a real ratio, so the first update
after construction or a source change always calls the SDK.

These fields are not the window rate. 0x27D900 keeps that rate at `+0x10`
and derives `+0x128`/`+0x130` from it. The four doubles are used only while
`+0xF8` is non-null; 0x27DAE0 jumps to its epilogue at 0x27DB10 when it is
zero. The SDK
vtable +8 body is outside this image, so the parameter names stay neutral.

### 4.6 0x27D360 is resampler configuration, not render

Hybrid slot 0 calls 0x27D360(`[self+0x2E8]`, mode). The object is the
`TResampler` of section 4.5.1; the text below keeps "buffer" as its working
label on the render path. The body maps the mode to 1, 3, or the capped mode
value and calls 0x27D270. It then copies `+0xE4` to
`+0xE8` and selects a qword from the table at 0xFE6F08 into `+0xF0`. The index
uses the mode bucket, the channel count at `+0xA0` and the plane at `+0xA1`;
section 4.10 gives the exact formula and every entry.

0x27D270 is the buffer allocation/update body:

- it stores the new mode at `+0xE4` and, for modes of 7 or more, derives
  `+0x120` and `+0x138` through 0x23A590 and 0xBBA0;
- calls 0x27D200, which sets the four cursor fields `+0xC0`, `+0xC8`, `+0xD0`
  and `+0xD8`;
- computes a byte size from `2 * mode << [self+0x48]`, rounds it to 32 bytes,
  reallocates `+0x108` with 0x9440/0x9410 when needed, and updates `+0x118`
  and the `+0x110` regional write pointer.

The caller 0x27D440 sets `+0x8` from `[+0x50]`, writes `+0xA0`/`+0xA1` and
`+0x48`, then calls 0x27D360. If `[+0x38] < 1` it calls 0x27D4C0; otherwise it
calls 0x27D4F0:

- 0x27D4C0 calls the first method of the object at `+0xF8` and clears it, but
  only when `+0xF8` is non-null;
- 0x27D4F0 first calls 0x27D4C0, then creates a new object at `+0xF8` through
  0x277F60, but only when `+0x78` is non-null.

0x277F60 calls 0x277C60, then two methods of a global object and one global
function pointer; it returns the new object. Its body has no sample access.

0x27DDA0 sets the source at `+0x78`, the loop fields and the range, then calls
0x27D440 and 0x27D900. 0x27D900 updates the rate and may call 0x27D270 again.

The bodies read here (0x27D360, 0x27D270, 0x27D440, 0x27D4C0, 0x27D4F0 and
0x277F60) have no sample access. 0x27D360 is resampler setup, not the render
entry.

### 4.7 AudioClip slot 13 render bridge and first sample access

`TMixVoiceAudioClip` slot 13 is 0x926B90. It calls the `TResampler` at
`+0x2E8` and provides the output pointer and sample count:

1. 0x926BB4 calls 0x9261D0(self, [rbp+0x90]).
2. 0x926BB9 copies `[r8+0x60]` to `[r9]`.
3. 0x926BC4 calls 0x9278D0(self).
4. 0x926BE8 loads `buffer = [self+0x2E8]`; 0x926BEF copies `[buffer+8]` to
   `[self+0x3B0]`.
5. 0x926C05 and 0x926C0C set `[buffer+0xB0] = &arg+0x88`.
6. 0x926C13 sets `rcx = buffer`; 0x926C16 sets `rdx = [rsi]`, where entry
   0x926BA2 saved `r9` into `rsi`; 0x926C20 loads a global sample count into
   `r8d`; 0x926C23 sets `r9b = 1`.
7. 0x926C26 calls 0x27EB90(buffer, output, count, 1).
8. 0x926C32 writes the returned count to the caller out pointer.
9. After the copy, 0x926E0D loads `[buffer+0xF8]`; if non-null, 0x926E27 calls
   `[object.vtable+0x18]` with the current time.

0x27EB90 is the resampler render/dispatch routine (working label):

- It checks `[buffer+0x50] < [buffer+0x58]`. If the range is empty, 0x27EC1F
  calls a global silence helper.
- It allocates the pointer table at `+0x140` through 0x261860, then sets
  `+0x148` (0x27ECB2) and `+0x150`.
- Before the format dispatch, 0x27EE15 checks `[buffer+0xA0]`:
  - if it is 1, the local source becomes the output pointer (`[rbp+0x138]`);
  - otherwise the local source becomes `[buffer+0x140]` and the local end is
    source + count * 4.
  Both paths load `[buffer+0xF8]`, call `[vtable+0x20]` at 0x27EE55 or
  0x27EEBE with `(&local, count)`, and store the returned double at
  `[buffer+8]`. The non-1 path then calls a global function pointer at
  0x27EEF0 with `(source, end, output, count)`.
- At 0x27F880 it reads `[buffer+0x48]` and dispatches to the copy body:
  - `1` -> 0x27DFE0 (word access);
  - `2` -> 0x27E1F0 (dword access; empty/default, see 4.8);
  - other -> 0x27E3F0 (qword access; 3 is the loaded 32-bit stereo case).
- It stores the `[buffer+0x110]` pivot in the table at `[buffer+0x148]`
  (0x27F5DC), then calls `[buffer+0xF0]` with the chunk frame count at
  0x27F61D or 0x27F6DC. The separate function 0x27F790 does the same at
  0x27F8DD and 0x27F8FC; that call is not part of 0x27EB90.

The first direct sample accesses are in the selected copy body:

| Body | First source read | First source-data write |
|------|-------------------|-------------------------|
| 0x27DFE0 | 0x27E07A `movzx rbx, word ptr [r14 + rbx*2]` | 0x27E07F `mov word ptr [rsi + r13*2], bx` |
| 0x27E1F0 | 0x27E288 `mov ebx, dword ptr [r14 + rbx*4]` | 0x27E28C `mov dword ptr [rsi + r13*4], ebx` |
| 0x27E3F0 | 0x27E48C `mov rbx, qword ptr [r14 + rbx*8]` | 0x27E490 `mov qword ptr [rsi + r13*8], rbx` |

If `[buffer+0x76] != 0`, the same body writes zero to the destination instead
(0x27E05B, 0x27E2AF and 0x27E46B). Those are the first writes on the silence
branch; the table above gives the first source-data write.

The source is `r14 = [buffer+0x40]`. The destination starts at
`rsi = [buffer+0x110]`. The destination index is negated before the store
(`neg r13d` at 0x27E070, 0x27E282, 0x27E482), so the first pass fills
backwards from `+0x110`. The second pass fills forwards from `+0x110 + 1`
(0x27E10F, 0x27E318, 0x27E51D). 0x27D270 sets the pivot at 0x27D333:
`+0x110 = +0x108 + ((mode - 1) << [+0x48])`. With `+0xE4 == mode` (0x27D281),
the two passes fill exactly `[+0x108, +0x108 + 2 * mode)`, so `+0x110` is the
pivot and not the allocation end. Section 4.9 gives the two-pass table.

The first sample access on this path is therefore the format-selected copy
body, not 0x27D4F0, 0x277F60, 0x27D360 or 0x27EB90. The `+0xF8` object is not
only after the copy: 0x27EB90 calls its vtable `+0x20` before dispatch
(0x27EE55/0x27EEBE), and AudioClip slot 13 calls vtable `+0x18` after the copy
(0x926E27). Both calls are outside the copy bodies' sample reads.

`TResampler` fields used by this path:

| Offset | Width | Observed use |
|--------|-------|--------------|
| +0x18 | double | current stretch rate; cache, see 4.5.3 |
| +0x20 | double | last applied stretch rate; cache, see 4.5.3 |
| +0x28 | double | last speed ratio; cache, see 4.5.3 |
| +0x30 | double | last third rate argument; cache, see 4.5.3 |
| +0x40 | qword | source base read by all three copy bodies |
| +0x48 | dword | frame-size shift; loaded 2-channel format 1 -> 3 -> 0x27E3F0; empty 2 -> 0x27E1F0 (loaded path runtime-proven in 4.8.2; empty shift 2 in 4.8.1, body static) |
| +0x50 / +0x58 | qword | valid-range bounds |
| +0x60 / +0x68 | qword | loop start and end written by 0x27DDA0; the copy bodies read the low dwords |
| +0x70 | dword | loop-wrap counter; the first-pass wrap budget |
| +0x74 | byte | loop flag; gates the loop points, the wrap and the end-of-source check |
| +0x76 | byte | selects silence instead of a sample copy |
| +0x77 | byte | tail/empty pad flag: empty range -> clear helper (0x27EBDC); at the loop end -> stage and cut (0x27F4A9) |
| +0xB0 | qword | constructor writes `obj + 0xA2`; allocator context passed to 0x261860 |
| +0xC0 / +0xC8 | qword | cached source range set by 0x27D200 |
| +0xE0 | byte | constructor sets 1; role open |
| +0x100 | dword | initializer entry value read at 0x27ED1A |
| +0x108 | qword | allocation base |
| +0x110 | qword | pivot between the two passes; the block ends at `+0x110 + mode` elements |
| +0x118 | dword | allocation size |
| +0x120 | double | `pi / mode` set by 0x27D270 when the mode is at least 7; pass-1 window slope |
| +0x128 | double | `pi`, or a constant over the absolute rate, set by 0x27D900; pass-1 window offset |
| +0x130 | double | `0xBBA0(+0x128) * 2.0`; copied to the callback parameter block |
| +0x138 | double | `0xBBA0(+0x120) * 2.0`; copied to the callback parameter block |
| +0x140 | qword | first table region: one `f64` fraction per output frame, stride 8 |
| +0x148 | qword | second table region: one qword source pointer per output frame, stride 8 |
| +0x150 | qword | third region: scratch, 0x40 bytes per frame in two 0x20 halves |
| +0xF0 | qword | callable pointer, called at 0x27F61D/0x27F6DC (0x27EB90) and 0x27F8FC/0x27F98F (0x27F790) |
| +0xF8 | qword | auxiliary object; vtable +0x20 called before dispatch, +0x18 after the copy |

### 4.8 `+0x48` derivation and the first loaded-sample body

`+0x48` is a frame-size shift, not a free constant. `0x2903C0` is the
source-object setter:

```
[source+0x4C] = dl          channels
[source+0x4D] = r8b         format code
[source+0x50] = table[format] + channels - 1
```

The table at RVA 0xFE881B starts `01 02 03 00 00 01 05 02`. Its first three
entries map format 0/1/2 to 1/2/3. `0x27D440` repeats the same calculation for
the buffer at 0x27D46B-0x27D47D; `0x27DDA0` passes `source+0x4C` and
`source+0x4D` from the source object.

The empty sample object takes the default 2/0 path. `0x290030` calls 0x291EC0;
that body calls 0x2903C0 with `dl = 2` and `r8b = 0` at 0x291ED6-0x291EDE.
The initial source is therefore 2 channels and format 0:

```
+0x48 = table[0] + 2 - 1 = 1 + 2 - 1 = 2
```

A loaded sample changes the format to 1. The sample loader 0x87CAA0 reads the
source channel count at 0x87CB56, sets `r8b = 1` at 0x87CB5B, initialises a
sample object with 0x290030 at 0x87CB7D, and calls 0x2903C0 with the channel
count and format 1 at 0x87CB8D-0x87CB95. It then hands the object to 0x294AD0
at 0x87D57C.

0x294AD0 allocates 4 bytes per sample (`shl rcx, 2` at 0x294E8E) and preserves
format 1: `0x294FB0` loads `source+0x4C`, `0x294FB5` sets `r8b = 1`, and
0x294FB8 calls 0x2903C0. A loaded two-channel source therefore computes:

```
+0x48 = table[1] + 2 - 1 = 2 + 2 - 1 = 3
```

`TMixVoiceAudioClip` reads `[self+0x0C]` at 0x92908C and passes it to
0x27DDA0. The constructor body has no direct write to `+0x4C`/`+0x4D`; the
values come from the source object. Its layout matches the sample object read
by 0x27DDA0: fields +0x4C/+0x4D, +0x64/+0x6C and +0xEC/+0xF4. A loaded 32-bit
stereo source selects **0x27E3F0**:

- read: 0x27E48C `mov rbx, qword ptr [r14 + rbx*8]`
- write: 0x27E490 `mov qword ptr [rsi + r13*8], rbx`

For an empty/default 2/0 source, `+0x48` is 2 and the first body is
**0x27E1F0**: read 0x27E288 `mov ebx, dword ptr [r14 + rbx*4]`, write
0x27E28C `mov dword ptr [rsi + r13*4], ebx`.

The values are:

| channels | format | table | `+0x48` | body |
|----------|--------|-------|---------|------|
| 2 | 1 | 2 | 3 | 0x27E3F0 (loaded 2-channel format 1; runtime-proven in 4.8.2) |
| 2 | 0 | 1 | 2 | 0x27E1F0 (empty/default) |
| 1 | 0 | 1 | 1 | 0x27DFE0 |
| 1 | 1 | 2 | 2 | 0x27E1F0 |

The formula and the loaded format-1 write are confirmed. Section 4.8.2
closes the runtime gap: a rendered AudioClip voice with a 2-channel format-1
source ran the qword body.

#### 4.8.1 Runtime proof of the AudioClip source object

`tools/trace-audioclip-source.py` spawned `reference-host.exe`, attached Frida
17.31.1 and hooked 0x928D30, 0x27DDA0, 0x2903C0, 0x290030 and 0x27D360. The
engine module is byte-identical to `reference/reference-engine.dll` (MD5
`60a4e5191250b2f4dbaf33c1bc11ca7b`); the host loads it under its installed
file name. Base 0x628A0000. An audio file was put on a playlist track. The script writes
JSON lines to `tools/audioclip-source-run3.log` (local, untracked).

| hook | first clip | second clip |
|------|-----------|-------------|
| 0x290030 return (sample object) | 0x61A0F10 | 0xADE2070 |
| 0x2903C0 on that object | +0x4C=2, +0x4D=0, +0x50=2 | same |
| 0x928D30 entry, self | 0xCB78A50 | 0xCB78A50 |
| `[self+0x0C]` | 0x61A0F10 | 0xADE2070 |
| 0x27DDA0 source argument | 0x61A0F10 | 0xADE2070 |
| buffer 0xB011180 `+0x48` after the 0x27DDA0 chain | 2 | 2 |

`[self+0x0C]` is the sample/source object, not a mixer channel. It is the object
that 0x290030 initialises, 0x2903C0 configures and 0x27DDA0 copies from.
The identity is confirmed for `TMixVoiceAudioClip`.

0x87CAA0 and 0x294AD0 had zero hits: a playlist audio clip builds its source
with 0x290030 and does not use the sampler loader path. Both sources in this
interactive run were 2 channels, format 0. Section 4.8.2 gets format 1 from a
rendered project, where the source is set before the voice is built.

The same run hit 0x27D360 with mode 12 and read `+0xF0 = 0x2799F0`, the q16
slot for two channels and plane 0 (`3*4 + 2*2 + 0 = 16`). This matches the
table result in section 4.10.

#### 4.8.2 Runtime proof of the format-1 body

The host's command-line render switch `/R`, with `/Ewav` and `/F<folder>`,
renders every project in a folder offline. The trace tool installed its hooks
inside the engine load, before the render. The engine module is byte-identical
to `reference/reference-engine.dll`; base 0x628A0000. The folder held one
project. The render wrote a 3.6 MB WAV before the script killed the host at
12 s.

The first voice's setup and the first render (a second voice) had this chain:

| Hook | Observed |
|------|----------|
| 0x290030 return (sample object) | 0x0FF41EF0 |
| 0x2903C0 on that object | 2 channels, format 0, shift 2 |
| 0x2903C0 on that object, later | 2 channels, format 1, shift 3 |
| 0x928D30 entry `[self+0x0C]` | 0x0FF41EF0, 2 channels, format 1 |
| 0x27DDA0 source argument and `+0x48` | 0x0FF41EF0, 2/1; buffer 0x0C86B660, shift 3 |
| 0x27EB90 first render `+0x48` | buffer 0x0C86B7E0, shift 3 |
| 0x27EB90 return address | 0x926C2B |
| 0x27E3F0 first call | buffer 0x0C86B7E0, frame 0, shift 3 |

The render call is at 0x926C26 and returns to 0x926C2B, the next instruction. The 12 s run logged 59 AudioClip constructors. All 59 sources
were format 1: 45 had two channels and 14 had one channel. The 45 stereo
voices left `+0x48 = 3`; the 14 mono voices left `+0x48 = 2`. The first 200
render calls (the hook cap) were stereo: shift 3, and 0x27E3F0 ran 200 times
with shift 3 (the body hook cap). The 14 mono voices did not appear in the 200 logged render calls;
the cap hides any later mono render. Their shift-2 selection is the static
0x27E1F0 case.

The body is no longer static-only. The static dispatch at 0x27F880 reads the
same `[buffer+0x48]` value that the `RENDER` hook read as 3, and the qword body
executed 200 times. The loaded path is confirmed end to end: source setter,
voice source, buffer shift, render entry and copy body.

0x87CAA0 and 0x294AD0 had no hits in this render. The source was set through
0x2903C0; the trace does not name the caller that chose format 1.

### 4.9 The per-frame copy body

All three bodies (0x27DFE0, 0x27E1F0, 0x27E3F0) run one operation with
16/32/64-bit accesses: they fill the whole staging block around a single
source frame. The block is the allocation `[+0x108, +0x108 + 2 * mode)`.
`+0xE4` is that same `mode`: 0x27D270 stores its mode argument at 0x27D281, and
computes the pivot `+0x110 = +0x108 + ((mode - 1) << shift)` at 0x27D333.

The body is called with one source frame position (`edx`). `i` is the frame
offset from it:

| pass | source frames | destination elements | last element |
|------|---------------|----------------------|--------------|
| 1, backwards | `edx - i`, `i = 0..mode-1` | `+0x110 - i` | `+0x110 - (mode - 1)` = allocation base |
| 2, forwards | `edx + i`, `i = 1..mode` | `+0x110 + i` | `+0x110 + mode` = last allocation element |

Without a wrap, the two passes copy the frames `edx - mode + 1 ..= edx + mode`,
in ascending memory order, and fill `2 * mode` elements. The requested frame lands at the
pivot, element `mode - 1`. There is no overlap and no gap. The second pass
starts its destination index at 1 (0x27E31F/0x27E32A) and increments it
(0x27E3D5); the first pass writes below the pivot (0x27E070, 0x27E27E,
0x27E482).

This closes the old boundary question: `+0x110` is the pivot between the two
passes, not the allocation end. The backwards pass never writes below
`+0x108`, and the forwards pass ends at `+0x110 + mode`, the last element.

#### 4.9.1 The loop wrap, not a catch-up

`+0x60` and `+0x68` are the loop window, not the play position. 0x27DDA0
writes them as qwords (0x27DE90/0x27DEB8) and clamps them into
`[+0x50, +0x58]`; the copy bodies read their low dwords. `+0x74` is the loop
flag: 0x27DDA0 stores its byte argument there at 0x27DDBB, and when it is set
the loop arguments may come from `source+0xEC`/`source+0xF4` (0x27DE48,
0x27DE5C). A source without the flag uses the whole range as its loop.

`+0x70` is the loop-wrap counter. 0x27DDA0 clears it (0x27DDB4); 0x27F466 adds
one per time wrap and calls 0x27D200 when it becomes 1. The first pass spends
it as a wrap budget and does not write it back.

The old "catch-up loop" is a loop wrap in each direction:

```
first pass:
  start  = low dword of [+0x60]           ; loop start
  length = low dword of [+0x68] - start   ; loop length
  budget = [+0x70]
  if budget <= 0: threshold = 0x80000001  ; disables the wrap
  while position < threshold:
      position += length
      budget -= 1
      if budget <= 0: threshold = 0x80000001

second pass:
  if [+0x74] == 0: threshold = 0x7FFFFFFF ; never reached
  else:            threshold = low dword of [+0x68]  ; loop end
  while position >= threshold:
      position -= length
```

The first pass walks backwards, so a position before the loop start is
advanced by one loop length. The second pass walks forwards, so a position at
or after the loop end is moved back by one loop length. `length` is the loop
length, not a per-frame increment. When the budget runs out the first pass
uses the sentinel `0x80000001`, not `i32::MIN` (0x27DFFB, 0x27E20B, 0x27E40B).

The bodies do not write `+0x60`, `+0x68` or `+0x70`. After each frame the
position moves by one (`r10d -= 1` in pass 1, `r10d += 1` in pass 2), and the
range clamp in section 4.8 still applies after the wrap.

#### 4.9.2 The caller is a cache fill

0x27EB90 does not call a body for every frame. Inside 0x27F3AA it walks the
output frames and, for each one:

1. Converts `[+8]` (the double play time) to a frame index `f` with 0xC660.
2. If `+0x74` is clear and `f` is at or past the loop end, the block ends
   here. With `+0x77` clear the count stops at this frame (0x27F4B6-0x27F4C2).
   With `+0x77` set the caller records the cut-off `written + i`
   (0x27F4C7-0x27F4D3), stages the rest, and clamps the result to it
   (0x27F743-0x27F752). Otherwise it stores the fractional part `[+8] - f` in
   the `+0x140` table (0x27F507).
3. If `f` is inside the cached range `+0xC0..+0xC8` (0x27F53E-0x27F55C), the
   `+0x148` table gets the direct pointer `[+0x40] + (f << shift)` (0x27F69C-0x27F6A0).
4. Otherwise it calls the copy body with `f` (0x27F562-0x27F5B9) and stores the
   pivot pointer `[+0x110]` in the `+0x148` table (0x27F5DC).

So one body call stages `2 * mode` frames around `f`, and the following frames
inside that block use direct pointers. It is a cache refill. 0x27D200 sets the
bounds: `+0xC0 = anchor + mode - 1` and `+0xC8 = [+0x68] - mode`, where the
anchor is the loop start when `+0x70 > 0` and the range start otherwise.
`+0xD0`/`+0xD8` are the same range shrunk by three frames; those are the bounds
0x27EB90 checks against the time and the block end (0x27F167, 0x27F1AC).

#### 4.9.3 The 0x27EB90 staging

Before the first body call, 0x27EB90 builds the working set:

| step | address | effect |
|------|---------|--------|
| pointer table | 0x27EC59-0x27ECD2 | `count4 = (count + 3) & ~3`; allocate `count4 * 0x50` bytes through `[+0xB0]`; `+0x140` = base, `+0x148` = base + count4*8, `+0x150` = base + 2*count4*8 |
| remaining count | 0x27EF11 | stack local `[rbp+0x100]` = argument count; not the buffer's `+0x100` |
| result | 0x27EEF2 | return the argument count when the `+0xF8` object renders; the copy path returns the frames written |
| empty range | 0x27EBCB-0x27EC1F | `[+0x50] >= [+0x58]`: if `+0x77` is set, call the clear helper with the output pointer and `count * 2` (stereo, or flag 1); return 0 either way |
| source base | 0x27EF24, 0x27F11E, 0x27F6FF | save `[+0x40]`, set it from `[+0x98]` after 0x291930, restore it at the end |
| path choice | 0x27ECF4 | `[+0xF8] != 0` -> the stretch SDK renders and the bodies are skipped; `== 0` -> the copy bodies run |

`[+0xB0]` is the allocator context. For the AudioClip voice it comes from the
slot 13 caller: 0x926C05-0x926C0C stores `arg3 + 0x88` there before the call.
The same caller writes the output pointer from `arg3 + 0x60` to `*arg4`, calls
the same clear helper with `2 * global count` (0x926BC9-0x926BDE), and passes
the global block count to 0x27EB90 with flag 1. The return value is the written
frame count (0x926C2B-0x926C32).

The model follows this section: `Buffer::stage_block` runs both passes with
the per-frame wrap, `Buffer::wrap_before_loop` and `Buffer::wrap_at_loop_end`
hold the wrap arithmetic, `Buffer::set_cached_range` holds 0x27D200,
`Buffer::needs_restage` holds the cache check, `Buffer::tail_action` holds the
non-looping stop/cut branch, and `Buffer::staging_pivot`/`Buffer::staging_len`
tie the block to `+0x110`/`+0xE4`.

### 4.10 The `+0xF0` copy callback

0x27D360 is the buffer setup that chooses the callback. It runs after the
allocation call and writes `+0xF0` from one of two pointer tables:

```
mode = edx
if mode < 3:        bucket = 1; alloc = 1
else if mode == 3:  bucket = 2; alloc = 3
else:               bucket = 3; alloc = min(mode, 0x200)
0x27D270(self, alloc)
[+0xE8] = [+0xE4]
base = 0xFE6F08                    ; 0x27D3BC
base += bucket * 32                ; 0x27D3C6, 0x27D3CA
base += [+0xA0] * 16               ; 0x27D3CE
value = [base + [+0xA1] * 8]       ; 0x27D3E5
[+0xF0] = value                    ; 0x27D3E9
if global_byte[+0x16] != 0:        ; 0x27D3F0
    base = 0xFE6F68                ; 0x27D3FD
    value = [base + bucket*32 + [+0xA0]*16 + [+0xA1]*8]
    [+0xF0] = value                ; 0x27D427
```

The index is `bucket * 4 + channels * 2 + plane` qwords from the table base,
where `channels` is `[+0xA0]` as a count (1 or 2), not a 0-based index. A
count of 0 would read qwords 4/5, the doubles pi and pi/2 at 0xFE6F28 and
0xFE6F30, which cannot be a call target; 0x27D440 only stores 1 or 2 there.

First table at 0xFE6F08. Slot numbers are qword indices from that base:

| bucket | channels | plane 0 | plane 1 | slots |
|--------|----------|---------|---------|-------|
| 1 | 1 | 0x2789E0 | 0x278A80 | q6/q7 @ 0xFE6F38, 0xFE6F40 |
| 1 | 2 | 0x278A20 | 0x278AC0 | q8/q9 @ 0xFE6F48, 0xFE6F50 |
| 2 | 1 | 0x278B10 | 0x278EB0 | q10/q11 @ 0xFE6F58, 0xFE6F60 |
| 2 | 2 | 0x278C60 | 0x278FF0 | q12/q13 @ 0xFE6F68, 0xFE6F70 |
| 3 | 1 | 0x279530 | 0x279E90 | q14/q15 @ 0xFE6F78, 0xFE6F80 |
| 3 | 2 | 0x2799F0 | 0x27A330 | q16/q17 @ 0xFE6F88, 0xFE6F90 |

Second table at 0xFE6F68, used when the global byte is set:

| bucket | channels | plane 0 | plane 1 | slots |
|--------|----------|---------|---------|-------|
| 1 | 1 | 0x27A720 | 0x27A890 | q6/q7 @ 0xFE6F98, 0xFE6FA0 |
| 1 | 2 | 0x27A7B0 | 0x27A910 | q8/q9 @ 0xFE6FA8, 0xFE6FB0 |
| 2 | 1 | 0x27A9B0 | 0x27B170 | q10/q11 @ 0xFE6FB8, 0xFE6FC0 |
| 2 | 2 | 0x27AC80 | 0x27B3D0 | q12/q13 @ 0xFE6FC8, 0xFE6FD0 |
| 3 | 1 | 0x27BC70 | 0x27C8B0 | q14/q15 @ 0xFE6FD8, 0xFE6FE0 |
| 3 | 2 | 0x27C2A0 | 0x27CEB0 | q16/q17 @ 0xFE6FE8, 0xFE6FF0 |

All 24 reachable slots are `.pdata` function starts in `.text`. The 16 slots of
buckets 1 and 2 never read `+0xE4` in their whole body. 0x2789E0 and 0x278A20
read the source pointer pair at `+0x140`/`+0x148`, convert one or two samples
per iteration and take the frame count in `r8d`. The 8 slots of bucket 3 do
read `+0xE4` and keep the count argument in a stack slot (0x279530, 0x2799F0).
That split matches the mode: bucket 3 is the resampling range.

The two bases are 0x60 bytes apart, so the arrays share one qword block: slots
12-17 of the first table are slots 0-5 of the second table. That overlap is
safe because the second table is only read from q6 upward. The first table's
last slots, q16/q17 at 0xFE6F88 and 0xFE6F90 (bucket 3 with 2 channels), are
numerically the second table's q4/q5, which a channel count of 0 would need.
The first table therefore has no slot of its own past 0xFE6F90.

0x278A20 shows what a bucket-1/2 callback does: it reads the current source
pointer from `[buffer+0x140]` and the end pointer from `[buffer+0x148]`, loads
16-bit samples, converts them to float, scales them and writes dwords to the
output. Bucket 3 reads the same two fields as per-frame tables; 4.10.1 gives
the contract.

#### 4.10.1 How the bucket-3 callbacks read the two per-frame tables

All eight bucket-3 slots have the same prologue and the same split. The
callback reads the three handles once, then hands them to two helpers. The
reads in the mono plane-0 slot 0x279530 are:

| Read | Address | Use |
|------|---------|-----|
| `[rbx+0x140]` | 0x27962B | fraction table, kept in `[rbp+0x50]` |
| `[rbx+0x148]` | 0x279636 | pointer table, kept in `[rbp+0x58]` |
| `[rbx+0x150]` | 0x279659 | scratch base |

The other seven slots have the same three reads at a fixed offset from their
start. Each slot selects one pair of helpers:

| Slot | Channels | Plane | Table base | Callback | Window pass | Sample pass |
|------|----------|-------|------------|----------|-------------|-------------|
| 14 | 1 | 0 | 0xFE6F08 | 0x279530 | 0x279230 | 0x279290 |
| 15 | 1 | 1 | 0xFE6F08 | 0x279E90 | 0x279BB0 | 0x279C10 |
| 16 | 2 | 0 | 0xFE6F08 | 0x2799F0 | 0x2796F0 | 0x279750 |
| 17 | 2 | 1 | 0xFE6F08 | 0x27A330 | 0x27A050 | 0x27A0B0 |
| 14 | 1 | 0 | 0xFE6F68 | 0x27BC70 | 0x27B800 | 0x27BAF0 |
| 15 | 1 | 1 | 0xFE6F68 | 0x27C8B0 | 0x27C460 | 0x27C730 |
| 16 | 2 | 0 | 0xFE6F68 | 0x27C2A0 | 0x27BE30 | 0x27C120 |
| 17 | 2 | 1 | 0xFE6F68 | 0x27CEB0 | 0x27CA70 | 0x27CD30 |

The frame count is `r8d`. Frame `k` is one row of both tables, in this order:

```
fraction = f64 at [+0x140] + 8*k      ; pass 1 and pass 2
pointer  = qword at [+0x148] + 8*k    ; pass 2 only
```

The two writers fill both tables at the same index: 0x27F507 stores the
fraction and 0x27F5DC or 0x27F69C stores the pointer; 0x27F852 and 0x27F95E
are the same pair in 0x27F790. Each chunk starts again at index 0, so the
callback always reads the tables from their base.

`+0x150` is 0x40 bytes per frame. The callback calls the window pass with
`r9 = [+0x150]`; that pass writes 0x20 bytes per frame, four doubles. A
sine helper is then called with `(+0x150, +0x150 + count*0x20, count*4)`;
section 4.10.2 names it `ippsSin_64f_A50`. The sample pass gets
`r9 = +0x150 + count*0x20` and reads 0x20 bytes per frame from that second
half.

**Window pass (fraction table).** The four first-table window passes
(0x279230, 0x2796F0, 0x279BB0, 0x27A050) are identical. 0x279230 reads one
double per frame (`add rsi, 8`) and writes four doubles per frame
(`add rdi, 0x20`). With `A = [+0x120]`, `B = [+0x128]` and `C = pi/2`
(0xFE6ED8):

```
w0 = C - A*f
w1 = C - A*(f+1)
w2 = C*f
w3 = B + C*f
```

0x27D270 sets `A = pi / mode` (0x27D348 is pi; 0x27D350 is 2.0 for
`+0x138`), but only when the mode changes and is at least 7 (0x27D287), so
modes 4-6 keep the previous `A`. 0x27D900 computes `B`, but it too skips the
block for modes below 7 (0x27D946). For those modes `B` keeps its old value.
For mode 7 and above, `B = pi`, or `pi / abs(rate)` when `+0xE0` is set and
`abs(rate) > 1.0` (0x27D965-0x27D984). The doubles are at 0x27DA20-0x27DA38.

The four second-table window passes (0x27B800, 0x27C460, 0x27BE30, 0x27CA70)
differ. 0x27B800 also reads an existing four-double group from the scratch
base in `r9` and writes in place (0x27B82E-0x27B8BE): `w0 = C - A*f`,
`w1 = group[0] - A`, `w2 = B*f` and `w3 = group[2] + B`.

**Sine pass (IPP).** The middle call takes the first half, the second half and
`count*4`. Section 4.10.2 names it: `ippsSin_64f_A50`. It writes the sine of
the four angles per frame into the second half for the sample pass.

#### 4.10.2 The two helpers are IPP exports

The two slots are not code on disk. The loader relocates them to writable
cells in the engine image, and a load-time writer later fills them with the
real targets:

| Slot | Cell RVA | Export | Ordinal | Module RVA | Observed call |
|------|----------|--------|---------|------------|---------------|
| 0x11D8BD0 | 0x11EA830 | `ippsSin_64f_A50` | 369 | 0x1056310 | `rcx = [+0x150]`, `rdx = [+0x150] + count*0x20`, `r8d = count*4` |
| 0x11DB388 | 0x11EAC60 | `ippsThreshold_LT_64f_I` | 425 | 0xC22A10 | `rcx = [+0x140]`, `edx = count`, `xmm2 = 1e-25` |

The on-disk values are 0x15EA830 and 0x15EAC60, which are VAs at the preferred
base 0x400000; they resolve to RVAs 0x11EA830 and 0x11EAC60. The engine base
was 0x628A0000. At install the cells held zero; one second after load they
held the two module addresses (0x7FF9F3196310 and 0x7FF9F2D62A10). The module
range is `r-x`. A PE export scan returns the two names and ordinals.

A 12 s command-line render logged 2,332 calls to each helper, from 7.25 s to
11.06 s after the engine load. All sine calls returned to RVA 0x27A49D and all
threshold calls to RVA 0x27A459. Both are inside 0x27A330, the 2-channel
plane-1 bucket-3 callback: the threshold call at 0x27A457, the window pass
0x27A050 at 0x27A481, and the sine call at 0x27A49B.

The signatures match the arguments: `ippsThreshold_LT_64f_I(pSrcDst, len,
level)` clears fractions below 1e-25 in place, and `ippsSin_64f_A50(pSrc,
pDst, len)` writes `count*4` sine values to the second half of the scratch
block. Both are external DSP calls, not engine code.

`dumps/mixvoice-bucket3-helpers-trace.txt` holds the trace.

**Sample pass (pointer table).** 0x279290 reads one qword per frame (`[r14]`,
then `add r14, 8`), reads the four doubles of the second window half (`[r13]`,
then `add r13, 0x20`), and reads the fraction again (`add r12, 8`). It uses
`half = [+0xE4] >> 1` (0x279545) as its tap count:

- mono: `rsi = pointer - 2`, `rdi = pointer + 2`, 4-byte loads, both move by
  4 bytes per tap;
- stereo: `rsi = pointer - 4`, `rdi = pointer + 4`, 8-byte loads, both move by
  8 bytes per tap.

It converts 16-bit samples to float, multiplies them by the window vectors and
writes one `f32` per frame per channel: 4 bytes for mono (`movss [r11]`,
`add r11, 4` at 0x2794C4/0x2794C9 and 0x279E28/0x279E2D) and 8 bytes for
stereo (`movlps qword [r11]`, `add r11, 8` at 0x279985/0x279989 and
0x27A2BD/0x27A2C1). The caller's `count * 4 * channels` advance matches this.
The `+0x148` pointer is therefore a raw source-sample pointer, not a staging
index: for a direct frame it is `[+0x40] + (f << shift)`, for a staged frame
it is the `+0x110` pivot.

The four second-table sample passes are one level deeper: 0x27BAF0 calls
0x27B8F0, 0x27C730 calls 0x27C550, 0x27C120 calls 0x27BF20 and 0x27CD30 calls
0x27CB60 for the taps.

A second copy of this loop exists at 0x27F790. It has its own prologue and one
caller (0x8E38A0), stages frames the same way, and calls `[+0xF0]` at 0x27F8FC
and 0x27F98F. It is not part of 0x27EB90.

### 4.11 The `+0xF8` stretch object

0x27D4F0 is the only caller of 0x277F60:

```
if [+0x78] == 0: return
arg1 = 0 if [+0x38] == 2 else 1
arg2 = [+0xA0]
xmm2 = float([source+0x54])
xmm3 = float([[+0xB8] + 8])
stack = (arg1, float constant, 0x2B2A, 0)
[+0xF8] = 0x277F60(...)
```

0x277F60 first calls 0x277C60. That body resolves six UTF-16 entry points
through 0x235F0: `LoadShared...`, `ElPro_CreateInstance`,
`ElProDirect_CreateInstance`, `ElProV3_CreateInstance`,
`ElProV3Direct_CreateInstance` and `ElResampleSource_Create...`. Those are the
public entry points of a licensed time-stretch and resample SDK. 0x277F60
forwards the call to one of those pointers and returns its object.

The object's vtable therefore belongs to that SDK, not to this image.
`[+0xF8]` vtable +0x20 (called at 0x27EE55 and 0x27EEBE before dispatch) and
+0x18 (called at 0x926E27 with the current time) are SDK methods. Their bodies
are not in `reference-engine.dll`, so static disassembly cannot read them.
The construction site, the `+0x78` gate and both call sites are proven. The
method bodies are a hard limit of this binary, not a missing read.

The `+0xF8` object is also the gate and the target of the stretch-parameter
update in section 4.5.3. 0x27DAE0 skips when `+0xF8` is zero and otherwise
calls vtable +8 with the speed, rate and third rate argument.

## 5. Shared init/bind helper 0x927100

This helper is called by GenPlug slot 0 and Hybrid slot 0. `tools/xref.py` finds
exactly those two callers (0x9285F0 and 0x928810). It returns a success flag.

Call order:

1. Save `[self+0x280]` (float). Call 0x9275B0(self) and store the returned float
   back at `+0x280`.
2. If `[self+0x237] != 0`, convert `+0x280` to an int with 0xC660, store it at
   `+0x6C`, and use `&self+0x64` as the record pointer. Otherwise use
   `&self+0x278`.
3. Read `owner = [self+0x260]`. Call 0xF2E7B0(owner, &local) to get an object.
4. Call the local object's `vtable+0x20` method. The body does not test the
   local pointer before this call. If the result is non-null, call
   0xF2D240(owner), then call its `vtable+0x48` method with `(&record, self)`,
   store the return at `[self+0x14]`, and call 0xF2DE40(owner).
5. Restore `[self+0x280]`, convert it with 0xC660, and store the int at
   `+0x6C`.
6. Call 0x1A770(&local).
7. Return `[self+0x14] != -1`.

Working label: **bind/register**. This is behaviour, not a recovered API name.
The call at step 4 is the only place in these bodies that writes `+0x14`.

## 6. Field map

Only fields read or written by the bodies above are listed. A blank working
name means the value is observed but its role is not named.

| Offset | Width | Observed use | Working name |
|--------|-------|--------------|--------------|
| +0x0C | qword | cleared by slot 8; 0x9248AB sets it to `[[self+0x260]+0x330]`; Hybrid/AudioClip copy five send-level envelopes from it; AudioClip passes it to 0x27DDA0 | `TChanWAVSample` pointer |
| +0x14 | qword | slot 8 sets -1; 0x927100 stores the bind result; success is `!= -1` | bind handle |
| +0x28 | dword | Hybrid sets 0 | |
| +0x2C | dword | Hybrid sets 0 | |
| +0x38 | dword | 0x27D4F0 compares it with 2 to pick the first stretch argument | |
| +0x64 | record | init passes `&+0x64` to the bind method | |
| +0x6C | dword | init stores a converted int | |
| +0x78 | qword | 0x27D4F0 skips the stretch object when zero; 0x27EF36 tests it | stretch settings/source |
| +0x8C | dword | slot 8 clears | |
| +0xA0 | byte | channel count (1 or 2) for the callback index and the stretch argument | |
| +0xA1 | byte | plane index (0 or 1) into the callback table | |
| +0xA8..+0x15B | 5 x 0x24 | five send-envelope states filled by 0x5CE230 from the sample at `+0x0C` | send-envelope states |
| +0xB8 | qword | 0x27D4F0 reads dword +8 for the stretch rate argument | clock/sample |
| +0xD8 | dword | Hybrid tests `> 1` to choose 1 or 2 for +0x230 | |
| +0xE8 | dword | 0x27D360 stores the new mode | saved mode |
| +0xF0 | qword | 0x27D360 selects it from a table; called at 0x27F61D/0x27F6DC and 0x27F8FC/0x27F98F | copy callback |
| +0xF8 | qword | set by 0x27D4F0 only when +0x78 is non-zero; vtable +0x18/+0x20 called | stretch object |
| +0x15C | dword | Hybrid stores a signed byte-table value; tests `> 0` for +0x234 | |
| +0x1C8 | dword | slot 8 sets -1 | |
| +0x1CC | dword | slot 8 clears; Hybrid tests | |
| +0x208 | qword | slot 8 clears | |
| +0x228 | dword | Hybrid sets 1; tests before +0x274 | |
| +0x22C | dword | slot 8 clears 0; GenPlug sets 1; AutomationClip sets -1 | voice kind (candidate) |
| +0x230 | dword | Hybrid sets 1 or 2 | |
| +0x234 | byte | Hybrid sets `+0x15C > 0` | |
| +0x235 | byte | Hybrid stores an unsigned byte-table value | |
| +0x236 | byte | slot 8 clears | |
| +0x237 | byte | init branches on it | |
| +0x238 | byte | slot 8 clears | |
| +0x23C | dword | slot 8 clears | |
| +0x240 | byte | slot 8 sets 1 | |
| +0x25C | dword | slot 8 clears | |
| +0x260 | qword | cleared by slot 8; 0x92486B stores `[descriptor+0x14]`; all constructors and slot 10 read it | channel pointer (TChannel family) |
| +0x274 | dword | Hybrid writes 0x7FFFFFFE on a branch not taken here | |
| +0x278 | record | init uses `&+0x278` when +0x237 is 0 | |
| +0x280 | float | init saves, replaces and restores it; converted to +0x6C | |
| +0x2A8 | qword | Hybrid/AudioClip store the selected table entry | selected entry |
| +0x2B0 | record >= 0x30 | 0x5774F0 writes defaults; 0x5CE230 fills part of it | send/route record |
| +0x2E0 | dword | Hybrid/AudioClip set 0 | |
| +0x2E4 | dword | Hybrid/AudioClip set 0 | |
| +0x2E8 | qword | slot 15 allocates a new voice instance, stores a 0x27D070 result there; slot 0 reads and configures it | `TResampler` pointer |
| +0x370 | dword | AutomationClip sets 0x7FFFFFFF | |
| +0x374 | qword | AutomationClip sets 0 | |
| +0x37C | double | AutomationClip stores the result of `[r13.vtable+0x28]` | |
| +0x384 | qword | AutomationClip copies `[rdx+0x50]` | |

Fields of the object at `[self+0x260]` used here:

| Offset | Width | Use |
|--------|-------|-----|
| +0x160 | dword | slot 10 compares it with 3 |
| +0x180 | int | index for the two byte tables used by Hybrid |
| +0x2D7 | byte | selector for the table at 0x12B1098 |
| +0x2F0 | dword | Hybrid uses its sign and absolute value |
| +0x330 | qword | `TChanWAVSample` created by 0xBE4570; the voice copies it to `+0x0C` |
| +0x360 | qword | AutomationClip calls its `vtable+0x28` |
| +0x794 | dword | 0x92496D reads it as the argument to 0x263B80 |

Fields of the `TChanWAVSample` at `[self+0x0C]`:

| Offset | Width | Use |
|--------|-------|-----|
| +0x4C | byte | channel count; 0x2903C0 writes it and 0x27DDA0 reads it |
| +0x4D | byte | format code; same path |
| +0x170..+0x48F | 5 x 0xA0 | send-level envelope records; 0x5CE230 reads +0x00, +0x04, +0x0C, +0x58, +0x5C and +0x60 | send-level envelopes |
| +0x490..+0x497 | 8 bytes | zero at ctor/init/0x5CE860; no reader or writer found | alignment tail (candidate) |

The record at `+0x2B0` is at least 0x30 bytes. 0x5774F0 writes seven dwords;
0x5CE230 writes:

```
+0x00 = 0
+0x04 = 0
+0x08 = [source+0x60]
+0x0C = 0, 1, 2 or 3 (state)
+0x10 = 0.0f or 1.0f
+0x14 = copy of +0x10
+0x18 = 0
+0x1C = 0
+0x20 = 0
```

0x5CE230 reads `[source+0x58]`, `[source+4]`, the byte bit 4 at `[source]`,
`[source+0x0C] == 100`, `[source+0x5C]`, `[source+0x60]` and writes the record.
The five send-envelope states at `+0xA8` share the same 0x24-byte shape.

## 7. Call order in one view

```
GenPlug:
  base slot 0 -> kind = 1 -> 0x927100 -> out = al

Voice setup 0x924820:
  [voice+0x260] = [descriptor+0x14]      ; channel
  [voice+0x0C] = [channel+0x330]         ; TChanWAVSample

Channel init 0xBE4570:
  release [channel+0x330] -> 0x5CE5C0(class ref 0x5CE550)
  -> [channel+0x330] = new TChanWAVSample
  0x5CE5C0 -> 0x290030 base init
  -> five 0x5CE0A0 records at +0x170 + i*0xA0

Hybrid:
  base slot 0 -> 0x927100 -> [false: return] -> selected entry
  -> 0x5774F0 record defaults -> +0x2E8 config -> 0x27D360
  -> five 0x5CE230 copies from TChanWAVSample +0x170
  -> +0x230/+0x15C/+0x235 -> 0x2A0250 -> out = 1

Hybrid/AudioClip slot 15:
  classref -> 0x10320 -> 0xF960/0xFB40 -> new voice instance
  -> class ref [0x2788B8] = 0x278980 -> 0x27D070(..., 1)
  -> TResampler at [instance+0x2E8]
  -> [obj+0xB8] -> base slot 15 -> instance
  AudioClip also sets [instance+0x39C] = 1.0

0x27D360 (resampler setup):
  mode -> 0x27D270 -> +0x108 allocation, +0x118 size, +0x110 write ceiling
  -> +0xF0 table 0xFE6F08; 0x27D440 also handles +0xF8

AudioClip slot 13 (0x926B90):
  self+0x2E8 -> 0x27EB90(buffer, output, count, 1)
  -> dispatch [+0x48]: 1 -> 0x27DFE0 (word)
                       2 -> 0x27E1F0 (dword; empty/default)
                       other -> 0x27E3F0 (qword; 3 = loaded 32-bit stereo)
  -> [+0xF8] vtable+0x20 before dispatch (0x27EE55/0x27EEBE)
  -> per chunk: [+0x140][k] = fraction, [+0x148][k] = pointer or +0x110 pivot
  -> call [buffer+0xF0](buffer, out, chunk_count) at 0x27F61D/0x27F6DC
  -> after 0x27EB90: if [buffer+0xF8] != 0, [object.vtable+0x18]

0x27F790 (separate function, caller 0x8E38A0):
  same two tables, same callback, called at 0x27F8FC and 0x27F98F

0x927100 (bind):
  save +0x280 -> 0x9275B0 -> 0xC660 -> 0xF2E7B0(owner)
  -> object.vtable+0x20 -> 0xF2D240(owner)
  -> object.vtable+0x48(record, self) -> +0x14
  -> 0xF2DE40(owner) -> restore +0x280 -> 0xC660
  -> return +0x14 != -1
```

The direct sample accesses are 0x27DFE0, 0x27E1F0 and 0x27E3F0, reached from
AudioClip slot 13 through 0x27EB90. 0x27D360 configures the buffer but does not
render. 0x27D360 selects the `+0xF0` callback from the tables in section 4.10.
The two `+0xF8` method bodies are outside this image: they belong to the
time-stretch SDK object created in section 4.11. Vtable `+0x20` runs before the
sample dispatch, vtable `+0x18` after 0x27EB90 returns.

## 8. What is proven, what is open

Proven:

- The six classes, their units, sizes, parent links and class refs.
- The 17-slot table and every slot address in the matrix.
- Base slots 4-16: six empty, two 0.0 returns, two 0 returns, one 13-field
  clear, one mode return, one setup/cleanup path.
- The GenPlug and Hybrid slot-0 call order, including the five-record envelope
  copy loop.
- The static path proves the object at `+0x0C` is a `TChanWAVSample`: class
  ref 0x5CE550, 1176 bytes, unit `Instruments`, parent `TWAVSample`, three
  virtual slots and constructor 0x5CE5C0. 0x9248AB sets it from
  `[[+0x260]+0x330]`; the channel init 0xBE4570 creates that object; 0x5CE5C0
  fills five 0xA0-byte records at `+0x170`; 0x170 + 5*0xA0 = 0x490, eight
  bytes before the instance end.
- The live object at `[channel+0x330]` is `TChanWAVSample`: VMT RVA 0x5CE550,
  class name `TChanWAVSample`, and `[0x5CE488]` all match in 45 AudioClip
  constructors over 8 samples (4.5.2.1).
- The five `+0x170` records have an envelope shape; the working name is
  send-level envelopes (4.5.2.2). 0x5CDE60 computes four stage coefficients
  and three points; 0x5CE230 copies each into a 0x24 voice state. Record 1 is
  active at 1.0; the other four are idle at 0.0 in all 45 traced voices.
- The `+0x490..+0x497` tail is zero at construction, channel init and the
  0x5CE860 call, and no sample-code access was found; it is an alignment tail
  (candidate, 4.5.2.3).
- The object at `+0x260` is channel-shaped: 0x924863 stores
  `[descriptor+0x14]` and 0x92496D reads `+0x794`, inside the 0x798-byte
  `TChannel`. The exact class may be `TChannel` or its `TPublicChannel`
  descendant; no class ref was read.
- The shared 0x927100 bind call order and its `+0x14` success test.
- The table base 0x12B1098 and the selector at `owner+0x2D7`.
- The 0x2B0 and 0x24-byte send-envelope state layouts.
- The two `+0x2E8` store instructions (0x92873F, 0x928C3F), the 0x10320 ->
  0xF960/0xFB40 allocation, and the 0x27D070 initializer field list.
- The `+0x2E8` object is a `TResampler`: class ref 0x278980, 352 bytes, unit
  `DSP_Resample`, parent `TElastiqueResampleSourceInputProvider`, one virtual
  slot at 0x27D580. 0x27D070 is its constructor; all six callers load the
  class ref from 0x2788B8, and both voice slot-15 bodies store the result at
  `+0x2E8`.
- The four `TResampler` doubles at `+0x18`-`+0x30` are the stretch-parameter
  cache (4.5.3). 0x27DAE0 is their only reader found in the class, has one
  direct caller 0x9278D0, and 0x27DDA0 resets three of them on a source
  change.
- 0x27D360 -> 0x27D270 buffer setup and the 0x27D440/0x27D4C0/0x27D4F0
  hand-off; the bodies read here have no sample access.
- AudioClip slot 13 (0x926B90) passes `[self+0x2E8]` to 0x27EB90 with an output
  pointer and a global count, then calls `[buffer+0xF8]` slot +0x18 after the
  copy.
- 0x27EB90 dispatches on `[buffer+0x48]` to 0x27DFE0/0x27E1F0/0x27E3F0, and
  calls `[buffer+0xF0]` with the chunk count at 0x27F61D and 0x27F6DC. The
  call at 0x27F8FC belongs to the separate function 0x27F790.
- Every bucket-3 slot reads `[+0x140]` and `[+0x148]` once and pairs frame `k`
  of both tables: fraction at stride 8, pointer at stride 8, from index 0 of
  each chunk. Pass 1 consumes the fraction; pass 2 consumes the pointer.
- The bucket-3 window pass turns `f` into four doubles with `pi/2`,
  `pi/mode` and `+0x128`; the sample pass reads 16-bit samples around the
  `+0x148` pointer and writes one `f32` per frame per channel: 4 bytes mono,
  8 bytes stereo.
- The `+0x140` allocation is `count4 * 0x50`: `count4 * 8` fractions,
  `count4 * 8` pointers and `count4 * 0x40` scratch (`0x27EC73`). The callback
  uses the exact `count`, so the second window half starts at
  `+0x150 + count * 0x20`.
- The first source sample reads are 0x27E07A (word), 0x27E288 (dword) and
  0x27E48C (qword); the first source-data writes are 0x27E07F, 0x27E28C and
  0x27E490. The zero-pad branches write zero at 0x27E05B, 0x27E2AF and
  0x27E46B for frames outside the range; the in-range path always reads the
  source (0x27E0CC, 0x27E2D7, 0x27E4DC). The copy fills backwards from the
  `+0x110` write ceiling.
- 0x27EB90 calls `[buffer+0xF8]` vtable +0x20 at 0x27EE55 (when
  `[buffer+0xA0] == 1`) or 0x27EEBE (otherwise), stores the returned double at
  `[buffer+8]`, and calls a global mix pointer at 0x27EEF0 on the second path.
- The empty sample object sets `+0x48` to 2: 0x291EC0 calls 0x2903C0 with
  2 channels and format 0, and 0x27D440 writes the result at 0x27D47D. This
  selects 0x27E1F0; read 0x27E288, write 0x27E28C.
- The loaded sample path sets format 1. 0x87CAA0 calls 0x2903C0 with the source
  channel count and format 1 at 0x87CB8D-0x87CB95, then calls 0x294AD0 at
  0x87D57C. 0x294AD0 allocates 4 bytes per sample at 0x294E8E and keeps format
  1 at 0x294FB5-0x294FB8. For two channels, `+0x48 = 3`, selecting 0x27E3F0;
  read 0x27E48C, write 0x27E490. The source identity is runtime-proven
  (4.8.1); the 2-channel format-1 body ran at runtime in 4.8.2.

Open:

- The API names of slots 4-16. The table gives addresses and behaviour, not
  names.
- The full field layout of the 688/760/960/920-byte objects.
- The exact class at `+0x260`: `TChannel` (0xBDDE58, 0x798 bytes) or
  `TPublicChannel` (0xBDE1D8, 0x8A8 bytes). The field layout matches the
  `TChannel` base, but no class ref was read.
- The target bus or parameter of each of the five send-level envelope
  records. The record shape and the active record 1 are proven; the image does
  not name the five targets.
- What writes the rest of the bind record. `+0x0C` is proven in section 4.5.2.
- The API name of the slot 15 factory/initializer. It runs on the new instance,
  but its public name is not recovered.
- The `+0xF8` object's vtable +0x20, +0x18 and +8 bodies. The object comes from
  a licensed time-stretch SDK, so the bodies are outside this image.
- The source fields that feed the 0x9278D0 stretch arguments: `[voice+0x294]`,
  `[voice+0x158]`, `[channel+0x2E8]`, `[channel+0x6F4]`, `[channel+0x324]` and
  `[voice+0x39C]`. Their use is proven; their names are not.
- Whether the three copy widths are source formats, destination formats, or
  channel packing. The accesses and widths are proven; the format names are
  not.
- The meaning of the byte at `+0xE0`.
- The API name of the `TResampler` virtual slot 0x27D580. It reads the loop
  window and the channel count, but the method name is not recovered from
  the image.
- What the `.bss` object at `+0xB8` (0x11E9780) supplies.
- The DSP name of the bucket-3 window. The four doubles and the constants are
  read, but the kernel is a candidate windowed interpolator, not a named API.
- Why the `+0x274` branch exists; this path sets `+0x228 = 1` before the test.

## 9. Rust translation

`crates/rustdaw-mixer` mirrors the documented layer with safe Rust:

- `layout`: five class sizes and refs, all 17 slots, `Slot` bounds.
- `voice`: exact raw byte image, slot-8 reset, GenPlug/Hybrid/AudioClip/
  AutomationClip setup, slot-10 mode.
- `records`: 0x24-byte send-envelope states with the `0x5CE230` branches, and
  the 0x30-byte route record.
- `buffer`: format table, `+0x48` shift, allocation/ceiling geometry, the
  word/dword/qword per-frame copy with the range clamp and out-of-range zero
  pad, and the `+0xF0` callback bucket/index selection.
- `resampler`: the `TResampler` class record and the `0x27D070` constructor
  defaults.
- `chan_sample`: the `TChanWAVSample` class record, the five `0xA0`-byte
  send-level envelope records at `+0x170`, and the copy into `HybridInit`.
- `callback_tables`: the bucket-3 table contract: `table_layout`,
  `CallbackTables`, `BUCKET3_CALLBACKS` and the eight helper pairs.

The crate has unit tests for the class/slot tables, the slot-8 reset, the
documented initializer fields, the send-envelope/route records and the buffer geometry.
The slot-15 factory and the shared bind helper remain open. The loaded
format-1 body is runtime-confirmed (4.8.2).

## 10. Reproduction

```bash
ENGINE=/c/Users/user/RustDAW/reference/reference-engine.dll
BORER=C:/Users/user/AppData/Local/Programs/borer/borer.exe
"$BORER" fieldrefs reference/reference-engine.dll 0x2E8
py -3 tools/disp_refs.py "$ENGINE" 0x2e8 --rva 0x920000 0x930000
py -3 tools/disasm_at.py "$ENGINE" --rva 0x92BA00 --count 8
py -3 tools/disasm_at.py "$ENGINE" --rva 0x924690 --count 20
py -3 tools/disasm_at.py "$ENGINE" --rva 0x92BCD0 --count 20
py -3 tools/disasm_at.py "$ENGINE" --rva 0x9245E0 --count 80
py -3 tools/disasm_at.py "$ENGINE" --rva 0x9285F0 --count 60
py -3 tools/disasm_at.py "$ENGINE" --rva 0x928810 --count 160
py -3 tools/disasm_at.py "$ENGINE" --rva 0x927100 --count 60
py -3 tools/disasm_at.py "$ENGINE" --rva 0x928700 --count 70
py -3 tools/disasm_at.py "$ENGINE" --rva 0x928C00 --count 80
py -3 tools/disasm_at.py "$ENGINE" --rva 0x10320 --count 20
py -3 tools/disasm_at.py "$ENGINE" --rva 0xF960 --count 40
py -3 tools/disasm_at.py "$ENGINE" --rva 0xFB40 --count 80
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27D070 --count 80
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27D580 --count 40
py -3 tools/rtti_map.py "$ENGINE" --class TResampler
py -3 tools/rtti_map.py "$ENGINE" --class TElastiqueResampleSourceInputProvider
py -3 tools/xref.py "$ENGINE" callers 0x27D070
py -3 tools/disasm_at.py "$ENGINE" --rva 0x924820 --count 120
py -3 tools/disasm_at.py "$ENGINE" --rva 0xBE4570 --count 40
py -3 tools/disasm_at.py "$ENGINE" --rva 0x5CE5C0 --count 50
py -3 tools/disasm_at.py "$ENGINE" --rva 0x5CE0A0 --count 30
py -3 tools/rtti_map.py "$ENGINE" --class TChanWAVSample
py -3 tools/rtti_map.py "$ENGINE" --class TWAVSample
py -3 tools/xref.py "$ENGINE" callers 0x5CE5C0
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27D360 --count 80
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27D270 --count 100
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27D440 --count 80
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27D4C0 --count 30
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27D4F0 --count 60
py -3 tools/disasm_at.py "$ENGINE" --rva 0x277F60 --count 200
py -3 tools/disasm_at.py "$ENGINE" --rva 0x926B90 --count 170
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27EB90 --count 130
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27DFE0 --count 90
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27E1F0 --count 100
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27E3F0 --count 90
py -3 tools/disasm_at.py "$ENGINE" --rva 0x279530 --count 100
py -3 tools/disasm_at.py "$ENGINE" --rva 0x279230 --count 40
py -3 tools/disasm_at.py "$ENGINE" --rva 0x279290 --count 130
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27F790 --count 150
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27D900 --count 50
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27DAE0 --count 130
py -3 tools/disasm_at.py "$ENGINE" --rva 0x9278D0 --count 200
py -3 tools/xref.py "$ENGINE" callers 0x27DAE0
py -3 tools/xref.py "$ENGINE" callers 0x927100
py -3 tools/xref.py "$ENGINE" callers 0x27F790
py -3 tools/xref.py "$ENGINE" callers 0x928700
py -3 tools/xref.py "$ENGINE" callers 0x928C00

# Offline render trace (a folder with one project, installed host data):
MSYS2_ARG_CONV_EXCL='*' py -3 tools/trace-audioclip-source.py --seconds 20 \
  --host-arg /R --host-arg /Ewav --host-arg '/F<one-project-folder>'

# Bucket-3 helper targets (same render switches):
MSYS2_ARG_CONV_EXCL='*' py -3 tools/trace-bucket3-helpers.py --seconds 12 \
  --host-arg /R --host-arg /Ewav --host-arg '/F<one-project-folder>'

# TChanWAVSample live class ref, five record states and +0x490 tail:
MSYS2_ARG_CONV_EXCL='*' py -3 tools/trace-chan-sample.py --seconds 12 \
  --host-arg /R --host-arg /Ewav --host-arg '/F<one-project-folder>'
```

The render command needs a folder with one `.flp`; `/R` writes the WAV into
that folder. On Windows, `MSYS2_ARG_CONV_EXCL='*'` keeps the `/R` and `/Ewav`
slashes. The Borer command lists 485 sites and no 0x92xxxx result. The `disp_refs.py`
command lists the two writes at 0x92873F and 0x928C3F plus the reads.

Dumps:

| File | Content |
|------|---------|
| `dumps/mixvoice-classes.txt` | all five class records and slot lists |
| `dumps/mixvoice-tmixvoice.txt` | `TMixVoice` class record |
| `dumps/mixvoice-bodies.disasm.txt` | base slots 0-3 and two subclass slot-0 bodies |
| `dumps/mixvoice-base-and-init.disasm.txt` | base slots 4-16, Hybrid/GenPlug slot 0 and helpers |
| `dumps/mixvoice-2e8-writer.disasm.txt` | slot 15 writers, 0x10320/0xF960/0xFB40 allocator, 0x27D070 initializer, wrappers |
| `dumps/mixvoice-buffer-27d360.disasm.txt` | 0x27D360/0x27D270 buffer setup, 0x27D440/0x27D4C0/0x27D4F0 hand-off, 0x277F60 |
| `dumps/mixvoice-render-samples.disasm.txt` | AudioClip slot 13 0x926B90, 0x27EB90 dispatch, 0x27DFE0/0x27E1F0/0x27E3F0 sample copy |
| `dumps/mixvoice-48-resolution.disasm.txt` | 0x2903C0 setter, 0x291EC0 empty 2/0, 0x87CAA0 loader format 1, 0x294AD0 32-bit format 1, 0x27DDA0 source reads, 0x27D440 write, table 0xFE881B |
| `dumps/mixvoice-resampler-class.txt` | TResampler class record, class-ref slot 0x2788B8, constructor 0x27D070, six call sites, slot 0x27D580 |
| `dumps/mixvoice-chan-sample.disasm.txt` | TChanWAVSample class record, 0x924820 `+0x0C` setter, 0xBE4570 channel init, 0x5CE5C0 constructor, 0x5CE0A0 record init, 0x5CDE60 finalizer, 0x928810 five-record copy loop, 0x5CE230; live class ref, five record states and +0x490 tail |
| `dumps/mixvoice-callback-tables.disasm.txt` | bucket-3 callbacks 0x279530/0x279E90/0x2799F0/0x27A330/0x27BC70/0x27C8B0/0x27C2A0/0x27CEB0, the window and sample passes (0x279230/0x279290 mono, 0x2796F0/0x279750 stereo, 0x27B800/0x27BAF0 second table), the 0x27EB90 table writers and callback calls, 0x27F790, and the 0x120/0x128 constants |
| `dumps/mixvoice-format1-trace.txt` | command-line render: an AudioClip voice with a 2-channel format-1 source set `+0x48 = 3`, called 0x27EB90 at 0x926C26, returned to 0x926C2B, and ran 0x27E3F0 (200 hits, the body hook cap) |
| `dumps/mixvoice-bucket3-helpers-trace.txt` | command-line render: the bucket-3 slots resolve to `dsp_ippv2_x64.dll` exports `ippsSin_64f_A50` (`+0x1056310`) and `ippsThreshold_LT_64f_I` (`+0xC22A10`); 2,332 logged calls each |

## 8. Channel strip

`TChannel` is the reference channel class: 1944 bytes, 54 virtual slots, unit
`Channels`, parent `TChanPlugin`; `TPublicChannel` is 2216 bytes with the same
slot count. The recovered published-field literals name `volume`, `pan`,
`mute` and `solo`. Their exact byte offsets are not recovered, so the Rust
`ChannelStrip` is a behaviour model, not a memory image.

The strip runs its `InsertChain` first, then applies a balance pan, the linear
fader and mute/solo gating. Center pan keeps both channels at unity; hard left
or right removes the opposite channel. A strip is audible when it is not muted
and either no strip is soloed or it is soloed. The mixer owns the `any_solo`
flag. The tests cover center and hard pan, +6 dB gain, mute, solo, checked
ranges, insert latency and a lane render.

## 9. Sends and returns

The five 0xA0 send-level envelopes in `TChanWAVSample` and the five 0x24-byte
voice send states give the send count. The bus names are not recovered.
`SendBank` keeps those five slots, chooses a pre- or post-fader tap, and adds
the scaled block to an `AuxBus`. The return applies its own gain and mute.
Tests cover both taps, return gain/mute, the send limit, bad levels, missing
buses and a shape mismatch before any bus is changed.

## 10. Signal routing matrix

The 0x30-byte route record at voice `+0x2B0` proves a per-voice route, but no
port list is recovered. `RoutingMatrix` models the flexible patchbay separately:
explicit input and output ports, an optional signed gain per connection, and a
sum at each output. Invalid ports, gains, port counts and shapes are rejected
before an output block is cleared. Tests cover split, sum, gain, disconnect and
clear.

## 11. Master bus

`TAudioMixer` is 64 bytes with 7 slots and class ref `0x155978`; `TMixerIntf`
and `TMixerImplementation` are the interface and implementation shells. The
master path ends in the lookahead limiter (`DSP_Lookahead`, safety literal
`0.2 dB limiter safety`, RVA `0x01063581`). `MasterBus` sums every input into
one fixed block, applies the output gain, then runs the existing
`rustdaw_effects::Limiter`. Bypass removes its 96-sample latency. Tests cover
summing before gain, the ceiling under a loud sum, bypass, latency and shape
checks before the output is cleared.

## 12. Metering

`TAudioMixer` owns the mixer meter path; `TWAVVolumeter` is the separate
waveform volume meter. `Meter` keeps four fixed channels: per-block peak and
RMS, peak hold since reset, and integrated loudness. The loudness path applies
a K-weighting pre-filter (1.681 kHz +4 dB shelf and 38 Hz high-pass, RBJ
coefficients at the meter rate), sums the channel mean squares and reports
`-0.691 + 10 log10(sum)`. Gating is not implemented, so the value is
approximate. A full-scale stereo 1 kHz tone reads about 0 LUFS; tests cover
peak, RMS, hold, reset, silence and shape checks.
