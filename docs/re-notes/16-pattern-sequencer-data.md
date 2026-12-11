# Pattern, sequencer and note data

Scope: subsystems 5, 6 and 7. The Rust sequencer is in
`08-sequencer.md`; this note records the reference containers and the note and
swing evidence.

## 1. Evidence

| Class | Unit | Size | Slots | Parent |
|-------|------|------|-------|--------|
| `TPLArrangement` | `NewPlayList` | 138,400 | 0 | `TObject` |
| `TSSGrid` | `Patterns` | 8,992 | 59 | `TQuickGraphicControl` |
| `TPatternObserver` | `Patterns` | 24 | 0 | `TObject` |
| `TUndoEvent_PatternData` | `Undo2` | 64 | 3 | `TUndoEvent` |
| `TEventPanel` | `EventEdit` | 1,064 | 63 | `TQuickGraphicControl` |
| `TEventPanel_PR` | `EventEdit` | 1,672 | 74 | `TEventPanel` |
| `TEventEditForm` | `EventEdit` | 3,680 | 111 | `TChildVectorForm` |
| `TQuickMIDIKb` | `MusicControls` | 1,024 | 60 | `TQuickMIDIKb_Visual` |
| `TQuickVectorMIDIKbRange` | `MusicControls` | 1,136 | 60 | `TQuickVectorMIDIKb` |

Strings: `pattern` (300 hits), `playlist` (178), `automation` (155), `clip`
(334), `swing` (28), `groove` (39), `quantiz` (34), `piano roll` (65).
Examples: `ShortcutsModule.PatternBtnAction`, `Add swing`, `Set truncate swing
notes for selected`, `GrooveBox`, `forms.prarpform.groovebox.openbtn`,
`ClipPanel`, `List piano roll chords`, `Monophonic painting in piano roll`.

## 2. Reading

`TPLArrangement` is a 138,400-byte playlist container with no virtual slots;
the arrangement is a data object, not a service. `TSSGrid` is the 8,992-byte
step-sequencer grid with 59 UI slots. `TPatternObserver` is a 24-byte listener
with a nested event-listener type; a pattern notifies observers rather than
owning playback.

The piano roll is the `EventEdit` family: a 1,064-byte event panel, a
1,672-byte piano-roll panel and a 3,680-byte form. `TQuickMIDIKb` and its range
variant are the on-screen MIDI keyboard controls. The note model has no
separate RTTI unit in this build; `00-triage.md` section 6 still lists it as
unknown at the class-name level. The panels and the pattern undo event are the
strongest structural evidence.

Swing and groove are named actions and UI controls (`Add swing`,
`GrooveBox`). The swing algorithm, its strength curve and its interaction with
quantization are not read.

## 3. Limits

1. The event and pattern field layouts are not read.
2. The note model has no recovered class name; `08-sequencer.md` supplies the
   Rust model from the UI behaviour and the MIDI events, not from a reference
   struct.
3. Swing/groove math is open.
4. `TPatternManager` in `Vcl.Graphics` is an image pattern manager and is not
   part of this subsystem.

## 4. Rust mapping

`rustdaw-sequencer` owns MIDI events, notes, the piano-roll view model, CC
lanes, quantization, patterns, the step grid and MIDI recording.
`rustdaw-playlist` owns tracks, clips, automation, markers and Song/Pattern
mode. Both use 96 PPQ. No reference layout is claimed.

## 5. Reproduce

```bash
py -3 tools/rtti_map.py reference/reference-engine.dll --unit Patterns
py -3 tools/rtti_map.py reference/reference-engine.dll --unit EventEdit
py -3 tools/rtti_map.py reference/reference-engine.dll --class TPLArrangement
grep -nE "swing|groove|quantiz|piano roll" docs/re-notes/dumps/engine.triage.txt
```
