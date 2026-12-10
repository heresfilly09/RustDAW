# Mixer voices — class inventory and slot map

Scope: the first `Mixer.Voices` note. This is an evidence baseline for the
voice classes, not a full DSP reading. Addresses are RVAs in
`FLEngine_x64.dll` (preferred base 0x400000).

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

## 3. Base bodies

`TMixVoice` slot 0 (0x9285E0) is only:

```
0x9285E0  mov byte ptr [r8], 0
0x9285E4  ret
```

`TMixVoice` slots 1, 2 and 3 (0x924E90, 0x924EA0, 0x925430) are bare `ret`.
The base class is a default implementation, not an abstract class. The base
slots 4-16 were not read; the two subclass initializers show real field setup.

## 4. Subclass initializers

`TMixVoiceAudioClip` slot 0 (0x928D30) is a constructor-like body with
`rcx`, `rdx` and `r8` inputs:

- calls 0x17934B2;
- indexes a table at 0x12B10A0 from `[rcx+0x260]` and byte `+0x2D7`;
- stores the selected entry at `+0x2A8`;
- calls 0x17934B9 with `+0x2B0`;
- sets `+0x2E0` to 0.

`TMixVoiceAutomationClip` slot 0 (0x928630) is also constructor-like:

- calls 0x1793386;
- sets `+0x22C` to 0xFFFFFFFF;
- takes `[rcx+0x260]` and reads `+0x360`;
- calls 0x179338D with `+0x2A8`;
- sets `+0x374` to 0;
- calls `[r13+0x28]` and stores the returned xmm0 at `+0x37C`;
- copies `[rsi+0x50]` to `+0x384`;
- sets `+0x370` to 0x7FFFFFFF and writes byte 1 to `[rdi]`.

These offsets are field evidence, not names. The calls are gates; their final
targets are recorded in `dumps/mixvoice-bodies.disasm.txt`.

## 5. Context from triage

The engine triage already tied this unit to the audio graph:

- RTTI strings give the unit `Mixer.Voices` and the five class names above.
- Imports include `dsound.dll` and `winmm.dll` (DirectSound and 20 MIDI/4 timer
  symbols).
- Strings include `Buffer length %dsmp (%dms)`, `Buffer length (DS)` and
  `Voices`.

This is context, not proof that these classes own the device buffer. The class
sizes and 17-slot tables are the direct evidence.

## 6. What is proven, what is open

Proven:

- The five classes, their units, sizes, parent links and class refs.
- The 17-slot table and every slot address in the matrix.
- The base class defaults: slot 0 writes one byte; slots 1-3 return.
- The two subclass slot-0 bodies and the field offsets listed above.

Open:

- The meaning of each of the 17 virtuals.
- The full field layout of the 688/760/960/920-byte objects.
- How a voice connects to a mixer channel, the audio device, and the render
  thread.
- The DSP path. No sample processing has been read yet.

## 7. Reproduction

```bash
ENGINE=/c/Users/user/RustDAW/reference/FLEngine_x64.dll
py -3 tools/rtti_map.py "$ENGINE" --class TMixVoice --slots 20
py -3 tools/rtti_map.py "$ENGINE" --class TMixVoiceHybrid --slots 20
py -3 tools/rtti_map.py "$ENGINE" --class TMixVoiceGenPlug --slots 20
py -3 tools/rtti_map.py "$ENGINE" --class TMixVoiceAudioClip --slots 20
py -3 tools/rtti_map.py "$ENGINE" --class TMixVoiceAutomationClip --slots 20
py -3 tools/disasm_at.py "$ENGINE" --rva 0x928D30 --count 40
py -3 tools/disasm_at.py "$ENGINE" --rva 0x928630 --count 40
```

Dumps:

| File | Content |
|------|---------|
| `dumps/mixvoice-classes.txt` | all five class records and slot lists |
| `dumps/mixvoice-tmixvoice.txt` | `TMixVoice` class record |
| `dumps/mixvoice-bodies.disasm.txt` | base slots 0-3 and two subclass slot-0 bodies |
