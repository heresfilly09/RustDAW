# Transport & Project — clock, metronome, loop, project files, export and MIDI

Scope: the Transport & Project components in the RustDAW plan. The reference is
the x64 Delphi engine (`reference-engine.dll`, MD5
`60a4e5191250b2f4dbaf33c1bc11ca7b`) and its host shell. The reference binaries
are **not present in this workspace**; `reference/` holds only its README. The
evidence below comes from the preserved PE triage, RTTI class dump, disassembly
dumps and the prior subsystem notes. RVAs and unit names are evidence labels,
not addresses used by the Rust code.

| Layer | Reference evidence | Rust module | Confidence |
|-------|--------------------|-------------|------------|
| Play / Stop / Record | `MyTransBtn` unit: `TCustomQuickBtn` 1280 B / 73 slots, `TSysBtn` 1296 / 73, `TQuickFocusBtn` 1312 / 82, action links 56 / 40; transport buttons are action-linked controls. No `TTransport` RTTI class. | `transport.rs` | button family confirmed; state rule candidate |
| Tempo / time signature | `TTempoMap` 104 B / 15 slots, `TTempoMapReader` 80 / 6, `TTempoMapIf` 16 / 15, `TFLStudioTempoMap` 32 / 6; 96 PPQ; `TPRTimeSigForm` 2000 / 110; `TMidTimeSigList` 48 / 6 | `transport.rs`, `tempo.rs`, playlist `time_sig.rs` | class sizes and PPQ confirmed; inverse tempo path model |
| Metronome | no metronome class or string in the preserved triage categories | `metronome.rs` | model; reference surface open |
| Loop points | `TUndoEvent_PatLoopInfo` 72 B / 3 slots in `Undo2`; playlist marker menu has a song-loop marker action | `loop_points.rs` | undo class and menu action confirmed; record layout and wrap rule open |
| Project save / load | `TFLProjectIntf` 40 / 38, `FlpLoad.TFlpChannel` 32 / 0, `TLoadFlpAction` 24 / 1, `TSavedProjectInfo` 56 / 0; `FLPFormat`; "Store data relative to the project file" | `project.rs` | classes and strings confirmed; FLP chunk layout not recovered |
| Audio export | `gui.RenderWindow`: `TRenderWorker`, `TMixDownWorker` 56 / 1; `TWorkerStep`; format controls `wavrenderform.formatbox.flacbox` / `mp3box`; `DitherBox`; host trace `/R /Ewav /F<project>` | `export.rs` | render worker and formats confirmed; dither algorithm open |
| MP3 export | `mp3box`, `mp3label`, `mp3bitratelabel`; bitrate control confirmed | `export.rs` | UI contract confirmed; encoder vendor not recovered |
| MIDI import / export | `MIDIFileParser`: `TMIDList` 48 / 6, `TMIDNextPrevList`, `TMidTempoList`, `TMidTimeSigList`, `TMarkerEvent` 48 / 2; `TMIDIForm` 4872 / 110 | `midi.rs` | parser class family confirmed; exact tag subset open |

## 1. Play, stop and record

The engine's UI keeps transport buttons in unit `MyTransBtn`. The RTTI dump has
no `TTransport` or `TPlayer` class, so the state machine is not a published
object. The classes that are present are the button controls and their action
links:

| Class | Size | Slots | Parent | Unit |
|-------|-----:|------:|--------|------|
| `TCustomQuickBtn` | 1280 | 73 | `TCustomSelector` | `MyTransBtn` |
| `TQuickBtn` | 1280 | 73 | `TCustomQuickBtn` | `MyTransBtn` |
| `TQuickCheckBox` | 1280 | 73 | `TCustomQuickBtn` | `MyTransBtn` |
| `TVectorCheckBox` | 1304 | 73 | `TQuickCheckBox` | `MyTransBtn` |
| `TSysBtn` | 1296 | 73 | `TQuickBtn` | `MyTransBtn` |
| `TQuickFocusBtn` | 1312 | 82 | `TQuickCustomControl` | `MyTransBtn` |
| `TCustomQuickBtnActionLink` | 56 | 40 | `TControlActionLink` | `MyTransBtn` |
| `TCustomQuickBtnRightMouseUpActionLink` | 56 | 40 | `TCustomQuickBtnActionLink` | `MyTransBtn` |

Two clocks coexist in the reference evidence. The tempo map stores musical
ticks and milliseconds; the mixer thread keeps a 32-bit sample counter
(`06-core-engine.md` section 3). The Rust transport therefore keeps a
**fractional tick** position and converts one block at a time with the tempo at
the current tick. That keeps the musical position exact at a tempo change while
the audio block stays sample-based.

The state rule in `transport.rs` is:

