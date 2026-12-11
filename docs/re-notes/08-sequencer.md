# Sequencer & Piano Roll — events, notes, editing, lanes, quantize, patterns, steps, recording

Scope: the Sequencer & Piano Roll components in the RustDAW plan, plus MIDI
recording. The evidence is from `reference-engine.dll` (MD5
`60a4e5191250b2f4dbaf33c1bc11ca7b`, preferred base 0x400000). RVAs below are
evidence labels. The Rust crate is `crates/rustdaw-sequencer`.

| Layer | Reference evidence | Rust module | Confidence |
|-------|--------------------|-------------|------------|
| MIDI events | `TMidiEvent` 40 B / 2 slots, `TChannelEvent` 48 B / 2, `TMidiFileEvent` 56 B / 2, `TSysExEvent` 48 B / 2, `TMarkerEvent` 48 B / 2, `TMidiParser` 88 B / 13, `TMidiWriter` 48 B / 1, `TMIDIInput` 280 B / 17, `TMidiOutput` 200 B / 17, `TMIDIThread` 128 B / 4, `TMIDIClockReceiver` 120 B | `event.rs` | class sizes and slots confirmed; byte roles candidate |
| Tempo map | `TTempoMap` 104 B / 15 slots, `TTempoMapReader` 80 B / 6; 44-byte records; PPQ pointer `0x11D7B40` -> `0x15D03CC` = 96 | `tempo.rs` | PPQ, record stride, tempo field and ms/tick formula confirmed; second double candidate |
| MIDI note model | `TNoteRecChannel` 88 B / 11 slots, note record helper 0xEDD0E0, max-end body 0xC5C980, piano-roll note API names | `note.rs` | record base, stride, count, start and length confirmed; other note fields candidate |
| Piano roll rendering | `TEventEditForm` 3680 B / 111 slots, `TEventPanel_PR` 1672 B / 74 slots, `TPRBaseToolForm` 1992 B / 115, `TSSGrid` 8992 B / 59 | `piano_roll.rs` | classes confirmed; view math candidate |
| Note editing | `TPRNotePropForm` 2280 B / 115, tool forms `PRQuantize`, `PRLegato`, `PRStrum`, `PRFlam`, `PRArp`, `PRFlip`, `PRRandom`, `PRKeyLimit`, `PRLevelScale`, `PRSlicing`, `PRTimeSig`; note API add/delete/clear/count | `piano_roll.rs` | class set and API names confirmed; edit rules candidate |
| Velocity / CC lanes | velocity and controller strings, `TLegacyMIDICCOutEvent`, `TPRNotePropForm` level fields (`SlideBox`, `PortaBox`) | `lanes.rs` | controller values confirmed; lane shape candidate |
| Quantization | `TPRQuantizeForm` 2224 B / 115, controls `LevelsLabel`, `SensitivityWheel`, `TimeWheel`, `DurationWheel`, `GrooveBox`, `ModeSelect`, `ResetBtn`, `PresetBtn`; rec-quantize menus for start, end, duration and automation | `quantize.rs` | form and scopes confirmed; math candidate |
| Pattern / clip system | `TPLArrangement` 138400 B, `TPatternObserver` 24 B, `TUndoEvent_PatternData` 64 B / 3 slots, `TPLClipPropForm` 2400 B / 115, pattern-length strings | `pattern.rs` | classes and operations confirmed; clip layout candidate |
| Step sequencer | `TSSGrid` 8992 B / 59 slots, `TStepSeqForm` 2704 B / 110, `TChannelSelIndicator` 960 B / 59, shuffle and pattern-length controls | `step.rs` | grid classes and controls confirmed; swing formula candidate |
| MIDI recording | `TMidiRecorder` 176 B, `TMidiLoopRecorder` 120 B, `TNoteRecChannel` 88 B / 11, `TLoopingNoteRecChannel` 104 B / 11, `TPLRecChannel` 88 B / 11, rec-quantize menus, `ensureValidNoteRecord` string | `record.rs` | classes and record scan confirmed; recorder policy candidate |
| Playback to the engine | `rustdaw_engine::EventQueue` / `ScheduledEvent`, `Engine::schedule_note` / note sink, `TTempoMap` ms per tick, `TAudioRenderer` sample timing | `playback.rs`, engine `notes.rs` | queue ordering, engine sink delivery and tempo conversion confirmed; tick-to-sample rounding candidate |

