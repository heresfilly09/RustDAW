# Project format and export

Scope: subsystems 18 and 19. Project save/load and export in Rust are in
`11-transport-project.md`; this note records the reference containers.

## 1. Evidence

| Class | Unit | Size | Slots | Parent |
|-------|------|------|-------|--------|
| `TFLProjectIntf` | `FL_Project_Intf` | 40 | 38 | `TObject` |
| `TFLProject` | `FL_Project` | 104 | 38 | `TFLProjectIntf` |
| `TFlpChannel` | `FlpLoad` | 32 | 0 | `TObject` |
| `TPluginPresetInfo` | `FlpLoad` | — | — | string/RTTI only |
| `TThreadedSampleLoader` | `FLPFormat` | 64 | 0 | `TObject` |
| `TRenderIntf` | `gui.RenderIntf` | 80 | 13 | `TObject` |
| `TRenderImplementation` | `gui.Render` | 96 | 13 | `TRenderIntf` |
| `TRenderForm` | `gui.RenderWindow` | 3,840 | 110 | `TFLBaseVectorForm` |
| `TWAVRenderForm` | `RenderWAV` | 3,096 | 110 | `TFLBaseVectorForm` |
| `TRenderThread` | `RenderWAV` | 112 | 4 | `TMixerThread` |
| `TRenderWorker` | `gui.RenderWindow` | 56 | 1 | `TObject` |
| `TMixDownWorker` | `gui.RenderWindow` | 56 | 1 | `TRenderWorker` |
| `TEncodeWorker` | `gui.RenderWindow` | 80 | 1 | `TRenderWorker` |
| `TAudioFileRenderer` | `Mixer.Rendering` | 80 | 0 | `TObject` |
| `TDWPRenderForm` | `RenderDWP` | 2,520 | 110 | `TFLBaseVectorForm` |
| `TDWPRenderThread` | `RenderDWP` | 96 | 4 | `TMixerThread` |

Strings: `FLPFormat`, `IEnumerable<FlpLoad.TFlpChannel>`, `TPluginPresetInfo`,
`project file` (12 hits), `WAV` (394), `FLAC` (34), `MP3` (33), `OGG` (15),
`dither` (8), `DitherBox`, `Dithering`, `forms.wavrenderform.formatbox.flacbox`,
`mp3bitratelabel`, `RenderWAV`, `TParseWAV`.

## 2. Reading

The project object is a 104-byte implementation behind a 40-byte, 38-slot
interface. `TFlpChannel` is a 32-byte record with no virtual slots; a project
holds a sequence of these. `TThreadedSampleLoader` is the asynchronous sample
load path for the project.

Export is a worker pipeline, not one function: a render interface
(`TRenderIntf`, 13 slots), a mixdown worker, an encode-init worker and an
encoder worker. `TWAVRenderForm` and `TDWPRenderForm` are the WAV and
DirectWave/render dialogs. `TRenderThread` and `TDWPRenderThread` are mixer
threads with 4 slots. The format strings prove WAV, FLAC, MP3 and OGG output,
with dither controls and MP3 bitrate labels.

## 3. Limits

1. The FLP chunk layout is not decoded. `TFlpChannel` is 32 bytes, but its
   fields are not read; the file grammar is open.
2. The 38 project-interface slots are not decoded.
3. WAV/FLAC/MP3/OGG encoders are external modules or libraries; the engine
   strings name them but the codec bodies are not in this module.
4. The render pipeline's block size and dither algorithm are not read.

## 4. Rust mapping

`rustdaw-project` stores a versioned JSON project, exports WAV and FLAC, and
uses `shine-rs` for MP3 at 192 kbit/s; OGG is not implemented. The reference
format is a binary FLP; RustDAW does not claim compatibility. The render
pipeline maps to an offline mixdown loop, not the reference worker graph.

## 5. Reproduce

```bash
py -3 tools/rtti_map.py reference/reference-engine.dll --class TFLProject
py -3 tools/rtti_map.py reference/reference-engine.dll --unit RenderWAV
py -3 tools/rtti_map.py reference/reference-engine.dll --unit FlpLoad
grep -nE "FLPFormat|FLAC|MP3|OGG|dither" docs/re-notes/dumps/engine.triage.txt
```
