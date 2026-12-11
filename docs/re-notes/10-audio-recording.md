# Audio Recording — monitoring, multi-track takes, punch in/out, loop comping

Scope: the four Audio Recording components in the RustDAW plan. The evidence
is from `reference-engine.dll` (MD5 `60a4e5191250b2f4dbaf33c1bc11ca7b`,
preferred base 0x400000, `.text` RVA 0x1000 / raw 0x400). RVAs below are
evidence labels. The Rust crate is `crates/rustdaw-record`.

| Component | Reference evidence | Rust module | Confidence |
|-----------|--------------------|-------------|------------|
| Input monitoring | `TWAVMonitor` 112 B / 0 slots, unit `DSP_Monitor`; four external-input monitor menu entries; input level, volume and stereo separation strings | `monitor.rs` | class name, size and mode names confirmed; mode semantics candidate |
| Multi-track recording | `TAudioRecorder` 248 B / 4 slots, `TAudioRecorderTake` 200 B, `TRecChannel` 56 B / 10 slots with three subclasses; take buffer growth at `frames + 0x40000`; take name `%s (Take %d)` | `recorder.rs` | class sizes, take buffer fields and growth step confirmed; take header and file policy candidate |
| Punch in/out | `PunchIn`, `PunchOut`, `EEMarkerPunchRecMenu`; punch marker command strings and "Background punches" | `punch.rs` | names confirmed; marker record link candidate; model sample-accurate |
| Loop recording + comping | `TMidiLoopRecorder` 120 B, `TUndoEvent_AudioRecBatch` 40 B / 3, `TAudioRecorder` take list, `Group loop recorded takes`, `Ignore silent takes`, empty-pass status | `looprec.rs` | loop and take-group names confirmed; comp is a take-stack workflow; comp record open |

## 0. Class and string map

### 0.1 Delphi classes

The RTTI scan of the reference module gives these recording classes:

| Class | Class ref | Size | Slots | Parent | Unit |
|-------|-----------|------|-------|--------|------|
| `TAudioRecorder` | 0xE66B10 | 248 | 4 | `TObject` | `Mixer.Recording` |
| `TAudioRecorderTake` | 0xE66998 | 200 | 0 | `TObject` | `Mixer.Recording` |
| `TRecChannel` | 0xEDC4D8 | 56 | 10 | `TObject` | `RecChan` |
| `TFruityRecChannel` | 0xC4E238 | 72 | 10 | `TRecChannel` | `RecChan.Defines` |
| `TCtrlRecChannel` | 0xC4E3B0 | 80 | 10 | `TFruityRecChannel` | `RecChan.Defines` |
| `TNoteRecChannel` | 0xC4E658 | 88 | 11 | `TFruityRecChannel` | `RecChan.Defines` |
| `TLoopingNoteRecChannel` | 0xC4E860 | 104 | 11 | `TNoteRecChannel` | `RecChan.Defines` |
| `TPLRecChannel` | 0xC4EA08 | 88 | 11 | `TNoteRecChannel` | `RecChan.Defines` |
| `TWAVMonitor` | 0x516458 | 112 | 0 | `TObject` | `DSP_Monitor` |
| `TUndoEvent_AudioRec` | - | 40 | 3 | `TUndoEvent` | `Undo2` |
| `TUndoEvent_AudioRecBatch` | - | 40 | 3 | `TUndoEvent` | `Undo2` |
| `TUndoEvent_FXTrackAudioRecAndLatency` | - | 32 | 3 | `TUndoEvent` | `Undo2` |

`TAudioRecorderAction` is not a RTTI class. The generic type names
`TQueue<Mixer.Recording.TAudioRecorderAction>` and
`TList<Mixer.Recording.TAudioRecorderTake>` prove that the recorder keeps a
FIFO of actions and a list of takes. The action record layout is **open**.

The `RecChan` hierarchy is shared with MIDI recording. The audio path uses
`TAudioRecorder` + `TAudioRecorderTake`; the `RecChan` classes cover note and
controller recording (see `08-sequencer.md`).

### 0.2 `TAudioRecorder` virtual slots

All four slots are real function starts:

