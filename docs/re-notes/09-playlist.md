# Playlist & Arrangement — track lanes, clips, automation, markers, modes

Scope: the Playlist / Arrangement components in the RustDAW plan. The evidence
is from `reference-engine.dll` (MD5
`60a4e5191250b2f4dbaf33c1bc11ca7b`, preferred base 0x400000). RVAs below are
evidence labels. The Rust crate is `crates/rustdaw-playlist`.

| Layer | Reference evidence | Rust module | Confidence |
|-------|--------------------|-------------|------------|
| Playlist track lanes | `TPLArrangement` 138400 B / 0 slots, class ref 0xEDF428, unit `NewPlayList`; `TPLTrackInfo` 276 B, `TPLTrackInfo_LiveCache` 8 B, `TPLTrackInfoArray`; `TPLTrackControls` 56 B / 0 | `track.rs`, `playlist.rs` | class and record sizes confirmed; field offsets open; controls candidate |
| Clip arrangement and editing | `TPLClipPropForm` 2400 B / 115 slots, class ref 0xA28D88; `TPLMergeArrangementForm` 2016 B / 110, class ref 0x9FA1D8; clip action strings | `clip.rs`, `playlist.rs` | form fields confirmed; clip record layout open; edit policy candidate |
| Automation clips | `TPLMEnvEditor` 240 B / 0, class ref 0x9D5408; `TAutomationControlPoint` 24 B; `TAutomationControlPoints` 24 B; `TCreateAutoClipInfo` 20 B; undo classes | `automation.rs` | point size and commands confirmed; field map and curve math candidate |
| Time markers and regions | `TUndoEvent_PLMarker` 48 B / 3, class ref 0xC0E5B0; `TAddMarkerSettingsForm` 2000 B / 110, class ref 0xD56BD8; marker/region commands | `marker.rs`, `playlist.rs` | undo class and form fields confirmed; record layout open |
| Song mode vs pattern mode | `Toolbar: Song mode`, `Toolbar: Playback mode`, `SONG` and tutorial strings | `mode.rs`, `playlist.rs` | UX rule confirmed by strings; mode state machine candidate |
| Time-signature changes | `add time signature change` 0x1087B44, `edit time signature change` 0x1088791; playlist conflict string 0x108256D; `TPRTimeSigForm` 2000 B / 110; marker time-sig menus 0xD6712F and 0xD66ED5 | `time_sig.rs`, `playlist.rs` | command and field names confirmed; record layout open |

## 1. Playlist track lanes

`TPLArrangement` is one 138400-byte object with **no virtual slots**. Its class
ref is 0xEDF428 in unit `NewPlayList`; the type info is 0xEDF4C0. This is the
playlist aggregate, not a form.

The track array is described by separate extended RTTI records:

| Record | Type-info RVA | Size | Role |
|--------|---------------|------|------|
| `TPLTrackInfo` | 0xC0446A | 0x114 = 276 B | One track lane |
| `TPLTrackInfo_LiveCache` | 0xC0454A | 0x8 | Per-track live state |
| `TPLTrackInfoArray` | 0xC04592 | dynamic array | Track array |

The name `TPLTrackInfoArray` and the type-info link to `TPLTrackInfo` confirm
the array shape. The 276-byte record is large enough for name, color, height,
mute, solo, lock, arm and several cached pointers; the exact offsets are **open**
because `TPLTrackInfo` has no published fields.

`TPLTrackControls` (class ref 0xC043B0, 56 B, no slots, unit
`PlaylistTracks`) is the track-header control object. It has no RTTI fields, so
its members are **candidate**.

The strings and actions that pin the feature set:

| RVA | Text | Meaning |
|-----|------|---------|
| 0x98A72C | `Toolbar: Show Playlist` | The playlist has a dedicated toolbar |
| 0x98BF3C | `Your beat is now in Pattern 1. Drag that into the Playlist on Track 1's header.` | Pattern clips are dropped on a track header |
| 0x82910C | `DeletePLTrack` | Delete playlist track |
| 0x829364 | `ClonePLTracks` | Clone selected playlist tracks |
| 0x9C35C8 | `There aren't enough empty playlist tracks available.` | Tracks are allocated from empty slots |

