# Audio device I/O

Scope: subsystem 1 of the triage map. This note records the device surface that
the module exposes and the points where behaviour is still unread. Addresses
are RVAs in `reference-engine.dll` (preferred base 0x400000).

## 1. Evidence

| Evidence | Value |
|----------|-------|
| `dsound.dll` imports | `DirectSoundCreate`, `DirectSoundEnumerateA` |
| `winmm.dll` imports | 24 symbols: 20 MIDI, 4 timer |
| `msacm32.dll` imports | ACM codec open/convert/close |
| WASAPI imports | none in the import table |
| ASIO strings | `AsioCLSID`, `AsioExtra`, `AsioExtra@J`, `AsioExtraHI` (62 hits) |
| DirectSound strings | `DirectSound`, `^^External^DirectSound`, `Couldn't create the DirectSound main object.` (17 hits) |
| Buffer strings | `Buffer length`, `Buffer length %dsmp (%dms)`, `Buffer length (DS)`, `Buffer length:` |
| Sample-rate strings | `Sample rate`, `Sample rate (Hz)`, `Please try another sample rate.` |
| Unit `Asio` | `TOpenASIO`, 24 bytes, 0 virtual slots |
| Unit `Output_DirectSound` | `TMixerThread`, 96 bytes, 4 slots; `TMixerThread_DS`, 96 bytes, 4 slots |
| Unit `Output_Asio` | `TMixerThread_ASIO`, 96 bytes, 4 slots |

`TMixerThread` is the base output thread. The `_DS` and `_ASIO` children are
the concrete device paths. Both are 96 bytes and keep the four base slots; the
per-device bodies are not read.

## 2. Reading

- The device layer is a mixer thread, not a pull callback exposed to the host.
  The engine owns the thread and the output buffer.
- DirectSound is the named default. The error string for a failed
  `DirectSoundCreate` is present.
- ASIO is present through a class and the ASIO-specific mixer thread. The
  `AsioCLSID` string is a configuration hint, not proof of the COM path.
- WASAPI has no static import. Any WASAPI use would be a dynamic
  `CoCreateInstance`; no such call site is attributed yet, so the note does not
  claim it.
- `Buffer length %dsmp (%dms)` links the sample count and the millisecond
  buffer length. The exact field that stores the chosen length is not read.

## 3. Limits

1. Device enumeration, open, close and format negotiation are not read.
2. The DirectSound and ASIO thread bodies are not disassembled.
3. The sample rate is a device setting, not a project constant; the engine
   converts it to the mixer rate elsewhere.
4. The 20 MIDI imports are listed in `20-midi-io.md`; they are not part of the
   audio output path.

## 4. Rust mapping

`rustdaw-engine` uses CPAL for the device, with a fixed planar block and a
mixer thread of its own. The reference shape (engine-owned output thread plus a
device-specific backend) is the same. RustDAW selects its own backend; the
compatibility surface is the block size and sample rate, not DirectSound or
ASIO.

## 5. Reproduce

```bash
grep -nE "DirectSound|Asio|Buffer length" docs/re-notes/dumps/engine.triage.txt
py -3 tools/rtti_map.py reference/reference-engine.dll --unit Output_DirectSound
py -3 tools/rtti_map.py reference/reference-engine.dll --unit Output_Asio
```