## 1. Tick resolution and the tempo map

The engine uses **96 ticks per quarter note**. The value is read through a
global pointer at `0x11D7B40`; that pointer holds `0x15D03CC`, whose first
32-bit value is `96`. The tempo class also reads the same pointer before it
converts a tempo to milliseconds.

`TTempoMap` is 104 B with 15 slots, in unit `LiveRecDefines`. `TTempoMapReader`
is 80 B with 6 slots, and `TTempoMapIf` is 16 B with 15 slots. The insert body
at `0xEC6100` (`TTempoMap` slot 1) recovers the record shape:

| Offset | Type | Role |
|--------|------|------|
| `+0x20` | f64 | current tempo, beats per minute |
| `+0x28` | f64 | second current value; role candidate |
| `+0x30` | pointer | record array |
| `+0x38` | i32 | record count |
| `+0x40` | i32 | last position; role candidate |
| `+0x48` | pointer | observer object; role candidate |

Every record is **44 bytes** (`imul rcx, rcx, 0xb` then `lea [rax + rcx*4]`):

| Record offset | Type | Role |
|---------------|------|------|
| `+0x00` | i32 | start position in ticks |
| `+0x04` | f64 | tempo in beats per minute |
| `+0x0C` | f64 | `60000 / (tempo * 96)` = milliseconds per tick |
| `+0x14` | f64 | second value for the span; role candidate |
| `+0x1C` | f64 | milliseconds from the map start to this record |
| `+0x24` | f64 | accumulated value for this record, used by the next insert |

The insert stores the incoming tempo at `+4`, computes `60000.0 / (bpm * 96)`
at `+0x0C`, and stores the incoming second double at `+0x14`. For the first
record it sets `+0x1C = position * ms_per_tick` and `+0x24 = position * value`.
For a later record it adds `(position - previous position) * previous span
value` to the previous totals. When the array is full it grows by `0x1388`
(5000) records. The array count is read from `[+0x38]`, so an empty map starts
at zero.

The reader slot at `0xEC62C0` copies two global defaults into the caller's two
out-pointers, then calls `0xEC6AA0` and, if it returns a record, copies
`[record + 4]` (tempo) and `[record + 0x14]` (second value). So both values are
exposed to callers; only the tempo is named by the code shape.

`TMIDIClockReceiver` (120 B, unit `Mixer.Time`) handles external clock. The
strings `Standard MIDI clock and Song Position Pointer`, `Clock resolution`,
`Clock is too fast !` and `MIDI clock` name the feature. The wire clock is 24
pulses per quarter note, so at 96 PPQ one clock pulse is 4 ticks. The Rust
`MidiClockReceiver` uses that divisor.

The Rust model keeps 96 PPQ as `PPQ` in the crate root. `TempoPoint` holds a
tick and a tempo; `TempoMap` in `tempo.rs` walks the points to turn ticks into
milliseconds with the same `60000 / (bpm * 96)` term. It is not a second copy
of the 44-byte image; the field map above is the evidence.

## 2. MIDI events

The file parser and the device layer share one event base:

| Class | Size | Slots | Unit |
|-------|------|-------|------|
| `TMidiEvent` | 40 | 2 | `MIDIFileParser` |
| `TChannelEvent` | 48 | 2 | `MIDIFileParser` |
| `TMidiFileEvent` | 56 | 2 | `MIDIFileParser` |
| `TSysExEvent` | 48 | 2 | `MIDIFileParser` |
| `TMarkerEvent` | 48 | 2 | `MIDIFileParser` |
| `TMidiParser` | 88 | 13 | `MIDIFileParser` |
| `TMidiWriter` | 48 | 1 | `MIDIFileParser` |
| `TMIDList` | 48 | 6 | `MIDIFileParser` |

The base constructor at `0x585E40` copies a 32-bit field at `+0xC` and 16
bytes at `+0x10..+0x20`. The equality body at `0x585F30` first compares the
byte at `+8`, then copies the same base fields, then compares five bytes at
`+0x20..+0x25`. The `TChannelEvent` constructor at `0x585F80` clears
`+0x20..+0x23` and sets `+0x24 = 1`. So the channel event keeps its channel and
data bytes in five trailing bytes. The exact split (status, channel, data 1,
data 2, flag) is candidate; the offsets are confirmed.