The Rust model gives each track a stable id, name, color, mute, solo, lock,
arm, height, collapse and automation flag. `Playlist::add_track` uses the
lowest free id, which follows the empty-slot rule. `remove_track` removes the
track's clips and automation clips. These control semantics are a model; the
reference field offsets are not read.

The ordered track vector is the lane list. A track is audible when it is not
muted and, if any track is soloed, when it is soloed. This is also a model rule;
the reference names the controls, not their exact evaluation order.

See `crates/rustdaw-playlist/src/track.rs` and the track tests in
`playlist.rs`.

## 2. Clip arrangement and editing

A clip is one placement of a pattern or audio source on a track. The reference
does not expose a `TPLClip` RTTI class; the clip record is part of the
138400-byte arrangement. The editor exposes the property set instead.

`TPLClipPropForm` is 2400 bytes with 115 slots and class ref 0xA28D88. Its
published fields and offsets are:

| Offset | Field | Role |
|--------|-------|------|
| 0x7C0 | `OkBtn` | OK |
| 0x7C8 | `ResetBtn` | Reset |
| 0x7D0 | `LevelsBox` | Level display |
| 0x7D8 | `PitchLabel` | Pitch label |
| 0x7E0 | `PitchWheel` | Pitch in semitones |
| 0x7E8 | `TimeBox` | Time field |
| 0x7F0 | `StartLabel` | Start label |
| 0x7F8 | `LengthLabel` | Length label |
| 0x800 | `LengthSelect` | Length control |
| 0x808 | `TimeSelect` | Time unit control |
| 0x810 | `PitchFineWheel` | Fine pitch |
| 0x818 | `FineLabel` | Fine pitch label |
| 0x820 | `ReverseClipBox` | Reverse flag |
| 0x828 | `GainWheel` | Gain |
| 0x830 | `GainLabel` | Gain label |
| 0x838 | `ClipMutedBox` | Mute flag |
| 0x840 | `ChanSettingsBtn` | Channel settings |
| 0x848 | `MuteLabel` | Mute label |
| 0x850 | `MuteSelect` | Mute mode |
| 0x858 | `ReverseSelect` | Reverse mode |
| 0x860 | `ReverseLabel` | Reverse label |
| 0x868 | `SetModeBox` | Set mode |
| 0x870 | `SetModeLabel` | Mode label |
| 0x878 | `KnobMenu` | Knob menu |
| 0x880 | `KnobResetMenu` | Reset menu |
| 0x888 | `KnobNormalizeMenu` | Normalize menu |
| 0x890 | `KnobNormalizeMultiselMenu` | Normalize selection |
| 0x898 | `PanWheel` | Pan |
| 0x8A0 | `PanLabel` | Pan label |
| 0x8A8 | `ResetStretchBtn` | Reset stretch |

The method table names `FormCreate`, `FormShow`, `GainWheelChange`,
`GainWheelRelease`, `SetModeBoxChange`, `MuteSelectChange`,
`ClipMutedBoxClick`, `TimeSelectRelease`, `ResetStretchBtnClick` and
`ChanSettingsBtnClick` at RVAs 0xA29930, 0xA2C080, 0xA2AD20, 0xA2AFE0,
0xA2ACB0, 0xA2CEF0, 0xA2CB50, 0xA2D490, 0xA2BFE0 and 0xA2CA30. This confirms
that the form edits timing, gain, pan, pitch, mute, reverse and stretch.

`TPLMergeArrangementForm` is 2016 bytes with 110 slots and class ref
0x9FA1D8. Its fields are `ArrSelect` (0x7A8), `ArrangementLabel` (0x7B0),
`ModeSelect` (0x7B8), `ModeLabel` (0x7C0), `PosSelect` (0x7C8) and
`PosLabel` (0x7D0). Merging therefore selects an arrangement, a merge mode
and a position.

The clip action strings add the editing vocabulary:

| RVA | Text |
|-----|------|
| 0x828D48 | `MakeUniqueClipNotUsed` / "Make clip unique when not used" |
| 0x8294C4 | "Automation clips merging approximation" |
| 0x8FAAFC | `edit clip fade` |
| 0x84C7FC | `insert audio clip` |
| 0xA2C848 | `clip properties set` |
| 0xA2D774 | `Pitch selected clips one semitone up` |
| 0x36FF48 | `Audio Clip` |
| 0x36FF6C | `Auto clip` |

Pattern clips and audio clips share one placement record shape in the model.
The source is either a pattern id or an audio source id. The reference mixer
has `TMixVoiceAudioClip` (960 bytes, 17 slots) and
`TMixVoiceAutomationClip` (920 bytes, 17 slots) for playback voices; those are
mixer voice classes, not the playlist clip record.

The Rust `PlaylistClip` keeps id, track, start, length, source offset, source
kind, gain, pan, pitch, mute, reverse, stretch and fade lengths. The clip
record byte layout and the exact field order are **open**. The property set is
**confirmed** by the form fields.

Editing is modeled by `move_clip`, `trim_clip`, `slip_clip`, `split_clip`,
`duplicate_clip`, `merge_clips` and `set_fades`. Overlap on one track is
refused. Split keeps the source offset of the right part. Merge requires the
same source and adjacent ends; the reference merge form has selectable modes,
so the exact merge policy is **candidate**. Fades are a linear model, not a
reference fade curve. Clip gain, pan, pitch, reverse and stretch are stored,
copied by the edit operations, and applied to Song mode note events (section
5). The exact reference render of those properties is still **open**.

Audio clips carry no sample data in this crate. Their placement, timing and
fade tests are real; audio decoding and playback are **open**.

## 3. Automation clips

`TPLMEnvEditor` is a 240-byte class with no virtual slots, class ref 0x9D5408,
unit `PLMEnv`. It is the automation envelope editor.

The point records are visible as extended RTTI:

| Type | Type-info RVA | Size | Role |
|------|---------------|------|------|
| `TAutomationControlPoint` | 0xEDDC5A | 0x18 = 24 B | One point |
| `TAutomationControlPoints` | 0xEDDC92 | 0x18 = 24 B | Point container |
| `TCreateAutoClipInfo` | 0xC076E2 | 0x14 = 20 B | Create-clip request |

`TMixVoiceAutomationClip` is 920 bytes with 17 slots in `Mixer.Voices`. It is
the playback voice, not the editor record.

The automation undo classes are:

| Class | Class ref | Size | Slots |
|-------|-----------|------|-------|
| `TUndoEvent_AutoClip` | 0xC0C2F8 | 40 | 3 |
| `TUndoEvent_CreateAutoClip` | 0xC0C8E8 | 48 | 3 |

The command strings pin the point operations:

| RVA | Text |
|-----|------|
| 0x9DA3BC | `automation add point` |
| 0x9DA30C | `automation delete point` |
| 0x9DA384 | `automation move point` |
| 0x9DA348 | `automation move tension` |
| 0x9DAE74 | `automation change point curve` |
| 0x9DB504 | `automation set point value` |
| 0x9DB094 | `automation paste point value` |
| 0x9DA288 | `automation step editing` |
| 0x9DA2C8 | `automation default tension` |
| 0x829068 | `Adding target links to automation` |
| 0x8294C4 | `Automation clips merging approximation` |

The minimum-point rules are explicit:

- `0x9DABD8`: "The automation LFO must have at least one point."
- `0x9DAC84`: "The automation envelope must have at least two points."

The 24-byte point is large enough for a tick, two doubles and a curve mode
(4 + 8 + 8 + 4 = 24). That field assignment is **candidate**; the exact
offsets are not read. The Rust point uses tick, value, tension and curve,
because the commands name all four.

The Rust `AutomationClip` keeps a target link, track, start, length, source
offset, mode, muted flag and sorted local points. `value_at` maps a song tick
to the local point range and interpolates. Linear and hold are direct; the
curve uses `t^(2^tension)`, which is a **model**, not a recovered formula.
Envelope removal keeps at least two points and LFO removal keeps at least one.
The clip cannot have two points on one tick. `AutomationMode::Lfo` is stored and
uses the one-point minimum, but `value_at` still reads the point list as an
envelope; the LFO oscillation rule is **open**.