- `Stopped` does not move.
- `Play` starts from the current tick and remembers it as the launch tick.
- `Record` starts recording and uses the same launch rule. Pressing Play during
  recording switches to `Playing` without moving the launch tick.
- `Stop` returns to the launch tick.
- `Rewind` goes to tick zero.

The reference button wiring does not expose whether Stop returns to the launch
tick, to the loop start or to zero. `Stop` returning to the launch tick is a
**candidate**, documented in the module and in the open questions below.

`PlaybackSession` in `session.rs` joins the transport to the engine. It owns
one engine, one transport and one click voice, and it renders from the CPAL
callback. The notes are copied from the arrangement before the callback starts,
so normal playback does not build an event vector. While recording, a
note-event queue drives the MIDI take. `SessionHandle` sends play and stop
through atomics, and a stop epoch records a stop even when play follows before
the next block. The audio thread takes no lock. A stop clears the output block,
seeks the engine back to the launch tick and resets every instrument voice and
insert tail. A play seeks to the current tick, clears both engine queues and
schedules the notes again. Record opens one audio take through `Recorder` and
one MIDI take through `MidiRecorder`. The audio take receives the engine block
before the click; the MIDI take receives note-on and note-off at the block
where the sample falls, so an early stop clips an open note. The demo app
(`rustdaw-app`) opens the device with `CpalDevice::open_default`, moves the
session into the callback and reads `play`, `record`, `stop` and `quit` from
standard input.

## 2. Tempo and time signature

`TTempoMap` is 104 bytes with 15 slots in `LiveRecDefines`; `TTempoMapReader`
is 80 bytes with 6 slots and implements `ITempoMapReader` (16 / 6). The VST3
bridge has its own `TFLStudioTempoMap` (32 / 6) wrapper. The tempo record body
was recovered in `08-sequencer.md` section 1:

| Offset | Field |
|--------|-------|
| `+0x00` | start tick |
| `+0x04` | BPM |
| `+0x0C` | milliseconds per tick, `60000 / (bpm * 96)` |
| `+0x1C` | accumulated seconds |
| `+0x24` | second accumulator |

PPQ 96 is read through the global pointer at `0x11D7B40`. `RustDAW` keeps that
value as `PPQ` and adds `TempoMap::tick_at_ms`, the inverse of `ticks_to_ms`.
The inverse walks each tempo segment and returns a fractional tick, so the
transport and MIDI import can map both ways without drift.

Time signatures live in the playlist path. `TPRTimeSigForm` is 2000 bytes with
110 slots and unit `PRTimeSig`; its resources name `numselect` and `denselect`
inside `vectorpanel1`. Marker menus `EEMarkerAddTimeSigMenu` (0xD6712F) and
`EEMarkerEditTimeSigMenu` (0xD66ED5) are the add and edit actions. The playlist
conflict string says a section already has time signatures, which confirms a
sorted change list. MIDI has `TMidTimeSigList` (48 / 6) for the file side.

The Rust playlist map already had bar restart at each change. The transport now
exposes signature add/replace, bar and beat lookup, bar length, and tick, ms and
sample conversion. A change starts a new bar, including an off-bar change; that
matches the existing playlist model and is documented there.

## 3. Metronome

No metronome class or metronome string appears in the recovered RTTI class dump
or the triage string categories. The click may be implemented inside a form or
inside the engine without a named class, but that is not evidence. The Rust
model is therefore marked **candidate**:

- one click per beat from the time-signature map;
- the first beat of every bar is accented;
- a signature change starts a bar and gets an accent;
- normal and accent levels are separate, in dB;
- count-in is a number of bars, limited to 8;
- `ClickVoice` is a fixed-storage decaying sine burst, 880 Hz normal and
  1_760 Hz accent, 35 ms long.

The grid and voice are tested, and `PlaybackSession` mixes the click into the
same block as the engine output. The click offset adds the engine latency, so
it stays with the delayed instrument signal. The demo app enables the click by
default and accepts `--no-click`. The reference metronome routing remains open.

## 4. Loop points

`TUndoEvent_PatLoopInfo` is 72 bytes with 3 slots in unit `Undo2`. The playlist
marker state has a "song loop marker" command and marker select/jump modes
(`09-playlist.md` section 4). The exact loop record, the default loop length and
the wrap rule are not recovered.

`LoopPoints` keeps an enabled start-inclusive, end-exclusive range. The
transport reports a `LoopWrap` with the frame offset and the tick it jumps to,
and keeps the block overshoot. A position at or past the loop end wraps at
frame zero. `PlaybackSession` schedules the first pass and one pass ahead. A
wrap advances the pass counter and queues the next one, so the notes at the
loop start are already in the engine queue when the boundary arrives. A note
that crosses the loop end is cut at the boundary. Later passes use the sample
distance from the loop start, not absolute tempo-map ticks, so a tempo change
after the loop end does not stretch a pass. The demo app loops bars 0 to 4 and
accepts `--no-loop`; its default twelve seconds crosses the loop once.