The device layer has its own classes:

| Class | Size | Slots | Role |
|-------|------|-------|------|
| `TMIDIInput` | 280 | 17 | Windows MIDI input component |
| `TMidiOutput` | 200 | 17 | Windows MIDI output component |
| `TMIDIDevice` | 72 | 2 | device base |
| `TMIDIThread` | 128 | 4 | input thread |
| `TMIDIBufMsg` | 32 | 0 | one queued buffer message |
| `TMIDIClockReceiver` | 120 | 0 | external clock and song position |

The Rust model is a wire codec plus a clock receiver:

- `MidiMessage` covers channel voice messages, SysEx, clock, start, continue,
  stop, song position, active sensing, reset and markers.
- `MidiEncoder` writes bytes and keeps one running status. A channel status is
  written only when it changes. A System Common message clears the running
  status; a System Real-Time message does not.
- `MidiDecoder` is a streaming parser. It keeps the running status across
  messages, buffers partial messages, handles SysEx, and lets real-time bytes
  pass through the middle of a SysEx block.
- `MidiEvent` adds an absolute tick and a channel.
- `MidiClockReceiver` counts 24 PPQN pulses, maps song position to ticks and
  tracks running state.

A marker is a file event, not a wire message. The encoder refuses it. The
reference keeps markers in `TMarkerEvent`, so the model keeps the same split.

## 3. MIDI note model

The recording channel is the clearest note container:

| Class | Size | Slots | Unit |
|-------|------|-------|------|
| `TRecChannel` | 56 | 10 | `RecChan` |
| `TNoteRecChannel` | 88 | 11 | `RecChan.Defines` |
| `TLoopingNoteRecChannel` | 104 | 11 | `RecChan.Defines` |
| `TPLRecChannel` | 88 | 11 | `RecChan.Defines` |
| `TCtrlRecChannel` | 80 | 10 | `RecChan.Defines` |

The note record helper at `0xEDD0E0` is four instructions:

```text
0xEDD0E0  mov rax, [rcx + 8]      ; note array base
0xEDD0E4  imul edx, [rcx + 0x10]  ; index * stride
0xEDD0E8  movsxd rdx, edx
0xEDD0EB  lea rax, [rax + rdx]    ; record pointer
```

So the channel keeps the array at `+8`, the **record stride** at `+0x10` and
the record count at `+0x14`. The stride is a field, not a constant, so the
record can change size between versions. The max-end body at `0xC5C980` walks
records from the last index down to zero, reads the start at `[record]` and the
length at `[record + 8]`, clamps the length to at least 1, and keeps
`start + length`. That is the **maximum note end** the recorder uses.

The piano-roll script API names the note operations: `getNote`, `addNote`,
`deleteNote`, `clearNotes`, `noteCount` and `getDefaultNoteProperties`. The
note property strings include `pitch`, `velocity`, `pan`, `color`, `selected`,
`slide` and `porta`. The property form `TPRNotePropForm` has `SlideBox` and
`PortaBox`. So a note is more than a pitch and a length.

The Rust model:

- `Note` has `key`, `start`, `length`, `velocity`, `pan`, `pitch`, `color`,
  `selected`, `slide` and `porta`. `new` checks the key, the start and the
  length.
- `NoteSet` keeps notes sorted by `(start, key)`. `add` inserts in order,
  `remove` checks the index, and `max_end` copies the reference scan.
- `KEY_COUNT` is 128. `note_name` uses the scientific octave (MIDI 60 is C4)
  and `is_black_key` follows the 12-note pattern. The reference names middle C
  in its own way; the naming convention is candidate.

The stride is not hard-coded in Rust. The proven facts are the record base,
the stride field, the count field, the start at `+0`, and the length at `+8`.

## 4. Piano roll rendering

The editor is a form plus one event panel:

| Class | Size | Slots | Unit |
|-------|------|-------|------|
| `TEventEditForm` | 3680 | 111 | `EventEdit` |
| `TEventPanel` | 1064 | 63 | `EventEdit` |
| `TEventPanel_PR` | 1672 | 74 | `EventEdit` |
| `TEventPanel_EE` | 1064 | 63 | `EventEdit` |
| `TEventPanel_AU` | 1688 | 74 | `EventEdit` |
| `TEventPanel_Picker` | 1800 | 74 | `EventEdit` |