The automation rows in the tracker and README move to Done with this section.
The exact target-link encoding and the envelope render path are **open**.

## 4. Time markers and regions

The playlist marker undo class is `TUndoEvent_PLMarker`: class ref 0xC0E5B0,
48 bytes, 3 slots. `TUndoEvent_PRMarker` (class ref 0xC0EA00) is the piano-roll
marker class; the two names are separate. The 48-byte undo event has a 24-byte
`TUndoEvent` base, so the playlist marker payload is about 24 bytes. The exact
payload fields are **open**.

`TAddMarkerSettingsForm` is 2000 bytes with 110 slots, class ref 0xD56BD8. Its
published fields are:

| Offset | Field |
|--------|-------|
| 0x7A8 | `CountSelect` |
| 0x7B0 | `CountLabel` |
| 0x7B8 | `SpacingSelect` |
| 0x7C0 | `SpacingLabel` |

That is a counted marker series: a count and a spacing. The Rust
`add_marker_series` follows it.

The marker and region command strings:

| RVA | Text |
|-----|------|
| 0x8DD278 | `Turn into region` |
| 0x8DD2A8 | `Turn into marker` |
| 0x8DE278 | `add region` |
| 0x8DE29C | `marker` |
| 0x8DE2B8 | `region` |
| 0x8DED38 | `Marker` |
| 0x8DED54 | `Region` |
| 0x8E0594 | `delete regions` |
| 0x8E87C0 | `quick rename regions` |
| 0xBB0CDC | `Marker ` |
| 0xBB0CF8 | `Added at ` |
| 0xBB0D18 | `Deleted` |
| 0xBB0FE8 | `Moved to ` |
| 0xBB514C | `Marker select mode` |
| 0xBB5180 | `Marker jump mode` |
| 0x91E3B4 | `Marker %d` |
| 0x9310D4 | `initialise_markers` |

The `TAddMarkerSettingsForm` count and spacing fields pin the marker-series
feature. The exact marker record layout and the time-signature marker path are
**open**.

`TTimeMarker4` and `TTimeMarkerChan` belong to `Mixer.Time` and are clock
markers, not playlist markers. They are not used as evidence here.

The Rust model keeps markers sorted by tick and regions sorted by start. A
marker has tick, name and color. A region has start, exclusive end, name and
color. The model supports add, remove, rename, next/previous marker,
marker series, marker-to-region and region-to-marker conversion. `next_marker`
and `previous_marker` are strict comparisons; the reference marker jump mode
implies this, but the exact wrap rule is **candidate**.

The MARKER SELECT and MARKER JUMP modes are not UI code here. They name the
navigation behavior that the Rust `next_marker` and `previous_marker` methods
model.

## 5. Song mode vs Pattern mode

The playback mode is a toolbar control with two states. The reference strings
state the rule:

| RVA | Text |
|-----|------|
| 0x98AA18 | `Toolbar: Playback mode` |
| 0x98AB3C | `Toolbar: Song mode` |
| 0x98B730 | `Notice we are now in Song (SONG) mode. This plays the loops in Playlist.` |
| 0x98C01C | `Switch to Song (SONG) mode and press the Play button to hear the Pattern in the Playlist` |
| 0x98BF3C | `Your beat is now in Pattern 1. Drag that into the Playlist on Track 1's header.` |
| 0x98C0DC | `You can now repeat the pattern as many times as you like and build your song around it.` |
| 0x9CE088 | `SONG` |
| 0x98B7F8 | `Start and stop the Playlist with the toolbar icon. Or the main Transport controls.` |

So Pattern mode plays the selected pattern, and Song mode plays the clips on
the playlist tracks. The exact state machine, the pattern-change rule while
the transport runs, and the loop behavior are **open**. The UX rule is
**confirmed** by the strings.

The Rust model has `PlayMode::{Pattern, Song}`. `Playlist::events` switches on
the mode:

- **Pattern mode** tiles the selected pattern from the start of the range. A
  whole-bar pattern repeats on bar boundaries that follow the time-signature
  map, so a 1-bar pattern repeats after 384 ticks in 4/4 and after 288 ticks
  in 3/4. A partial pattern repeats on its own tick length. A note past the
  loop length of its section is dropped or trimmed. Notes keep their
  velocity, pan, pitch, slide and porta fields. The event track is zero
  because a pattern is not a playlist track.
