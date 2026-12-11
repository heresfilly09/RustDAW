# Audio graph and routing

Scope: subsystem 2. The voice classes are in `05-mixer-voices.md`; this note
covers the module layer above them and the routing surface.

## 1. Evidence

| Class | Unit | Size | Slots | Parent |
|-------|------|------|-------|--------|
| `TProcessingModule` | `Mixer.Modules` | 16 | 1 | `TObject` |
| `TPluginModule` | `Mixer.Modules` | 64 | 1 | `TProcessingModule` |
| `TPluginRackModule` | `Mixer.Modules` | 112 | 1 | `TPluginModule` |
| `TChannelModule` | `Mixer.Modules` | 80 | 1 | `TPluginModule` |
| `TMixerTrackModule` | `Mixer.TrackModule` | 48 | 1 | `TProcessingModule` |
| `TMixerIntf` | `MixerInterface` | 16 | 12 | `TObject` |
| `TMixerImplementation` | `MixerImplementation` | 24 | 12 | `TMixerIntf` |
| `TAudioMixer` | `AudioComponents` | 64 | 7 | `TZComponent` |
| `TMixVoicePool` | `Mixer.Voices` | 72 | 0 | `TObject` |
| `TPLVoice` | `Mixer.Voices` | 136 | 0 | `TObject` |

Strings that name the surface: `routing` (19 hits: `Channel routing`,
`Track routing`, `Show mixer track routing in channel rack`, `Routing`),
`sidechain` (18 hits: `Sidechain selected to this track`, `Sidechain this
track to selected`), `insert` (80), `send` (140).

## 2. Reading

The module tree is a processing chain: a base processing module, a plugin
module, a plugin-rack module and a channel module. `TChannelModule` is the
per-channel wrapper; `TMixerTrackModule` is the track-level wrapper. The mixer
interface is a 12-slot façade (`TMixerIntf`) over a 24-byte implementation
(`TMixerImplementation`), matching the A/W pattern at a smaller scale.

`TMixVoicePool` and `TPLVoice` are the voice containers; the typed dynamic
arrays in the same unit (`TDynamicVoiceArray<TMixVoice…>`) hold one array per
voice class. The voice itself is 688-960 bytes and has the 17-slot table in
`05-mixer-voices.md`.

The routing strings prove channel and track routing plus sidechain selection.
They do not prove the port count, the matrix shape or the order of the module
chain. Those are read as behaviour in `05` for the voice path, not for the
whole graph.

## 3. Limits

1. The module slot body is one virtual method per class; its arguments and
   return value are not read.
2. Sidechain is a named action; the audio tap and the key input are not read.
3. The 12 mixer-interface slots are not decoded. `TAudioMixer` is the component
   holder, not necessarily the routing API.
4. No global graph object with node edges was found; the module chain and the
   voice pool are the structural evidence.

## 4. Rust mapping

| Reference | Rust |
|-----------|------|
| `TChannel` + insert rack | `ChannelStrip` with `InsertChain` |
| five send envelopes | `SendBank` / `AuxBus` |
| channel/track routing | `RoutingMatrix` |
| `TMixVoicePool` | engine `Lane` and voice list |
| `TMixerIntf` façade | `MasterBus` plus the mixer public types |

The Rust graph is explicit: lanes own processors, the mixer owns strips and
buses. No allocation is added on the render path.

## 5. Reproduce

```bash
py -3 tools/rtti_map.py reference/reference-engine.dll --unit Mixer.Modules
py -3 tools/rtti_map.py reference/reference-engine.dll --class TMixerTrackModule
grep -nE "routing|sidechain" docs/re-notes/dumps/engine.triage.txt
```