`TEventPanel_PR` is the piano-roll panel; it has 11 more slots than the base
panel. The reference draws a 128-key grid with a vertical keyboard and a time
axis. No rendering function is named, so the view math is candidate.

The Rust `PianoRollView` keeps `row_height`, `tick_width`, `scroll_tick` and
`scroll_y`. It maps a key to a y coordinate (`127` at the top), maps a tick to
an x coordinate, builds a note rectangle, hit-tests a key and a tick, returns
the visible notes, and clamps scrolling to the key range. The 128-key height is
`128 * row_height`.

The view is a model, not a window. It does not open a GUI. The UI layer will
use these rectangles and hit tests.

## 5. Note editing

Every piano-roll tool is a subclass of one base form:

| Class | Size | Slots | Unit |
|-------|------|-------|------|
| `TPRBaseToolForm` | 1992 | 115 | `PRBaseTool` |
| `TPRQuantizeForm` | 2224 | 115 | `PRQuantize` |
| `TPRNotePropForm` | 2280 | 115 | `PRNoteProp` |
| `TPRLegatoForm` | 2208 | 115 | `PRLegato` |
| `TPRStrumForm` | 2240 | 115 | `PRStrum` |
| `TPRFlamForm` | 2136 | 115 | `PRFlam` |
| `TPRArpForm` | 2328 | 115 | `PRArpeggiator` |
| `TPRFlipForm` | 2064 | 115 | `PRFlip` |
| `TPRRandomForm` | 2344 | 115 | `PRRandom` |
| `TPRKeyLimitForm` | 2088 | 115 | `PRKeyLimit` |
| `TPRLevelScaleForm` | 2088 | 115 | `PRLevelScale` |
| `TPRSliceForm` | 2248 | 115 | `PRSlicing` |
| `TPRTimeSigForm` | 2000 | 110 | `PRTimeSig` |
| `TPRScoreCreatorForm` | 2240 | 115 | `PRScoreCreator` |

The tool set covers the edit operations: note properties, quantize, legato,
strum, flam, arpeggiate, flip, randomize, key limit, level scale, slicing and
time signature. The scripting API adds add, delete, clear and count. These
names are confirmed; the edit rules inside the forms are candidate.

The Rust `NoteEditor` keeps a `NoteSet`, a grid and a snap flag. It supports
add, delete selected, move selected, resize selected, duplicate, select in a
rectangle, select all, transpose, set selected velocity and quantize selected.
A structural edit re-sorts the set and clears the index selection, because the
reference API addresses notes by index and a sort can change every index.

## 6. Velocity and CC lanes

Velocity is a note field. Controllers are a separate event stream. The
reference has the controller recording class `TCtrlRecChannel` (80 B, 10
slots), the velocity controls in the toolbar and the note property form, and
the VST3 event `TLegacyMIDICCOutEvent` in the plugin event list. The names
`ZoneVelocitySteps`, `VelocityButton` and `Velocity` are in the string table.

The Rust model:

- `VelocityLane` is a snapshot of one velocity per note. `capture` copies the
  note velocities, `set` changes one value, and `apply` writes the values back.
  Values above 127 are refused.
- `ControllerLane` holds points ordered by tick for one controller. A second
  point at the same tick replaces the first. `value_at` returns the last point
  at or before the tick, so a controller lane is a step function. This matches
  the MIDI controller model; the reference ramp behavior is not recovered.

## 7. Quantization

`TPRQuantizeForm` gives the parameters. The published control names are
`LevelsLabel`, `QuickLabel9..14`, `PitchWheel`, `FResWheel`, `FCutWheel`,
`RelWheel`, `VolWheel`, `PanWheel`, `ModeSelect`, `SensitivityWheel`,
`TimeWheel`, `DurationWheel`, `GrooveBox`, `PresetBtn` and `ResetBtn`.
The help string says `Quick quantization using the current resolution`, and the
main snap/quantize/step-edit resolution is one value. The recording menus are
`RecQuantizeNoteStartMenu`, `RecQuantizeNoteEndMenu`,
`RecQuantizeNoteDurationMenu` and `RecQuantizeAutomationsMenu`.

