# Mixer voices — class inventory, slots and field map

Scope: `Mixer.Voices`. This note now covers the five classes, all 17 slot
addresses, the base slot bodies 4-16, the Hybrid/GenPlug constructors and the
fields those bodies touch, and the slot 15 writer of `+0x2E8`. It does not
contain a sample renderer yet.

Addresses are RVAs in `FLEngine_x64.dll` (preferred base 0x400000). The living
review map is in `code-review-graph.md`.

## 1. Classes

All five classes are in unit `Mixer.Voices`. They share a 17-slot virtual
table; four derive from `TMixVoice`.

| Class | Class ref | Size | Parent | Slots |
|-------|-----------|------|--------|-------|
| `TMixVoice` | 0x920DE8 | 688 | `TObject` | 17 |
| `TMixVoiceHybrid` | 0x921678 | 760 | `TMixVoice` | 17 |
| `TMixVoiceGenPlug` | 0x921140 | 688 | `TMixVoice` | 17 |
| `TMixVoiceAudioClip` | 0x921498 | 960 | `TMixVoice` | 17 |
| `TMixVoiceAutomationClip` | 0x920F88 | 920 | `TMixVoice` | 17 |

The class map gives 0 published properties for each class, so the field names
are not available from RTTI. The sizes are the Delphi instance sizes.

## 2. Slot map

| Slot | `TMixVoice` | `Hybrid` | `GenPlug` | `AudioClip` | `AutomationClip` |
|------|-------------|----------|-----------|-------------|------------------|
| 0 | 0x9285E0 | 0x928810 | 0x9285F0 | 0x928D30 | 0x928630 |
| 1 | 0x924E90 | 0x924E90 | 0x924E90 | 0x924EE0 | 0x924ED0 |
| 2 | 0x924EA0 | 0x924EA0 | 0x924EA0 | 0x924EA0 | 0x924EA0 |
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
| 13 | 0x924EB0 | 0x928A10 | 0x924EB0 | 0x926B90 | 0x924EB0 |
| 14 | 0x924EC0 | 0x928BE0 | 0x924EC0 | 0x927030 | 0x924EC0 |
| 15 | 0x9245E0 | 0x928700 | 0x9245E0 | 0x928C00 | 0x9245E0 |
| 16 | 0x92BD40 | 0x92BD40 | 0x92BD40 | 0x92BD60 | 0x92BD40 |

Shared entries are real evidence of the inheritance. Slot 2 is the same in all
five classes. Slots 0, 1, 3-16 have at least one override. The base class does
not define a pure-virtual table; most base slots are defaults.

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
   This initialises five send records.
10. The source sets `[self+0x274] = 0x7FFFFFFE` only when `[self+0x228] == 0`,
    `[[self+0x0C]+0x214] == 0` and `[self+0x1CC] == 0`. Step 8 just set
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
record, five send records and the buffer/mode fields.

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

1. If `dl != 0`, call 0x10320(self, dl). 0x10320 calls `[self-0x30]`. For
   both classes that entry is 0xF960. It reads the size at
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
qword [obj+0x18] = 1.0
qword [obj+0x20] = -1.0
qword [obj+0x28] = -1.0
qword [obj+0x30] = 0.5
dword [obj+0x100] = 0
return obj
```

Direct callers of the two slot 15 bodies:

- 0x92BDE0 loads class ref 0xD21678, calls 0x928700(..., 1).
- 0x92BD80 loads class ref 0xD21498, calls 0x928C00(..., 1).

Both callers are 23-byte factory/initializer wrappers (candidate API name);
`tools/xref.py` finds no direct caller of either wrapper. The instance path is
proven by the 0x10320 allocation; the role of the object at `+0x2E8` is still a
candidate.

### 4.6 0x27D360 is buffer configuration, not render

Hybrid slot 0 calls 0x27D360(`[self+0x2E8]`, mode). The body maps the mode to
1, 3, or the capped mode value and calls 0x27D270. It then copies `+0xE4` to
`+0xE8` and selects a qword from the table at 0xFE6F08 into `+0xF0`. The index
uses the mode and the two bytes at `+0xA0`/`+0xA1`.

0x27D270 is the buffer allocation/update body:

- it stores the new mode at `+0xE4` and, for modes of 7 or more, derives
  `+0x120` and `+0x138` through 0x23A590 and 0xBBA0;
- calls 0x27D200, which sets the four cursor fields `+0xC0`, `+0xC8`, `+0xD0`
  and `+0xD8`;
- computes a byte size from `2 * mode << [self+0x48]`, rounds it to 32 bytes,
  reallocates `+0x108` with 0x9440/0x9410 when needed, and updates `+0x118`
  and the end pointer `+0x110`.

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
0x277F60) have no sample access. 0x27D360 is buffer setup, not the render entry.
The next links are the `+0xF0` table entry and the `+0xF8` auxiliary object;
both roles are candidates, and the sample loop is still open.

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
| +0x0C | qword | cleared by slot 8; Hybrid uses it as a pointer and reads `+0x170` and `+0x214` from it | channel/owner pointer (candidate) |
| +0x14 | qword | slot 8 sets -1; 0x927100 stores the bind result; success is `!= -1` | bind handle |
| +0x28 | dword | Hybrid sets 0 | |
| +0x2C | dword | Hybrid sets 0 | |
| +0x64 | record | init passes `&+0x64` to the bind method | |
| +0x6C | dword | init stores a converted int | |
| +0x8C | dword | slot 8 clears | |
| +0xA8..+0x15B | 5 x 0x24 | five send records filled by 0x5CE230 | send records |
| +0xD8 | dword | Hybrid tests `> 1` to choose 1 or 2 for +0x230 | |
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
| +0x260 | qword | cleared by slot 8; all constructors and slot 10 read it | owner/context pointer |
| +0x274 | dword | Hybrid writes 0x7FFFFFFE on a branch not taken here | |
| +0x278 | record | init uses `&+0x278` when +0x237 is 0 | |
| +0x280 | float | init saves, replaces and restores it; converted to +0x6C | |
| +0x2A8 | qword | Hybrid/AudioClip store the selected table entry | selected entry |
| +0x2B0 | record >= 0x30 | 0x5774F0 writes defaults; 0x5CE230 fills part of it | send/route record |
| +0x2E0 | dword | Hybrid/AudioClip set 0 | |
| +0x2E4 | dword | Hybrid/AudioClip set 0 | |
| +0x2E8 | qword | slot 15 allocates a new voice instance, stores a 0x27D070 result there; slot 0 reads and configures it | buffer/render object (candidate) |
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
| +0x360 | qword | AutomationClip calls its `vtable+0x28` |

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
The five send records at `+0xA8` are the same 0x24-byte shape.

## 7. Call order in one view

```
GenPlug:
  base slot 0 -> kind = 1 -> 0x927100 -> out = al