## 5. Project save and load

The reference project format is FLP. The recovered classes are:

| Class | Size | Slots | Unit | Role |
|-------|-----:|------:|------|------|
| `TFLProjectIntf` | 40 | 38 | `FL_Project_Intf` | project interface |
| `TFLStudioProjectInfo` | 32 | 4 | `VST3Plug` | VST3 project info |
| `FlpLoad.TFlpChannel` | 32 | 0 | `FlpLoad` | loaded channel record |
| `TLoadFlpAction` | 24 | 1 | `TechUnit` | load action |
| `TSavedProjectInfo` | 56 | 0 | `TechUnit` | saved-project info |
| `TFLPathManager` | 128 | 1 | `FLPathManager` | path handling |

Strings confirm "project file", "Store data relative to the project file" and
the association settings. The FLP chunk layout, chunk ids and version rules are
**not** in the recovered evidence. Writing a byte-compatible FLP would be a
guess, so RustDAW writes a documented JSON document instead:

- `format: "rustdaw-project"`, `version: 3`;
- name, sample rate and playhead;
- full tempo map and time-signature list;
- loop range and metronome settings;
- tracks with id, name, gain, pan, mute, solo, arm and instrument;
- patterns with notes, controller lanes and pattern length;
- pattern clips, markers and regions;
- timeline audio clips with path, track, start, length, source offset and gain;
- automation clips with target, mode, points, curve and tension;
- unknown format or version is refused;
- track ids, notes, clips, markers, regions, audio clips and automation clips
  are validated on load.

The model deliberately keeps the musical content, not the FLP binary. FLP
compatibility remains an open item and is named in the README and final report.
A loaded audio clip re-decodes its source file at the project rate. Hosted VST3
state is saved with its plugin reference. Insert effect state inside a mixer
strip is still outside the document.

## 6. WAV and FLAC export

The render path is `gui.RenderWindow`. `TRenderWorker` is the base worker class,
`TMixDownWorker` is 56 bytes with one slot, and `TWorkerStep` names the worker
step. The render form has:

| Control | Meaning |
|---------|---------|
| `forms.wavrenderform.formatbox.flacbox` | FLAC choice |
| `forms.wavrenderform.formatbox.mp3box` | MP3 choice |
| `forms.wavrenderform.formatbox.mp3bitratelabel` | MP3 bitrate |
| `forms.wavrenderform.qualitybox.ditherbox` | dither |
| "OGG file..." | OGG choice |

The preserved trace header for the bucket-3 helper run shows the host command
line `/R /Ewav /F<one project>` with a 12 s run. That is direct evidence for an
offline WAV render switch.

The Rust renderer uses the same engine path as playback: it builds the lane
set, installs channel instruments, starts routing, schedules the arrangement,
renders blocks and trims the aligned latency. The schedule drops muted tracks
and, when any track is soloed, the tracks that are not soloed. Track gain scales
the note velocity and track pan adds to the note pan, because the engine has no
per-channel fader in this pass. It supports a tick range, a tail
in milliseconds and optional normalization. WAV writes 16-bit, 24-bit and
float; FLAC writes 16-bit through `flacenc`.

Dither is **not** implemented. The reference has a dither control, but the
algorithm, noise shape and bit depth rules are not recovered; the 16-bit path
uses plain rounding.

## 7. MP3 export

The MP3 choice and bitrate label are confirmed by the strings above. The
encoder behind the control is not in the recovered evidence, and the old README
line "Via LAME" was an assumption, not a recovered import. RustDAW uses the
pure-Rust `shine-rs` encoder, which accepts 8 to 48 kHz, 8 to 320 kbps and mono
or stereo. The default is 192 kbps.

The test encodes a rendered project, checks the MP3 frame sync, decodes the file
with Symphonia and checks the decoded peak. The reference encoder delay and
bitrate quality are not compared.

## 8. MIDI import and export

The reference parser is the `MIDIFileParser` unit. Its RTTI classes are
`TMIDList` (48 B, 6 slots), `TMIDNextPrevList` (48 / 6), `TMidTempoList` (48 / 6),
`TMidTimeSigList` (48 / 6) and `TMarkerEvent` (48 / 2). `TMIDIForm` is the
import/export form (4872 B, 110 slots). The typed tempo and signature lists
confirm that those meta events are first-class in the reference parser.

The Rust reader supports:

- `MThd` with format 0 or 1 and PPQ division; SMPTE and format 2 are refused;
- `MTrk` chunks with bounds checks;
- variable-length deltas up to four bytes;
- running status;
- note on/off, including note-on velocity zero as note-off;
- control change, program change and raw other channel messages;
- tempo (`FF 51`), time signature (`FF 58`), track name (`FF 03`) and end of
  track (`FF 2F`);