| Slot | RVA | Read shape |
|------|-----|------------|
| 0 | 0xE6C9E0 | Copies two 16-byte state blocks from `this+0x2C` and `this+0x3C` into an out record at `+0x80` and `+0x90`, then logs |
| 1 | 0xE6C920 | Checks `this+0x3C`, takes a global lock, adds an entry through `0x7ACA0`, marks it through `0x7C760`, releases the entry through `0xE6C050` |
| 2 | 0xE6C8E0 | Calls the callback at `this+0x4C` with the context at `this+0x54`, under a global lock |
| 3 | 0xE6C9C0 | Calls the callback at `this+0x5C` with the context at `this+0x64` |

The two callback pairs and the two state blocks are **confirmed** by the
bodies. Their names (progress, completion, error) are **candidate**.

### 0.3 `TAudioRecorder` initializer

`0xE6C080` initialises the recorder:

- It zeroes a header and initialises a lock at `+0x2C`.
- It reads `+0x1C` (a source interface), calls `0xE65660` with `dx = 0xFF00`,
  and stores the result at `+0x24`. Three 4-byte properties are set on that
  object.
- It fills a 0x1C-byte format record and passes it to `0x274E80`.
- It branches on `[this+0x5C]` (values 1 and 2) and configures one of three
  depths: 0x20, 0x18 or 0x10 bits. This matches the 32-bit float, 24-bit and
  16-bit recording options in the UI.

So `+0x1C` is the input source, `+0x24` is the take writer, `+0x2C` and
`+0x3C` are state blocks, and `+0x4C`/`+0x5C` are callbacks (**confirmed**
offsets, **candidate** roles). The class is 248 bytes; the highest observed
offset is `+0x64`, so the rest is take/format state.

### 0.4 Take buffer

`0xE65D80` is the take append body:

| Offset | Type | Role |
|--------|------|------|
| `+0x40` | pointer | sample buffer |
| `+0x48` | i64 | capacity in frames |
| `+0x50` | i64 | written frames |
| `+0x80` | lock | take lock |

When `written + frames > capacity`, capacity grows by `frames + 0x40000`
(262,144) frames and the buffer is reallocated. The copy uses a function
pointer from a global table. This is **confirmed** by the body.