Hybrid:
  base slot 0 -> 0x927100 -> [false: return] -> selected entry
  -> 0x5774F0 record defaults -> +0x2E8 config -> 0x27D360
  -> five 0x5CE230 send records -> +0x230/+0x15C/+0x235
  -> 0x2A0250 -> out = 1

Hybrid/AudioClip slot 15:
  classref -> 0x10320 -> 0xF960/0xFB40 -> new voice instance
  -> qword [0x2788B8] -> 0x27D070(..., 1) -> [instance+0x2E8]
  -> [obj+0xB8] -> base slot 15 -> instance
  AudioClip also sets [instance+0x39C] = 1.0

0x27D360 (buffer setup):
  mode -> 0x27D270 -> +0x108 buffer, +0x118 size, +0x110 end
  -> +0xF0 table 0xFE6F08; 0x27D440 also handles +0xF8

0x927100 (bind):
  save +0x280 -> 0x9275B0 -> 0xC660 -> 0xF2E7B0(owner)
  -> object.vtable+0x20 -> 0xF2D240(owner)
  -> object.vtable+0x48(record, self) -> +0x14
  -> 0xF2DE40(owner) -> restore +0x280 -> 0xC660
  -> return +0x14 != -1
```

No body above writes audio samples. The path reaches send records and a
buffer object at `+0x2E8`; 0x27D360 configures it but does not render. The
render loop and the `+0xF0`/`+0xF8` uses are still open.

## 8. What is proven, what is open

Proven:

- The five classes, their units, sizes, parent links and class refs.
- The 17-slot table and every slot address in the matrix.
- Base slots 4-16: six empty, two 0.0 returns, two 0 returns, one 13-field
  clear, one mode return, one setup/cleanup path.
- The GenPlug and Hybrid slot-0 call order, including the five-send loop.
- The shared 0x927100 bind call order and its `+0x14` success test.
- The table base 0x12B1098 and the selector at `owner+0x2D7`.
- The 0x2B0 and 0x24-byte send record layouts.
- The two `+0x2E8` store instructions (0x92873F, 0x928C3F), the 0x10320 ->
  0xF960/0xFB40 allocation, and the 0x27D070 initializer field list.
- 0x27D360 -> 0x27D270 buffer setup and the 0x27D440/0x27D4C0/0x27D4F0
  hand-off; the bodies read here have no sample access.

Open:

- The API names of slots 4-16. The table gives addresses and behaviour, not
  names.
- The full field layout of the 688/760/960/920-byte objects.
- What writes `+0x0C` and the rest of the bind record. The shown bodies read
  them.
- The API name of the slot 15 factory/initializer. It runs on the new instance,
  but its public name is not recovered.
- How the `+0xF0` table entry and the `+0xF8` auxiliary object reach the render
  thread. The sample loop has not been read.
- The role of the object at `+0x2E8`; only its writes and buffer fields are
  proven.
- Why the `+0x274` branch exists; this path sets `+0x228 = 1` before the test.

## 9. Reproduction

```bash
ENGINE=/c/Users/user/RustDAW/reference/FLEngine_x64.dll
BORER=C:/Users/user/AppData/Local/Programs/borer/borer.exe
"$BORER" fieldrefs reference/FLEngine_x64.dll 0x2E8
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
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27D360 --count 80
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27D270 --count 100
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27D440 --count 80
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27D4C0 --count 30
py -3 tools/disasm_at.py "$ENGINE" --rva 0x27D4F0 --count 60
py -3 tools/disasm_at.py "$ENGINE" --rva 0x277F60 --count 200
py -3 tools/xref.py "$ENGINE" callers 0x927100
py -3 tools/xref.py "$ENGINE" callers 0x928700
py -3 tools/xref.py "$ENGINE" callers 0x928C00
```

The Borer command lists 485 sites and no 0x92xxxx result. The `disp_refs.py`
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
