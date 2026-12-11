# MIDI input, output and files

Scope: subsystem 20. MIDI sequencing and recording in Rust are in
`08-sequencer.md` and `10-audio-recording.md`; this note records the reference
MIDI surface.

## 1. Evidence

| Class | Unit | Size | Slots | Parent |
|-------|------|------|-------|--------|
| `TMIDIInput` | `MIDIIn` | 280 | 17 | `TComponent` |
| `TMidiOutput` | `MidiOut` | 200 | 17 | `TComponent` |
| `EMIDIInputError` | `MIDIIn` | 56 | 2 | `Exception` |
| `EMIDIOutputError` | `MidiOut` | 56 | 2 | `Exception` |
| `TMIDIInputForm` | `MIDIInput` | 2,608 | 110 | `TFLBaseVectorForm` |
| `TMIDIInputForm_Generic` | `MIDI_Generic` | 2,536 | 110 | `TFLBaseVectorForm` |
| `TMIDIImportForm` | `MIDIImport` | 2,080 | 110 | `TFLBaseVectorForm` |
| `TMidiParser` | `MIDIFileParser` | 88 | 13 | `TObject` |
| `TMidiWriter` | `MIDIFileParser` | 48 | 1 | `TObject` |
| `TMidiStream` | `MIDIFileParser` | 64 | 1 | `TObject` |
| `TMidiTrack` | `MIDIFileParser` | 56 | 1 | `TObject` |
| `TMidiEvent` | `MIDIFileParser` | 40 | 2 | `TObject` |
| `TChannelEvent` | `MIDIFileParser` | 48 | 2 | `TMidiEvent` |
| `TMidiFileEvent` | `MIDIFileParser` | 56 | 2 | `TMidiEvent` |
| `TSysExEvent` | `MIDIFileParser` | 48 | 2 | `TMidiEvent` |
| `TMarkerEvent` | `MIDIFileParser` | 48 | 2 | `TMidiEvent` |
| `TMidiRecorder` | `Mixer.Recording.MIDI` | 176 | 0 | `TObject` |
| `TMIDIInputForm` device classes | `MIDI_Generic`, `MIDIDevice_*` | — | — | controller templates |

winmm imports: `midiInOpen`, `midiInClose`, `midiInStart`, `midiInStop`,
`midiInReset`, `midiInAddBuffer`, `midiInPrepareHeader`,
`midiInUnprepareHeader`, `midiInGetNumDevs`, `midiInGetDevCapsW`,
`midiInGetErrorTextW`, `midiOutOpen`, `midiOutClose`, `midiOutShortMsg`,
`midiOutLongMsg`, `midiOutPrepareHeader`, `midiOutUnprepareHeader`,
`midiOutGetNumDevs`, `midiOutGetDevCapsW`, `midiOutGetErrorTextW`.
Strings: `sysexData`, `SysEx`, `Import SYSEX...`, `Send midi out sysex`,
`MIDIInput`, `Assigned(MIDIForm) =`, `Create MIDI clock receiver`.

## 2. Reading

Input and output are `TComponent` wrappers over winmm, 17 slots each. The
input is the larger object (280 bytes) because it owns the receive buffer and
headers; the output is 200 bytes. Device enumeration, open, short message and
long message (SysEx) are all present in the import list.

The file layer is separate: `TMidiParser` with 13 slots, `TMidiWriter`,
`TMidiStream`, `TMidiTrack`, and an event hierarchy of 40-56 byte records
(channel, file meta, SysEx and marker events). This is a Standard MIDI File
reader/writer, not the live port.

`TMidiRecorder` is a 176-byte data object with no virtual slots; the recording
queue is in the same unit. The dozens of `MIDIDevice_*` classes are controller
templates (Launchpad, nanoKONTROL, Maschine, APC and so on); they adapt a
specific controller to the generic MIDI input.

## 3. Limits

1. The 17 input/output slots are not decoded. Buffer size, callback threading
   and timestamp handling are open.
2. MIDI clock send/receive is named; the clock generator body is not read.
3. Controller template behaviour is not read; only the class names exist.
4. The SMF parser/writer bodies are not read; the event record sizes are the
   structural evidence.

## 4. Rust mapping

`rustdaw-sequencer` implements MIDI events, recording into patterns, and
`rustdaw-project` imports and exports SMF 0/1. Live MIDI ports are not
implemented in Rust yet; the reference winmm layer is the target for a future
backend, not a current feature.

## 5. Reproduce

```bash
py -3 tools/rtti_map.py reference/reference-engine.dll --unit MIDIIn
py -3 tools/rtti_map.py reference/reference-engine.dll --unit MIDIFileParser
py -3 tools/rtti_map.py reference/reference-engine.dll --unit Mixer.Recording.MIDI
grep -nE "midiIn|midiOut|SysEx|MIDI clock" docs/re-notes/dumps/engine.triage.txt
```