So quantization has four scopes and three controls that shape the result:

| Scope | Meaning |
|-------|---------|
| note start | move the start to the grid |
| note end | move the end to the grid |
| note duration | snap the length to the grid |
| automation | snap automation points |

The automation scope is confirmed in the menu but is not implemented; the
crate quantizes notes only. `Sensitivity` is the strength. At 0 the note does not move; at 1 it lands on
the grid; in between it moves part of the way. `Time` is the grid resolution.
`Duration` is the duration grid. `Groove` is a per-cell offset template.
`Levels` is a set of presets, not a continuous value. The exact formulas are
not in the image, so they are candidate.

The Rust model:

- `Grid` covers bar, half, beat, eighth, sixteenth, thirty-second and two
  triplet grids. One bar is 384 ticks (4 beats at 96 PPQ).
- `QuantizeOptions` has a grid, a strength in 0..1, the start/end/duration
  switches and an optional `GrooveTemplate`.
- `quantize_notes` blends each target with the strength, keeps a note at least
  one tick long, and reports how many notes changed.
- `GrooveTemplate` cycles a list of tick offsets over the grid cells. The
  reference groove files are not recovered.

The resolution table is arithmetic from 96 PPQ, not a memory read. Only the
PPQ value and the quantize controls are confirmed.

## 8. Pattern system and step sequencer

The pattern layer is large and mostly data:

| Class | Size | Slots | Unit |
|-------|------|-------|------|
| `TPLArrangement` | 138400 | 0 | `NewPlayList` |
| `TPatternObserver` | 24 | 0 | `Patterns` |
| `TUndoEvent_PatternData` | 64 | 3 | `Undo2` |
| `TPLClipPropForm` | 2400 | 115 | `PLClipProp` |

Pattern strings name the operations: get, set and increment pattern length;
find the first or next empty pattern; pattern seed, pattern id and pattern
length; clip properties; lock and unlock playlist tracks; select all playlist
instances. The playlist is a single 138400-byte object with no virtual slots,
so its clip array is a plain container inside that object.

The step sequencer is a grid class plus a form:

| Class | Size | Slots | Unit |
|-------|------|-------|------|
| `TSSGrid` | 8992 | 59 | `Patterns` |
| `TStepSeqForm` | 2704 | 110 | `StepSeq` |
| `TChannelSelIndicator` | 960 | 59 | `StepSeq` |

The step form's published control names include `ShuffleSlider`, `LoopWP`,
`SSLoopStep`, `SSLoopChannelsMenu`, `SSLoopAdvancedMenu`, `CtrlAutoNextStepMenu`,
`CtrlFindNextBeatMenu`, `CtrlBurnToPatternMenu`, `BurnAllLoopsToPatternMenu`,
`BurnSelectedToPatternMenu`, `PatternLengthSelect`, `PatLengthTo1BarMenu`,
`PatLengthTo2BarsMenu`, `PatLengthTo4BarsMenu`, `PatLengthTo8BarsMenu`,
`PatLengthTo16BarsMenu`, `PatLengthResetMenu`, `SongModePanel` and
`DropPosIndicator`. The help string is `HOW TO USE STEP SEQUENCER`, and the
pattern button help calls it `Interactive step sequencer / piano roll overview`.

Swing also lives in the channel rack: the strings `Swing`, `SwingLabel`,
`SwingWheel`, `SwingMix0Menu`, `SwingMix25Menu`, `SwingMix50Menu`,
`SwingMix100Menu` and `ShuffleSlider` appear in the same units.

The Rust model:

- `Pattern` has an id, a name, a color, a length in ticks, a `NoteSet` and
  controller lanes. `set_bars` accepts 1..=64 bars.
- `PatternBank` creates patterns with the lowest free id, starting at 1, which
  matches "find first / next empty". It refuses a duplicate id.
- `Clip` places a pattern on a track at a start tick, with a length and a
  content offset. A clip trims the pattern content; it does not loop it.
- `Arrangement` refuses an overlapping clip on one track, resolves a block of
  notes from all clips in a tick range, and sorts the result.
