# Audio Recording — monitoring, multi-track takes, punch in/out, loop comping

Scope: the four Audio Recording components in the RustDAW plan. The evidence
is from `reference-engine.dll` (MD5 `60a4e5191250b2f4dbaf33c1bc11ca7b`,
preferred base 0x400000, `.text` RVA 0x1000 / raw 0x400). RVAs below are
evidence labels. The Rust crate is `crates/rustdaw-record`.

| Component | Reference evidence | Rust module | Confidence |
|-----------|--------------------|-------------|------------|
| Input monitoring | `TWAVMonitor` 112 B / 0 slots, unit `DSP_Monitor`; four external-input monitor menu entries; input level, volume and stereo separation strings | `monitor.rs` | class name, size and mode names confirmed; mode semantics candidate |
| Multi-track recording | `TAudioRecorder` 248 B / 4 slots, `TAudioRecorderTake` 200 B, `TRecChannel` 56 B / 10 slots with three subclasses; take buffer growth at `0x40000` samples; take name `%s (Take %d)` | `recorder.rs` | class sizes, take buffer fields and growth step confirmed; take header and file policy candidate |
| Punch in/out | `PunchIn`, `PunchOut`, `EEMarkerPunchRecMenu`; punch marker command strings and "Background punches" | `punch.rs` | names confirmed; marker record link candidate |
| Loop recording + comping | `TMidiLoopRecorder` 120 B (MIDI precedent), `TAudioRecorder` take list, "Group loop recorded takes", "Ignore silent takes", "Nothing to undo as nothing was recorded during that loop." | `looprec.rs` | loop and take-group names confirmed; audio comp record open |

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
| `+0x48` | i64 | capacity in samples |
| `+0x50` | i64 | written samples |
| `+0x80` | lock | take lock |

When `written + frames > capacity`, capacity grows by `0x40000` (262,144)
samples and the buffer is reallocated. The copy uses a function pointer from a
global table. This is **confirmed** by the body.

`0xE65F20` builds the take file name. It checks a 0x104 (260) character path
limit, splits a path on `/` and `\`, and writes flags at `+0xAC` and `+0xAD`.
The take name format string is `%s (Take %d)` at RVA `0x1060C15`. The 200-byte
take record is large enough for a name, a path, a sample buffer and format
fields; the exact header layout is **open**.

### 0.5 Recording strings

The custom string region sits in `.text` and is addressed by form data, not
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
| 0x107A325 | `Recording|What would you like to |record|?` |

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