- **Song mode** reads pattern clips on audible tracks. Track mute and solo are
  applied. A clip's source offset shifts the pattern notes, and the clip end
  trims note lengths. For a clip that starts on a bar line and is not
  stretched, the pattern length is mapped from the clip start, so a clip that
  crosses a change uses the shorter or longer bars of both sections and drops
  notes past the mapped length. Other clips keep the pattern's own tick
  length. Audio and automation clips produce no note events in this path.
- **Clip properties in Song mode** are applied to each note event. The event
  gain is the clip gain times the fade gain at the note tick. The clip pan is
  added to the note pan and clamped to -64..=64. The clip pitch in cents is
  added to the note pitch. A reversed clip mirrors its source window, and a
  stretched clip maps source ticks to timeline ticks by the stretch ratio.
  The event keeps `reversed` and `stretch` so a renderer can reverse and
  resample audio in the same way. `gain` already includes the fade; do not
  multiply by `fade` again. Pattern mode uses unchanged values.
- **Limits:** pattern notes keep their source ticks. The map changes the loop
  and trim length, not the note positions inside a loop. Bar numbers follow an
  off-bar change, but pattern content lines up with the bar grid only when the
  change sits on a bar line. A stretched clip keeps the pattern's own tick
  length. Audio clips still produce no events, so the clip properties are
  stored for audio but not rendered.

The pattern-mode tiling is a model. The reference tutorial says the same
pattern can repeat, but the exact repeat ownership (clip length or pattern
length) is not read. The Rust code repeats on the pattern length and does not
loop a pattern inside one clip.

## 6. Time-signature changes

The reference has no playlist time-signature RTTI class, so the record layout
is **open**. The command and message strings pin the feature:

| RVA | Text |
|-----|------|
| 0x1087B44 | `add time signature change` |
| 0x1088791 | `edit time signature change` |
| 0x108256D | `Time signature conflict\|The playlist already has defined time signatures in that section, do you want to clear them first ?` |
| 0x10824E8 | `Time signature change` |
| 0x108265B | `Time signature denominator` |
| 0x1093325 | `Time signature numerator` |
| 0x1067553 | `Beats per bar (time signature numerator)` |
| 0x10923E2 | `\|Sets the current playlist time signature to this pattern's time signature` |
| 0x108E09E | `\|Imports time signatures into the piano roll` |

The conflict string states that the playlist keeps a change list and that a
change applies to a timeline section. The numerator, denominator and beats-per-
bar strings name the two fields. `TPRTimeSigForm` is the time-signature form:
class ref 0xCD2FC8, 2000 bytes, 110 slots, parent `TFLBaseVectorForm`, unit
`PRTimeSig`, type info 0xCD3448. Its resources name `okbtn`, `resetbtn`,
`vectorpanel1.numselect`, `numlabel`, `denselect` and `denlabel`, so the form
edits a numerator and a denominator. The field offsets are **open**.

The marker menus `EEMarkerAddTimeSigMenu` (0xD6712F) and
`EEMarkerEditTimeSigMenu` (0xD66ED5) put add and edit on the timeline marker
menu, and `TMidTimeSigList` (48 B, 6 slots, unit `MIDIFileParser`) is the MIDI
import list for the same values. `TMidTimeSigListXF` is its extended variant.

A `TPRTimeSigForm` published-property dump gives 129 properties; the resource
names above are the controls used here.

### Model

The Rust `TimeSignature` holds `numerator` 1..=64 and `denominator`, a power
of two up to 64. Both limits are **candidate**: the form has two numeric
selects, but the recovered ranges are not read. The 96 PPQ grid gives
`ticks_per_beat = 384 / denominator` and `bar_ticks = ticks_per_beat *
numerator`, so 4/4 is 384 ticks and 6/8 is 288 ticks.