`0xE65F20` builds the take file name. It checks a 0x104 (260) character path
limit, splits a path on `/` and `\`, and writes flags at `+0xAC` and `+0xAD`.
The take name format string is `%s (Take %d)` at RVA `0x1060C15`. The 200-byte
take record is large enough for a name, a path, a sample buffer and format
fields; the exact header layout is **open**.

### 0.5 Recording strings

The custom string region sits in `.data` and is addressed by form data, not
by direct code references. These names are **confirmed** evidence of features:

| RVA | String |
|-----|--------|
| 0x106110D | `&Arm recording` |
| 0x1060FEE | `&32Bit float recording` |
| 0x106152E | `&Disk recording` |
| 0x1060C15 | `%s (Take %d)` |
| 0x1066246 | `Apply track level and mute when recording` |
| 0x1066811 | `Audio input` |
| 0x1066854 | `Audio input source` |
| 0x10671A1 | `Background punches` |
| 0x1067748 | `Blend recording` |
| 0x1069467 | `Compensate for latency when recording audio from an external device` |
| 0x106A489 | `Countdown before recording` |
| 0x106ECDE | `External input only` |
| 0x106ECA7 | `External and mixer input` |
| 0x1070E73 | `Get recording state` |
| 0x107159B | `Group loop recorded takes` |
| 0x10722A7 | `Ignore silent takes` |
| 0x1073511 | `Is loop recording enabled` |
| 0x1074C0C | `Loop record` |
| 0x1074C18 | `Loop recording` |
| 0x10760AD | `Monitor input` |
| 0x10760BB | `Monitoring: ` |
| 0x10669AD | `Audio recording` |
| 0x1076C27 | `No input selected` |
| 0x1076CB4 | `No punches` |
| 0x1061C54 | `One-click audio recording` |
| 0x107A76D | `PunchIn` / `PunchOut` / `Punches` |
| 0x107AEED | `Recording options dialog` |
| 0x107AF06 | `Recording precount` |

The same region holds `ExtInputMonitorOffMenu`, `ExtInputMonitorAutoMenu`,
`ExtInputMonitorOnMenu`, `ExtInputMonitorWhenArmedMenu`,
`ExtInputLevelWhenNotMonitoringMenu`,
`DelayBypassLatencyCompWhenRecordingMenu`,
`DelayDirectMonitoringMenuClick`, `AudioRecorderRoutingMenu` and
`RecAutoGroupTakesMenu` (form control names). They give the monitoring and
take policies named below.

## 1. Input monitoring

### 1.1 Evidence

- `TWAVMonitor` is 112 bytes with **zero** virtual slots in unit
  `DSP_Monitor` (**confirmed**). Its methods are plain functions, so no VMT
  entry names them. A direct xref search for the class ref found only RTTI
  records, so the constructor and field layout stay **open**.
- The monitor menu supplies four modes: `Off`, `Auto`, `On`, `WhenArmed`.
  A separate entry, "Show external input levels even when monitoring is off",
  proves that metering is independent of the monitor gate (**confirmed**).
- "Compensate for latency when recording audio from an external device" and
  `DelayBypassLatencyCompWhenRecordingMenu` prove a delay on the record
  monitor path (**confirmed** names, **candidate** tap point).
- "Audio input source", "Input volume", "Input stereo separation", "Input
  mapping", "Input disabled", "Missing external input" and "Auto switch to
  external input only" give the strip controls (**confirmed**).

### 1.2 Model

The Rust model keeps one `MonitorBus` with a list of `MonitorInput` records:

- `MonitorMode` is `Off`, `Auto`, `On`, `WhenArmed`. `Auto` is modelled as
  "armed and transport running" and `WhenArmed` as "armed"; the exact
  reference rule is **candidate**.
- Each input has a track id, gain, stereo separation (0 mono, 1 unchanged,
  2 wide) and an enable flag. Gain and separation reject non-finite values;
  separation is limited to 0..=2.
- `process` measures a peak level for every enabled source. It sums the
  sources into the monitor mix only when the mode monitors, the input is
  enabled and direct monitoring is off. Direct monitoring keeps the meters
  alive but leaves the software bus silent.
- A planar delay line implements monitor latency compensation. With latency
  `N` the first `N` output frames are silent, then the mix follows. Bypass
  copies the mix straight through.
- The level meter survives `Off` when `always_show_levels` is set. This is the
  "Show external input levels even when monitoring is off" rule.

### 1.3 Limits

- The monitor is a block model. The real device callback, ASIO routing and
  the input mapping from `AudioRecorderRoutingMenu` are **open**.
- `TWAVMonitor` field offsets are **open**. The Rust type is not a memory
  image of the 112-byte record.
- `Auto` mode and the direct-monitor tap are **candidate** interpretations.

### 1.4 Tests

`cargo test -p rustdaw-record` covers the four mode gates, gain and stereo
separation, metering with monitoring off, latency delay and bypass, direct
monitoring, invalid gain/separation and the armed gate.

## 2. Multi-track recording

### 2.1 Evidence

**Take factory.** `0xE65660` creates a take from a source object and a mode
word (`0xFF00`). It lazily creates one allocator through `0xE65910`, calls the
take constructor `0xE65F00` with that allocator, and either registers the take
through `0xE65790` (when `[take+0xAC]` is set) or frees it. The factory is
**confirmed**.

**Take constructor.** `0xE65F00` fills the 200-byte record:

| Offset | Type | Role |
|--------|------|------|
| `+0x18` | i64 | first timeline value; zeroed |
| `+0x20` | i64 | second timeline value; zeroed |
| `+0x28` | i64 | third timeline value; zeroed |
| `+0x40` | pointer | sample buffer, allocated with `0x40000` frames |
| `+0x48` | i64 | capacity in frames, set to `0x40000` |
| `+0x50` | i64 | written frames, set to zero |
| `+0x58` | lock | first critical section |
| `+0x80` | lock | second critical section |
| `+0xA8` | i32 | zeroed flag |
| `+0xAC` | u8 | registered flag, set to 1 at the end |
| `+0xAD` | u8 | second flag, zeroed |

The constructor checks the 0x104 (260) character path limit, splits the path
on `/` and `\`, checks the extension, opens the writer through `0x1130B0`, and
stores the stream. The three `+0x18/+0x20/+0x28` fields are **candidate**
start, end and write positions. The buffer, capacity, write position and both
locks are **confirmed** by the body and the append body.

**Append.** `0xE65D80` grows the buffer when `written + frames > capacity`:
`capacity = capacity + frames + 0x40000`. It then copies the block at
`buffer + written` and advances `written`. Both the growth formula and the
`0x40000` step are **confirmed**.

**Recorder format setup.** `0xE6C080` creates the take at `this+0x24` from the
source at `this+0x1C`, sets three 4-byte properties, builds a 0x1C-byte format
record and passes it to `0x274E80`. The record length is
`channels * 2 + 0x12` (minus 2 when there are no channels), the classic
WAVEFORMATEX `cbSize` rule (**confirmed** shape). The depth branch at
`this+0x5C` selects 24-bit (mode 1), 32-bit float (mode 2), 32-bit integer
(mode 3) or 16-bit (other) (**confirmed** branches, **candidate** mode labels).
The writer position at `this+0xC` is read from `0x1122D0` and written to the
take.

**Names.** Take names use `%s (Take %d)`, and `Get track recording file name`
reads the per-track file name. `&Arm recording`, `&Disarm recording`,
`&Disk recording`, `&32Bit float recording`, `Apply track level and mute when
recording`, `Recording starts playback`, `Countdown before recording` and
`Recording precount` are **confirmed** menu strings.

### 2.2 Model

- `Take` holds id, track, one-based index, name, optional disk path, format,
  start and end sample, capacity, planar samples and a peak. It starts with a
  `0x40000`-frame capacity and grows by `frames + 0x40000` when full, exactly
  like `0xE65D80`.
- `RecordFormat` carries channels, sample rate and `BitDepth`. The four depth
  variants follow the `0xE6C175` branches: 16-bit, 24-bit, 32-bit integer and
  32-bit float. Mode mapping is `from_mode`.
- `Recorder` arms tracks, opens one take per armed track at `start`, appends
  each block to the open take, and closes the takes at `stop`. Take names use
  the reference format and continue the per-track take number.
- `RecordOptions` maps the menu names: disk recording, bit depth, track level
  and mute, ignore silent takes, recording starts playback and precount bars.
- `apply_track_level` scales every appended sample by the track gain, and a
  muted track records zeros. `ignore_silent_takes` drops takes whose peak stays
  below `SILENCE_PEAK` (1e-6).

### 2.3 Limits

- The file writer is **open**. The model keeps the path and the take flags,
  but it does not write a WAV file. `Get track recording file name` and the
  `0x1130B0` file open are the evidence for the disk path.
- The take header fields `+0x18/+0x20/+0x28` and `+0xA8` are **candidate**.
- Track-to-input mapping (`AudioRecorderRoutingMenu`) is **open**. The Rust
  `process` takes a `(track, block)` list from the caller.
- The reference allocates the take buffer with `0x9410` and locks it at
  `+0x58` and `+0x80`. The Rust type is a safe `Vec<f32>`, not a byte image.

### 2.4 Tests

`cargo test -p rustdaw-record` covers one take per armed track, the exact
`0x40000` growth and the `frames + 0x40000` step, track level and mute,
silent-take removal, bad recorder state, continued take numbering, disk paths,
stereo plane integrity across two blocks, the precount and the four depth
branches.

## 3. Punch in/out

### 3.1 Evidence

- The class map has **no** punch class. `grep` of the 3,504 RTTI classes finds
  no `TPunch*`, and the `Mixer.Recording` unit has only `TAudioRecorder` and
  `TAudioRecorderTake`. Punch is therefore not a recorder object.
- The marker menu owns punch commands: `EEMarkerPunchRecMenu` (RVA
  0xD67571) and `EEMarkerPunchRecMenuClick` (RVA 0xD6D3CE). The playlist marker layer has
  `TUndoEvent_PLMarker` 48 B / 3 slots and `TAddMarkerSettingsForm` 2000 B /
  110 slots from `09-playlist.md`. This makes the playlist marker range the
  **candidate** store for the punch points.
- The status strings `PunchIn`, `PunchOut` and `Punches` sit together at RVA
  0x107A76D, followed by `No punches` at 0x1076CB4. `Background punches` at
  0x10671A1 and `&Enable recording markers` show that marker rendering and
  recording markers are separate options.
- `PUNCHER` and `Recording has stopped.` are **confirmed** UI strings.

### 3.2 Model

- `PunchRange` is a half-open sample range `in..out`. The in point must be at
  or after zero and strictly before the out point.
- `PunchRecorder` wraps a `Recorder`. With punch disabled it passes a running
  take straight through and never starts a take. With punch enabled it starts
  a take when the transport crosses the in point and stops at the out point.
- The start and stop are sample-accurate inside a block. The wrapper builds a
  sub-block for the frames inside `in..out` and appends only those frames. A
  single block can open and close a take when it contains both points.
- `PunchAction` reports whether the block crossed the in point, the out point
  or both.

### 3.3 Limits

The punch marker record is **open**: the reference stores punch points in the
playlist marker layer, but the marker flag or field that marks a punch is not
read. Punch UI, background rendering and recording-marker display are not
implemented; the Rust model exposes the range and the sample-accurate switch.

### 3.4 Tests

`cargo test -p rustdaw-record` covers a range inside one block, a punch-in in
the middle of a block, a punch-out on a later block, punch-off passthrough,
manual recording with punch off, and rejected ranges.

## 4. Loop recording and comping

### 4.1 Evidence

- `TMidiLoopRecorder` is 120 bytes with **zero** virtual slots in unit
  `LiveRec.MidiLoopRec` (**confirmed** RTTI record). The audio path has no
  separate loop class; `TAudioRecorder` owns the take list and
  `TUndoEvent_AudioRecBatch` (40 B / 3 slots, unit `Undo2`) batches the undo
  of a recorded pass (**confirmed** class, **candidate** role).
- The recorder options name the behaviour: `Loop record` (RVA 0x1074C0C),
  `Loop recording` (0x1074C18), `Is loop recording enabled` (0x1073511),
  `Group loop recorded takes` (0x107159B) and `Ignore silent takes`
  (0x10722A7) (**confirmed** strings). The form control
  `RecAutoGroupTakesMenu` confirms the auto-group option.
- "Nothing to undo as nothing was recorded during that loop." is the empty
  pass status string. It shows that a pass which records no audio creates no
  undo entry.
- No RTTI class and no string uses the word "comp" for comping. The `COMP`
  strings belong to the compressor and the A/B compare feature. Comping is a
  playlist workflow over the take stack: a time range plays one take from the
  stack. The comp record layout is **open**.

### 4.2 Model

- `LoopRange` is a half-open sample range. `LoopRecorder` opens one take pass
  when the transport enters the loop, copies only the frames inside the
  range, and closes the pass at the loop end.
- Each finished pass stores its kept take ids in `passes`. The take ids come
  from `Recorder::stop`, so an ignored silent pass produces an empty list and
  no group, matching the empty-pass status string. With `group_takes` off, the
  pass stores one entry per take instead of one group entry.
- `CompSet` keeps one `CompTrack` per playlist track. A `CompSegment` makes
  one take play over a half-open sample range. The default take is the latest
  take on the track until `set_default_take` selects another one.
- `CompSet::render` builds one output block: segment take first, then the
  default take, then the latest take. A sample outside every take is silent.
- `set_take` rejects an overlapping segment and a take from another track.
  `clear` removes every segment that overlaps the given range.

### 4.3 Limits

- The caller splits the transport at the loop end. The remainder of a block
  that crosses the loop point is not wrapped into a new pass (**candidate**
  host rule).
- The comp segment record is **open**. The reference shows take grouping but
  the binary does not name a comp structure.
- Loop playback, take-lane UI and waveform drawing are not implemented.

### 4.4 Tests

`cargo test -p rustdaw-record` covers one pass per repeat, loop trimming,
an empty silent pass with no group, ungrouped passes, blocks outside the loop,
latest-take comping, segment selection and the comp reject rules.
