# Mixer topology, gain staging, PDC and metering

Scope: subsystems 8, 9, 10 and 11. The voice, channel and buffer details are in
`05-mixer-voices.md`; this note covers the mixer runtime around them.

## 1. Evidence

| Class | Unit | Size | Slots | Parent |
|-------|------|------|-------|--------|
| `TAudioMixer` | `AudioComponents` | 64 | 7 | `TZComponent` |
| `TMixerIntf` | `MixerInterface` | 16 | 12 | `TObject` |
| `TMixerImplementation` | `MixerImplementation` | 24 | 12 | `TMixerIntf` |
| `TMixerTrackModule` | `Mixer.TrackModule` | 48 | 1 | `TProcessingModule` |
| `TChannelModule` | `Mixer.Modules` | 80 | 1 | `TPluginModule` |
| `TChannel` | `Channels` | 1,944 | 54 | `TChanPlugin` |
| `TPublicChannel` | `Channels` | 2,216 | 54 | `TChannel` |
| `TUndoEvent_MixerStates` | `Undo2` | 40 | 3 | `TUndoEvent` |
| `TWAVVolumeter` | `WAVScope` | 1,056 | 59 | `TQuickGraphicControl` |
| `TPeakLookahead` | `DSP_Lookahead` | 88 | 4 | `TBaseLookahead` |
| `TMixerTrackBtn` | `Mixer.Defines` | 1,016 | 59 | `TQuickGraphicControl` |
| `TPlugNameBtn` | `Mixer.Defines` | 1,280 | 73 | `TQuickBtn` |

Strings: `mixer` (406), `insert` (80), `send` (140), `routing` (19),
`sidechain` (18), `fader` (3), `pan` (28), `%.2f LUFS`, `-oo LUFS`,
`RMS based A-weighted loudness measurement`, `Comp RMS window`,
`Peak meter`, `Enable peak meters`, `Mixer.PDC`, `PDCMenu`,
`Bypass track latency compensation`, `Reset manual latency on all tracks`.

## 2. Reading

`TAudioMixer` is a 64-byte component with 7 slots; it holds the mixer, not the
channel data. The channel is the 1,944-byte `TChannel` with 54 slots; the
public view is 2,216 bytes. The 40-byte `TUndoEvent_MixerStates` stores mixer
state changes with three slots.

Gain staging is named by the controls, not by constants: horizontal and
vertical faders, the pan wheel, `Post effects, pre fader`, and the published
field literals `volume`, `pan`, `mute`, `solo`, `sendcount`, `sendlevel`. The
exact field offsets are still not read, so `ChannelStrip` is a behaviour model.

PDC is a named mixer feature (`Mixer.PDC`), with bypass and reset actions. The
`latency` keyword has 42 hits. No PDC delay field or chain walk is read.

Metering has two parts. `TPeakLookahead` is the 88-byte peak detector in
`DSP_Lookahead` (4 slots); `TWAVVolumeter` is the 1,056-byte scope meter. The
LUFS strings prove a loudness readout, and the RMS/A-weighting strings prove a
second measurement mode. The meter update path and the gating window are not
read.

`TMixVoice404` (class ref `0x9212F0`, 688 bytes, 17 slots, parent `TMixVoice`)
also appears in `Mixer.Voices`; it is a sixth voice class. Its class record and
slot array are read, but its role is not. The five-class inventory in `05`
predates this record and should be read as five documented voices plus this
extra class.

## 3. Limits

1. Gain constants and pan law are not read; the Rust strip uses a balance law
   with unity center, marked as a behaviour choice.
2. PDC delay storage and the latency-compensation walk are open.
3. LUFS gating, the RMS window and the A-weighting filter are not read. The
   Rust meter uses K-weighting and no gating, marked approximate.
4. The five send targets are still unnamed (`05` section 4.5.2).
5. `TMixVoice404` is not in the documented slot map.

## 4. Rust mapping

`ChannelStrip` (gain/pan/mute/solo), `SendBank`/`AuxBus`, `RoutingMatrix`,
`MasterBus` and `Meter` cover the four subsystems at behaviour level. Tests:
strip pan/gain/solo, sends pre/post, matrix sum, master ceiling, meter peak/RMS/
LUFS. The engine lane PDC covers insert latency, not reference PDC.

## 5. Reproduce

```bash
py -3 tools/rtti_map.py reference/reference-engine.dll --class TChannel
py -3 tools/rtti_map.py reference/reference-engine.dll --class TWAVVolumeter
py -3 tools/rtti_map.py reference/reference-engine.dll --class TMixVoice404
grep -nE "PDC|LUFS|RMS|Peak meter|fader|pan" docs/re-notes/dumps/engine.triage.txt
```