`TimeSigMap` keeps changes sorted by tick with a required change at tick zero.
`set` replaces a change at the same tick, and `remove` refuses tick zero
because the project always has a signature. A change starts a new bar: a
partial bar before a change counts as one bar, so a change off the bar line
still increments the bar number. The fields are private, so an invalid
signature cannot be built and the bar math cannot divide by zero.

`Playlist` wraps the map with `time_signatures`, `time_signature_at`,
`set_time_signature`, `remove_time_signature`, `bar_beat`, `bar_tick` and
`pattern_length`. The bar and beat functions walk each change segment, so a
4/4 section followed by a 3/4 section keeps correct bar numbering.
`length_for_bars(start, bars)` returns the ticks from a start tick to the
start of the bar `bars` bars later, using the same bar numbering as `bar_beat`
and `bar_tick`. An off-bar change and a start inside a bar both stop at the
right bar line. `pattern_length` uses it for a pattern whose length is a whole
number of 4/4 bars; a partial pattern keeps its tick length. Pattern mode
repeats on that mapped length, and Song mode uses the length at the clip start
for its note trim when the clip starts on a bar line and is not stretched.

## 7. Rust mapping and tests

| Reference part | Rust type |
|----------------|-----------|
| `TPLArrangement` | `Playlist` |
| `TPLTrackInfo` / `TPLTrackControls` | `Track` |
| Clip property form | `PlaylistClip` |
| `TPLMEnvEditor` / 24-byte point | `AutomationClip`, `AutomationPoint` |
| `TUndoEvent_PLMarker` / marker form | `Marker`, `Region` |
| `TPRTimeSigForm` / time-signature commands | `TimeSignature`, `TimeSigMap`, `TimeSigChange` |
| Playback mode toolbar | `PlayMode` |
| Pattern and clip note resolution | `PlaylistEvent` |

`cargo test -p rustdaw-playlist` covers 36 tests:

- track ids, remove, reorder, mute and solo;
- clip defaults, property checks, overlap refusal and move;
- split, slip, trim, merge, duplicate and fade bounds;
- split with fades at the cut and merge fade restoration;
- pattern offset, trim and note-length clipping;
- Pattern mode tiling versus Song mode clip reading;
- automation point ordering, minimum counts, clip-local lookup and exact
  point boundaries;
- marker sorting, next/previous jump, duplicate ticks, marker series and
  region conversion;
- clip gain, pan, pitch and fade values on Song mode events;
- reversed and stretched clip time mapping;
- time-signature math, bar/beat conversion, change replacement and removal,
  off-bar changes and a later section's beat range;
- per-section bar lengths at off-bar changes and mid-bar starts, pattern
  length mapping, Pattern mode repeats on signature bar lines, a clip that
  spans a signature change, and a mid-bar clip;
- song end from clips.

## 8. Open questions

1. `TPLTrackInfo` field offsets and the 276-byte field map.
2. The clip record layout inside `TPLArrangement`; the form confirms the
   property set, not the record.
3. The 24-byte automation point offsets and the curve formula.
4. The playlist marker record layout and the 24-byte undo payload.
5. The exact Song/Pattern state machine, pattern-change rule and loop rule.
6. Audio clip storage, decoding and playback.
7. Automation rendering into an engine parameter lane.
8. The playlist time-signature record layout and the accepted numerator and
   denominator ranges.
9. The exact reference render of clip gain, pan, pitch, reverse, stretch and
   fades; the Rust event values are a model.

## 9. Verification

```text
reference: C:/Users/user/RustDAW/reference/reference-engine.dll
MD5:       60a4e5191250b2f4dbaf33c1bc11ca7b
class map: py -3 tools/rtti_map.py <dll> --class TPLArrangement
forms:     py -3 tools/rtti_map.py <dll> --class TPRTimeSigForm
           py -3 tools/rtti_map.py <dll> --class TPLClipPropForm
           py -3 tools/rtti_map.py <dll> --class TPLMergeArrangementForm
           py -3 tools/rtti_map.py <dll> --class TAddMarkerSettingsForm
type info: TPLTrackInfo 0xC0446A, TAutomationControlPoint 0xEDDC5A
tests:     cargo test -p rustdaw-playlist
lint:      cargo clippy -p rustdaw-playlist --all-targets -- -D warnings
```