- SysEx is skipped and clears running status.

Import converts file ticks to 96 PPQ by rounding, builds a tempo map and a
time-signature map, pairs note-on and note-off per channel and key, puts control
changes into pattern controller lanes, and makes one pattern and one clip at
tick zero per track that has notes or controls. Export writes a conductor track
(name, tempo and signature) and one track per project track, with note on/off
from the arrangement events and controller points from the pattern lanes.
Program changes are read but are not mapped to an instrument, because the
project has no reference program-to-instrument table.

The reference may import MIDI channels into separate patterns or use the MIDI
form's mapping options. That mapping is not recovered; this model maps one MIDI
track to one project track.

## 9. Behavior decisions

| Decision | Evidence | Status |
|----------|----------|--------|
| Stop returns to the launch tick | no direct evidence | candidate |
| Tempo changes keep the musical tick | tempo map stores tick and ms | confirmed model |
| Signature change starts a new bar | playlist conflict string and existing map | confirmed model |
| Metronome accents bar starts | no reference class | candidate |
| Loop keeps overshoot | no reference field map | candidate |
| Project JSON format and version | FLP layout not recovered | RustDAW format |
| Render trims PDC latency | engine PDC path | confirmed in Rust |
| Live session gates the engine | `SessionHandle` atomic play/stop | confirmed in Rust |
| Record opens audio and MIDI takes | `Recorder` block feed and `MidiRecorder` note feed | confirmed in Rust |
| A stop is not lost by a fast play | stop epoch and note reset | confirmed in Rust |
| The loop re-arms one pass ahead | precomputed notes and loop-relative samples | confirmed in Rust |
| Playback does not build event vectors | note snapshot and click visitor | confirmed in Rust |
| Record queues MIDI events | record-only queue drained by block | confirmed in Rust |
| 16-bit export has no dither | dither control exists, algorithm open | gap |
| MP3 uses shine-rs | encoder vendor not recovered | RustDAW choice |
| MIDI track maps to one project track | reference mapping open | RustDAW rule |

## 10. Tests

`cargo test -p rustdaw-project` runs 54 tests:

- transport state, launch tick, tempo-aware advance, tick/ms/sample conversion,
  signature changes, loop wrap and overshoot;
- metronome grid, accent, signature change, range clipping, count-in, levels
  and click voice;
- loop range validation, containment and wrap;
- project JSON round-trip, file save/load, version/format refusal, clip and
  note validation, transport restoration;
- offline render, range, tail-independent frames, normalization, mute, solo
  and gain, WAV read-back, FLAC header and `claxon` decode, MP3 frame sync and
  Symphonia decode;
- MIDI byte round-trip, running status, velocity-zero note-off, control-lane
  import and export, VLQ bounds, import maps, project export/import and project
  import, truncated and SMPTE refusal;
- project controller-lane save and load;
- live session stopped silence, play and stop gating, resume from the launch
  tick, a stop followed by play between two blocks, click mixing after the
  engine block, click carry across a block, loop note re-arm, a tempo change
  after the loop end, and the loop change guard;
- Record captures one non-silent f32 audio take with the right start, frame
  count and end sample, and one MIDI take with the note clipped at the stop
  tick. A second test starts record during playback and captures the rest of
  the pass, including a note that starts after the punch-in. `rustdaw-engine` adds a seek
  test for the clock, queue and instrument reset; `rustdaw-mixer` resets insert
  tails on a stop.

The engine alignment tests from the routing change add four tests:
`rustdaw-engine` has 48 unit tests plus the block-allocation integration test,
and `rustdaw-mixer` has the limiter-versus-bare-channel test.

## 11. Open questions

1. The exact Play/Stop/Record button action chain and the Stop position rule.
2. Whether the reference metronome is a named class, and where its click is
   mixed into the output.
3. The loop record field layout and whether the loop re-arms note scheduling.
4. The FLP chunk format, version rules and plugin state chunks.
5. The reference dither algorithm and noise shaping.
6. The MP3 encoder and its bitrate mode behind `mp3bitratelabel`.
7. The MIDI import mapping options in `TMIDIForm` and the reference channel to
   pattern rule.
8. Whether the render window uses the loop range when it renders.
9. The reference transport button layout and the exact Stop position rule. The
   demo app uses standard-input commands, not a recovered button map.
10. Record starts at the current position. A note that is already held when
    record starts during playback is not in the MIDI take. The take stays in the
    session and is not committed to a track or written to disk.
11. The session takes a note snapshot when it is built. Arrangement edits need
    a new session; the demo does not edit the song while it runs.