- `StepSequencer` holds rows of steps, a step count (default 16), a shuffle
  value and a loop range. `burn_to_pattern` writes the active steps into a new
  pattern. A step is one sixteenth (24 ticks); the row gate sets the note
  length as a percentage of the step.
- Swing delays every second step by `shuffle * step / 3`. At 100 percent the
  pair is 2:1, which is the triplet feel. The exact reference curve is
  candidate; the shuffle control and the 25/50/100 presets are confirmed.

## 9. Playback to the engine

The engine schedules events in absolute samples. `rustdaw_engine::EventQueue`
orders them by `(sample, insertion)`, and `drain_block` returns the events of
one block with an `offset_in` position. `ScheduledEvent` holds the sample, the
sequence and the payload.

`playback.rs` joins the sequencer to that queue:

- `PlaybackScheduler` keeps the sample rate and a `TempoMap`.
- `sample_at` converts one tick to one sample: `TempoMap::ticks_to_ms` gives
  milliseconds, then `round(ms * rate / 1000)` gives the sample.
- `collect` asks `Arrangement::events` for every note that starts before the
  horizon. Each note becomes one `NoteEvent::On` at its start sample and one
  `NoteEvent::Off` at its end sample. Both carry the same `note_id`.
- An off event is never cut at the horizon. A note that starts before the
  horizon and ends after it keeps its full length.
- `schedule` returns a standalone `rustdaw_engine::EventQueue<NoteEvent>`.
  `schedule_into` pushes the same events into `Engine::schedule_note`, so the
  engine owns the queue and the render path.
- `Engine::render_block_into` drains the note queue for the block and calls
  the `NoteSink` and the optional `Instrument` with the block offset, before
  it renders the lanes. A real sink runs on the render thread and must not
  allocate or lock.
- `SineInstrument` turns note-on into a sine voice and note-off into a gate
  stop. It renders after the lanes and mixes into every channel.
  `Engine::set_sine_instrument` builds it at the engine rate, and its voice and
  event storage is fixed, so the render thread does not allocate.
- `NoteEvent` and `NoteEventKind` live in `rustdaw-engine`; the sequencer
  re-exports them.
- The tick-to-sample rounding mode is candidate. The reference stores
  milliseconds per tick, but its device-boundary rounding is not read.

At 120 BPM, 96 PPQ and 48 kHz, one tick is 250 samples. A note at tick 24
starts at sample 6000. A tempo change to 60 BPM at tick 96 makes tick 192
sample 72000. A clip note at tick 96 with length 48 crosses the change and
ends at sample 48000.

`NoteEvent` also carries the track, pattern, key, velocity, pan, pitch, slide
and porta fields, so an instrument layer can route and play it.

## 10. MIDI recording

The recorder classes are plain objects, not virtual ones:

| Class | Size | Slots | Unit |
|-------|------|-------|------|
| `TMidiRecorder` | 176 | 0 | `Mixer.Recording.MIDI` |
| `TMidiLoopRecorder` | 120 | 0 | `LiveRec.MidiLoopRec` |
| `TNoteRecChannel` | 88 | 11 | `RecChan.Defines` |
| `TLoopingNoteRecChannel` | 104 | 11 | `RecChan.Defines` |
| `TPLRecChannel` | 88 | 11 | `RecChan.Defines` |

The string table adds `Loop record`, `Loop recording`, `Blend recorded notes`,
`Group loop recorded takes`, `Nothing to undo as nothing was recorded during
that loop.`, `ensureValidNoteRecord` and the four rec-quantize menus. The
`TLoopingNoteRecChannel` name shows that loop recording has its own channel
class.

The Rust model:

- `MidiRecorder` pairs note-on and note-off events by key. A second note-on
  for an open key closes the first note at the same tick. A note-off without a
  note-on is an error. An open note at stop closes at the stop tick; every note
  is at least one tick long.
- `RecordMode::Blend` merges the take into the pattern; `Replace` clears the
  pattern first.
- The recorder can hold a quantize setting. It applies it when the take ends.
- A loop range wraps a late event into the loop and clamps a note end at the
  loop end. Each stop pushes one take, so a loop pass is one entry in `takes`.
- The caller passes pattern-local ticks. Where the reference converts song
  ticks to pattern ticks is open.

## 11. Rust tests

`cargo test -p rustdaw-sequencer` covers:

- event encoding and decoding for notes, controllers, program change, pressure,
  pitch bend and SysEx;
- running status, real-time bytes inside SysEx, partial messages, a message
  before any status, marker refusal and clock reception;
- note validation, ordering, removal, max end and the 128-key helpers;
- tempo points, 120 BPM conversion, tempo changes and bad tempos;
- grid sizes, snap, strength 0/0.5/1, end and duration quantize, groove cycling
  and a one-tick minimum;
- controller lane order, replacement and step values; velocity capture, set and
  apply;
- piano-roll rectangles, hit tests, scrolling, visible notes and zoom;
- editor add, move, resize, duplicate, select, transpose and selection clearing;
- pattern ids, bar lengths, duplicate refusal, clip overlap, clip offset and
  trimmed events;
- step defaults, toggle, resize, rotate, loop range, swing offsets and burn to
  pattern;
- recorder pairing, retrigger, unmatched note-off, minimum length, stop,
  quantize on stop, blend and replace, and loop wrapping with takes;
- playback tick-to-sample conversion, a tempo change and the sample-rate
  range, including one clip that crosses the change;
- one pattern clip drained in three queue blocks, with events at samples 0,
  6000, 12000 and 24000 and the matching note ids;
- the same clip scheduled into a real `Engine`, rendered in 47 blocks of 512
  frames, with the sink receiving samples 0, 6000, 12000 and 24000;
- a one-note clip with a sine instrument, where every rendered sample up to
  sample 24000 matches `sin(2*pi*f*t) * gain`, and the next samples are zero;
- the three-note clip with overlapping notes 60, 64 and 67, where every sample
  matches the sum of the active sines;
- the note-off after the horizon, an empty queue and a negative range.

## 12. Open questions

1. The second double at `TTempoMap +0x28` and at every record `+0x14`. It is
   copied to callers, but no consumer is named.
2. The channel-event byte split at `+0x20..+0x25`. The five bytes are copied
   and compared, but their names are not recovered.
3. The full note record layout. The start and length are confirmed; velocity,
   pan, pitch and flags are not mapped to record offsets.
4. The piano-roll view constants: row height, zoom steps and scroll limits.
   The reference stores them in the 1672-byte panel; no constant is read.
5. The quantize strength curve and the groove file format. The controls are
   confirmed; the math is not.
6. The automation quantize scope. The menu is confirmed, but the crate has no
   automation quantize path yet.
7. The clip data layout inside the 138400-byte arrangement object.
8. Whether a clip loops its pattern or only trims it. The Rust model trims.
9. Where pattern-local ticks become song ticks during recording.
10. The tick-to-sample rounding mode at the device boundary.
11. The track-to-lane map for playback. `NoteEvent` keeps the track index; the
    instrument layer owns the route.

## 13. Verification

```bash
ENGINE='C:/Users/user/RustDAW/reference/reference-engine.dll'
py -3 tools/rtti_map.py "$ENGINE" --class TTempoMap
py -3 tools/rtti_map.py "$ENGINE" --class TNoteRecChannel
py -3 tools/rtti_map.py "$ENGINE" --class TSSGrid
py -3 tools/rtti_map.py "$ENGINE" --class TStepSeqForm
py -3 tools/rtti_map.py "$ENGINE" --class TPRQuantizeForm
py -3 tools/rtti_map.py "$ENGINE" --class TEventPanel_PR
py -3 tools/rtti_map.py "$ENGINE" --class TMidiEvent
py -3 tools/rtti_map.py "$ENGINE" --class TMIDIClockReceiver
py -3 tools/disasm_at.py "$ENGINE" --rva 0xEC6100 --count 130
py -3 tools/disasm_at.py "$ENGINE" --rva 0xEC62C0 --count 30
py -3 tools/disasm_at.py "$ENGINE" --rva 0xEDD0E0 --count 10
py -3 tools/disasm_at.py "$ENGINE" --rva 0xC5C980 --count 40
py -3 tools/disasm_at.py "$ENGINE" --rva 0x585F80 --count 30
```

The PPQ pointer is at `0x11D7B40` and the value at `0x15D03CC`. The tempo
record stride and the note record helper are the two layout anchors. The class
records are in `dumps/rtti-classes.txt`.
