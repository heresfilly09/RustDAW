# Transport clock and tempo map

Scope: subsystem 4. The sequencer data is in `16-pattern-sequencer-data.md`;
this note covers the clock and tempo objects.

## 1. Evidence

| Class | Unit | Size | Slots | Parent |
|-------|------|------|-------|--------|
| `TTempoMapIf` | `TempoMapIntf` | 16 | 15 | `TObject` |
| `TTempoMap` | `LiveRecDefines` | 104 | 15 | `TTempoMapIf` |
| `TTempoMapReader` | `LiveRecDefines` | 80 | 6 | `ITempoMapReader` |
| `ITempoMapReader` | `FP_TempoMap` | 16 | 6 | `TObject` |
| `TFLStudioTempoMap` | `VST3Plug` | 32 | 6 | `IFLStudioTempoMap` |
| `TTempoDetector` | `DSP_TempoDetection2` | 32 | 0 | `TObject` |
| `TTempoDetectorEx` | `DSP_TempoDetection3` | 56 | 0 | `TObject` |
| `TTapTempoForm` | `TapTempo` | 2,016 | 110 | `TFLBaseVectorForm` |
| `TMidTempoList` | `MIDIFileParser` | 48 | 6 | `TMIDNextPrevList` |
| `TMidTimeSigList` | `MIDIFileParser` | 48 | 6 | `TMIDNextPrevList` |

Imports: `QueryPerformanceCounter`, `timeGetTime`. Strings: `PPQSelect`,
`12 PPQ`, `16 PPQ`, `24 PPQ`, `TempoEdit`, `TTempoMap`, `%d BPM`,
`Bar : Beat : Tick`, `TickCount`, `TickMarksx`.

## 2. Reading

The tempo map is an interface with a 104-byte implementation and a separate
80-byte reader. The VST3 bridge exposes the same map through
`IFLStudioTempoMap`/`TFLStudioTempoMap`. MIDI files carry their own tempo and
time-signature lists. The tap-tempo form is a UI consumer.

The tick base has three selectable presets: 12, 16 and 24 PPQ. The factory
timebase of 96 PPQ is outside knowledge, not read from this binary; the
sequencer notes use 96 PPQ for the Rust model and keep that distinction.

The clock uses `QueryPerformanceCounter` for high resolution and `timeGetTime`
for the millisecond path. Which one drives the audio thread is not read.

## 3. Limits

1. The 15 tempo-map slots are not decoded; the interface shape is known, not
   the method meanings.
2. The mapping from PPQ to samples and the handling of tempo changes inside a
   block are not read.
3. `TTempoDetector` and `TTempoDetectorEx` are separate DSP units; their
   algorithms are not read.
4. The 96 PPQ factory value remains outside knowledge.

## 4. Rust mapping

`rustdaw-project` owns the tempo map and time signatures; `rustdaw-sequencer`
runs at 96 PPQ and converts ticks to samples with the tempo map. Transport
position is sample based. The three reference presets are supported as
metadata, not as the internal grid.

## 5. Reproduce

```bash
py -3 tools/rtti_map.py reference/reference-engine.dll --class TTempoMap
py -3 tools/rtti_map.py reference/reference-engine.dll --unit LiveRecDefines
grep -nE "PPQ|TempoMap|BPM|Tick" docs/re-notes/dumps/engine.triage.txt
```
