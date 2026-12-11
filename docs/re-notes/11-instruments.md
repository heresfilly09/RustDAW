# Built-in Instruments — generators, editors and DSP blocks

Scope: the Built-in Instruments components in the RustDAW plan. The evidence
is from `reference-engine.dll` (MD5
`60a4e5191250b2f4dbaf33c1bc11ca7b`, preferred base 0x400000). RVAs below are
evidence labels. The Rust crate is `crates/rustdaw-instruments`.

The reference does not keep the generators as one class tree. A generator is a
channel plugin: the engine hosts it through the plugin rack, its editor is a
form in the engine, and its DSP is either an engine unit (`TS404`,
`DSP_MEnvelope`, `DSP_FFTFilter`) or a bundled Fruity plugin. The engine still
owns the channel, the mixer voice and the parameter surface. The sections
below separate what the binary confirms from what the model assumes.

| Layer | Reference evidence | Rust module | Confidence |
|-------|--------------------|-------------|------------|
| Generator channel | `TChanPlugin` 336 B / 34 slots, `TExPlugin` 312 B / 34, `TPluginRack` 368 B / 34, `TDSPPlugin` 200 B / 30; `TChannel` 1944 B / 54, `TPublicChannel` 2216 B / 54 | engine channel boundary | class sizes and slot counts confirmed; field map open |
| Shared modulation | `DSP_MEnvelope`: `TCustomMEnvelope` 160 B / 16 slots, `TMEnvelope` 208 B / 16, `TMLFO` 240 B / 16, `TMMap` 200 B / 17, `TArticulator` 56 B / 8; `TMEnvEditor` 5776 B / 92 with `EnvAttWheel`…`EnvRelWheel` and the LFO wheels | `common.rs` | classes and control names confirmed; curve math open |
| Subtractive synth | `TTS404` 256 B / 0 slots, unit `TS404`; `TMixVoice404` 688 B / 17 slots; oscillator, filter, FM/RM, LFO and envelope controls at 0xB55Fxx | `synth.rs` | control set confirmed; DSP open |
| Sampler | `TWAVSample` 376 B / 3, `TChanWAVSample` 1176 B / 3; `TChannelSample` 208 B, loop points 200 B, pool 128 B; panel and zone controls at 0x84Dxxx and 0x86Cxxx | `sampler.rs` | classes and zone controls confirmed; decode and resampler kernels open |
| Drum machine | `TStepSeqForm` 2704 B / 129, `TSSGrid` 8992 B / 59, `TChannelSelIndicator` 960 B / 59; pad, kit, loop and shuffle controls | `drums.rs` | form fields and kit strings confirmed; pad record and FX open |
| FM synth | `OP 1`..`OP 6`, `OPERATOR [1..6]`, `MOD MATRIX`, carrier and modulator strings; `TMixVoiceGenPlug` 688 B / 17 | `fm.rs` | six-operator parameter surface confirmed; matrix entries and DSP open |

## 1. Shared generator architecture

### Host path

A generator is not a standalone engine class. The channel hierarchy is:

| Class | Class ref | Size | Slots | Parent | Unit |
|-------|-----------|------|-------|--------|------|
| `TDSPPlugin` | 0xF2B5C0 | 200 | 30 | `TObject` | `DSP_Plugins` |
| `TExPlugin` | 0xEAE798 | 312 | 34 | `TDSPPlugin` | `PluginRacks` |
| `TChanPlugin` | 0xEAE9F0 | 336 | 34 | `TExPlugin` | `PluginRacks` |
| `TPluginRack` | 0xEAEC20 | 368 | 34 | `TExPlugin` | `PluginRacks` |
| `TChannel` | 0xBDDE58 | 1944 | 54 | `TChanPlugin` | `Channels` |
| `TPublicChannel` | see class map | 2216 | 54 | `TChannel` | `Channels` |
| `TPreviewChannel` | see class map | 2008 | 54 | `TChannel` | `Channels` |

`TChannelModule` (80 B, 1 slot, unit `Mixer.Modules`) over `TPluginModule`
(64 B, 1 slot) is the mixer-side module. The generator voice is a
`TMixVoice` subclass: `TMixVoice404` is 688 B with 17 slots, and
`TMixVoiceGenPlug` is also 688 B. The engine therefore holds a generator as a
channel plus a mixer voice; it does not own the generator DSP directly.

The editor side is `TWrapperSynthPanel` (class ref 0x898770, 1432 B, 82 slots,
unit `Wrapper.Panel`). It is the wrapper editor, not the generator DSP. The
form that edits envelopes and LFOs is `TMEnvEditor` (5776 B, 92 slots) in unit
`MEnvEditorFrame`. Its published fields are the shared modulation surface:

| Offset | Field | Role |
|--------|-------|------|
| 0x548 | `EnvAttWheel` | Attack |
| 0x550 | `EnvDecWheel` | Decay |
| 0x558 | `EnvSusWheel` | Sustain |
| 0x560 | `EnvRelWheel` | Release |
| 0x568 | `LFOPanel` | LFO panel |
| 0x570 | `LFOSpeedWheel` | LFO rate |
| 0x578 | `LFOTensionWheel` | LFO curve tension |
| 0x580 | `LFOSkewWheel` | LFO skew |
| 0x588 | `EnvTempoBtn` | Envelope tempo sync |
| 0x590 | `LFOTempoBtn` | LFO tempo sync |
| 0x598 | `LFOGlobalBtn` | Global LFO |
| 0x5a0 | `LFOPWWheel` | LFO pulse width |
| 0x5a8 | `LFOEnableBtn` | LFO on/off |
| 0x5b0 | `EnvEnableBtn` | Envelope on/off |
| 0x600 | `PtCurve0Menu` | Point curve 0 |
| 0x608 | `PtCurve1Menu` | Point curve 1 |
| 0x610 | `PtCurve2Menu` | Point curve 2 |

The commands `EnvAttWheel`, `EnvDecWheel`, `EnvSusWheel` and `EnvRelWheel`
confirm the ADSR control order. `LFOSpeedWheel`, `LFOTensionWheel`,
`LFOSkewWheel` and `LFOPWWheel` confirm that the LFO has rate, tension, skew
and pulse width. `LFOGlobalBtn` and `LFOTempoBtn` confirm global and tempo
sync modes. The exact curve, skew and tempo-sync formulas are **open**.

`TMLFO` is 240 bytes with 16 slots over `TCustomMEnvelope`. `TMEnvelope` is
208 bytes with 16 slots. `TMMap` is 200 bytes with 17 slots, and its subclass
`TVelMap` (720 B, 17 slots, unit `EnvMap`) is the velocity map. The extra
32 bytes in `TMEnvelope` and 80 bytes in `TMLFO` over the 160-byte base are
consistent with a point list plus LFO fields; the exact offsets are **open**.

`TArticulator` (56 B, 8 slots) and `TACArticulator` (64 B, 8 slots, unit
`Channels`) are the per-note articulator records. They are the hook for
velocity and articulation, not a generator.

### DSP helpers

| Class | Size | Slots | Unit | Role |
|-------|------|-------|------|------|
| `TFFTFilter` | 96 | 0 | `DSP_FFTFilter` | FFT filter block |
| `TResampler` | 352 | 1 | `DSP_Resample` | Sample-rate conversion |
| `TDeclicker` | see class map | — | `DSP_Declicking` | Click removal |
| `TDrumStretcher` | 128 | 0 | `DSP_DrumStretching` | Drum loop stretch |
| `TPitchDetector` | 56 | 0 | `DSP_PitchDetection` | Pitch analysis |

`TResampler` is the same 352-byte class used by the mixer voices. The
declicker classes confirm the declick path that the sampler settings expose.

### Rust shared layer

`common.rs` holds the one waveform set (`Sine`, `Triangle`, `Saw`, `Square`),
one linear ADSR state, equal-power pan and the MIDI-to-rate helpers. Every
instrument uses this layer, so an envelope or pan change applies to all four.
The `Adsr` ranges are a model, not a read reference range. The oscillator
shapes are the usual four; the exact reference tables are **open**.

## 2. Subtractive synthesizer

### Evidence

`TTS404` is 256 bytes with no virtual slots, class ref 0x791F48, unit `TS404`.
The mixer voice `TMixVoice404` is 688 bytes with 17 slots, class ref 0x9212F0,
unit `Mixer.Voices`. The pair is the generator-side record and the playback
voice.

The generator editor control block starts at 0xB55E00. The confirmed control
names and RVAs are:

| RVA | Control | Model field |
|-----|---------|-------------|
| 0xB55FF4 | `TS404Label` | Generator label |
| 0xB56005 | `Osc1CoarseWheel` | `osc1_coarse` |
| 0xB56202 | `Osc1FineWheel` | `osc1_fine` |
| 0xB561F0 | `Osc1PWWheel` | `osc1_pw` |
| 0xB56216 | `Osc1ShapeSelect` | `osc1_wave` |
| 0xB5602F | `Osc2CoarseWheel` | `osc2_coarse` |
| 0xB5601B | `Osc2FineWheel` | `osc2_fine` |
| 0xB56147 | `Osc2PWWheel` | `osc2_pw` |
| 0xB5622C | `Osc2ShapeSelect` | `osc2_wave` |
| 0xB56059 | `OscMixWheel` | `osc_mix` |
| 0xB56045 | `FMAmountWheel` | `fm_amount` |
| 0xB5606B | `RMAmountWheel` | `rm_amount` |
| 0xB56159 | `SelectOscSync` | `osc_sync` |
| 0xB5616D | `FilterTypeSelect` | `filter` |
| 0xB56091 | `TSFCutWheel` | `cutoff_hz` |
| 0xB5607F | `TSFResWheel` | `resonance` |
| 0xB560A3 | `TSFEnvWheel` | `filter_env` |
| 0xB560B5 | `LFO1AmountWheel` | `lfo_amount` |
| 0xB560CB | `LFO1FreqWheel` | `lfo_rate_hz` |
| 0xB56184 | `LFO1ShapeSelect` | `lfo_wave` |
| 0xB5619A | `LFO1TargetSelect` | `lfo_target` |
| 0xB5610A | `TSAttackWheel` | `amp.attack` |
| 0xB5611E | `TSDecayWheel` | `amp.decay` |
| 0xB56131 | `TSSusLevelWheel` | `amp.sustain` |
| 0xB561DB | `TSSustainWheel` | Sustain control |
| 0xB561C6 | `TSReleaseWheel` | `amp.release` |

The block also names `DistThresWheel`, `DistAmountWheel` and `DistTypeSelect`
(0xB560DF, 0xB560F4, 0xB561B1). Those belong to the generator distortion, not
to the oscillator or filter. The Rust synth does not model distortion; the
open item is listed under Open questions.

Two sustain controls (`TSSusLevelWheel` and `TSSustainWheel`) exist. The
model keeps one sustain value because one level is enough for the ADSR; the
second control is a **candidate** duplicate or a different sustain mode.

### Model

`SubSynth` keeps 16 voices. A voice has two oscillator phases, two increments,
one LFO phase, one ADSR state, two filter integrator states and the note pan.

- **Tuning:** oscillator 1 uses the note key plus `osc1_coarse` semitones and
  `osc1_fine` cents. Oscillator 2 uses the same key plus its own coarse and
  fine values. The note `pitch` field is added as cents.
- **Mix:** `osc1 * (1 - osc_mix) + osc2 * osc_mix`.
- **FM:** oscillator 2 offsets the phase of oscillator 1 by
  `osc2 * fm_amount * 0.5` cycles. This is a phase-modulation model, not a
  recovered `TTS404` path.
- **RM:** the mix is multiplied by `1 - rm_amount + rm_amount * osc2`.
- **Sync:** when oscillator 2 wraps and `osc_sync` is set, oscillator 1 resets
  to phase zero. The reference names the control; the exact reset point is
  **candidate**.
- **Filter:** a topology-preserving state-variable filter. The cutoff is
  `cutoff_hz * 2^(filter_env * env * 4) * lfo_filter`, clamped to
  `20..=0.45 * sample_rate`. `resonance` maps to damping `2 - 1.9 *
  resonance`. The three outputs are low-pass, high-pass and band-pass.
- **LFO:** free-running per voice. Pitch target is about one semitone at full
  amount, filter target is two octaves, amplitude target is a linear gain.
  `lfo_tension`, `lfo_skew` and tempo sync are not modeled.
- **Envelope:** the one ADSR drives amplitude and the filter envelope amount.
  The reference editor has both an envelope and a filter-envelope wheel; one
  envelope is a model choice.
- **Output:** velocity scales the signal, `gain` clamps the result, and
  `add_panned` places the mono voice with equal-power pan.
- **Voice limit:** 16. A 17th note steals the oldest voice.

The exact `TTS404` DSP, its filter topology and its FM/RM depths are **open**.
The control set is **confirmed** by the editor names and RVAs.

### Tests

`cargo test -p rustdaw-instruments synth::` covers:

- A4 sine at 48 kHz has 440 rising zero crossings per second.
- Coarse +12 doubles the crossing count.
- A low cutoff lowers the RMS by more than half.
- Note-off runs the release and frees the voice.
- A bad cutoff, coarse tune and sample rate are rejected.
- The 17th note steals the oldest voice and stays finite.
- Oscillator sync changes the waveform.

## 3. Sampler

### Evidence

The sample classes are split between the WAV layer and the channel layer:

| Class | Class ref | Size | Slots | Parent | Unit |
|-------|-----------|------|-------|--------|------|
| `TWAVSample` | 0x28FED8 | 376 | 3 | `TObject` | `WAV` |
| `TCompressedWAVSample` | see class map | 400 | 3 | `TWAVSample` | `WAVFiles` |
| `TChanWAVSample` | 0x5CE550 | 1176 | 3 | `TWAVSample` | `Instruments` |
| `TChannelSample` | 0x697468 | 208 | 0 | `TObject` | `il.ChannelSample` |
| `TChannelSampleLoopPoints` | 0xBDDB80 | 200 | 0 | `TObject` | `Channels` |
| `TChannelSamplePool` | see class map | 128 | 0 | `TObject` | `ChannelSamplePool` |
| `TChannelSamplePoolItem` | 0xA21D48 | 104 | 0 | `TObject` | `ChannelSamplePool` |

`TChanWAVSample` is the generator-side sample object. It is 1176 bytes, 800
bytes larger than `TWAVSample`. The earlier voice work found five 0xA0-byte
send-level envelopes at `+0x170`, so the channel sample carries level data in
addition to the raw frames.

`TChannelSample` has 23 published properties and no field table. Its property
names are therefore **open**; the class size and unit are confirmed.
`TChannelSampleLoopPoints` (200 B) is large enough for the sample id, two loop
frames, crossfade length and snap fields that the render form exposes.

The editor surface has two parts. The sampler panel is
`SamplerPanel` at 0x86CDE1 with:

| RVA | Control | Model field |
|-----|---------|-------------|
| 0x86CDF4 | `MiddleNoteSel` | `Sample::root_key` |
| 0x86CF08 | `LowNoteSel` | Layer `key_low` |
| 0x86CF19 | `HighNoteSel` | Layer `key_high` |
| 0x86CF2B | `NumChansSel` | Channel count; not modeled |
| 0x86CEE3 | `FineTuneEdit` | Fine tune; not modeled |
| 0x86CF64 | `ResampleBox` | Interpolation mode; model uses linear |
| 0x86CEA9 | `TempoSyncBox` | Tempo sync; **open** |
| 0x86CED2 | `PitchDetectBtn` | Pitch detection; **open** |
| 0x86CE74 | `SmpRateEdit` | Sample rate |
| 0x86CEF6 | `FormatLabel` | Sample format |

The DW render form `TDWPRenderForm` (2520 B, 110 slots, unit `RenderDWP`)
adds the multisample zone fields:

| RVA | Control | Model field |
|-----|---------|-------------|
| 0x84DB53 | `MIDILowNoteSelect` | Zone key low |
| 0x84DBA3 | `MIDIHighNoteSelect` | Zone key high |
| 0x84DBCE | `ZoneKeySteps` | Key zone step control |
| 0x84DC16 | `ZoneVelocitySteps` | Velocity zone steps |
| 0x84DBF3 | `ZoneOffset` | Zone offset |
| 0x84DD5C | `EnableLoopingBox` | `Sample::loops` |
| 0x84DD8A | `dwLoopStart` | `Sample::loop_start` |
| 0x84DDAC | `dwCFLength` | Loop crossfade; **open** |
| 0x84DDF4 | `dwLoopSnap` | Loop snap; **open** |
| 0x84DE7E | `DeclickInBox` | `declick_in` |
| 0x84DE91 | `DeClickOutBox` | `declick_out` |
| 0x84DEE0 | `dwMultiSample` | Layer set |
| 0x84DD0C | `LinkVelGainBox` | Velocity to gain; part of layer gain |

`TResampler` (class ref 0x278980, 352 B, 1 slot, unit `DSP_Resample`) is the
resampling block. The model uses a linear interpolator and the
`TDeclicker` gate for fade-in and fade-out. The reference interpolation mode
is selected by `ResampleBox`; its exact kernels are **open**.

### Model

`Sample` is one mono frame vector with a sample rate, a root key and a loop.
It accepts any non-empty finite frame vector. `set_loop` requires at least two
frames and an end inside the sample, so a voice cannot divide by a zero loop
length.

`SamplerLayer` is one key and velocity zone. Layers in different groups stack,
which models a key or velocity layer. Layers in the same non-zero group are
round-robin variants; each note-on advances that group's counter and picks the
next variant. `group` is 0..15.

`Sampler` keeps up to 64 samples, 32 layers and 16 voices. A note-on selects
every matching group, picks one variant per group and starts one voice for
each. A new voice starts at position zero:

- Playback rate is `sample_rate / engine_rate * 2^((key - root + cents / 100) / 12)`.
- Linear interpolation reads the next frame; at a loop end it reads the loop
  start, so the seam crosses correctly.
- A loop wraps by the loop length.
- A one-shot voice ends when the position passes the last frame.
- A declick fade-in ramps the start. Note-off sets the fade-out; the voice is
  freed when the level reaches zero.
- The note velocity scales the sample, `gain` scales the instrument and pan
  uses the shared equal-power law.
- A 17th voice steals the oldest.

Tempo sync, pitch detection, crossfade length, loop snap and the resampler
kernels are **open**.

### Tests

`cargo test -p rustdaw-instruments sampler::` covers:

- The root key plays the frames at their own rate.
- An octave up doubles the rate and skips every other frame.
- A loop repeats the loop range.
- Key and velocity zones select the right layer, and a miss is silent.
- Two group-0 layers stack in one voice group.
- A loop that starts above zero wraps inside the range.
- Round-robin alternates two variants in one group.
- Declick fades in, releases and frees the voice.
- An invalid loop, unknown sample and bad group are rejected.

## 4. Drum machine

### Evidence

The 3,504-class map has no pad-instrument class. The drum workflow is the
step-sequencer channel view: the grid is `TSSGrid` (class ref 0xECA640,
8992 B, 59 slots, unit `Patterns`). Its editor is `TStepSeqForm` (class ref 0xC2D518, 2704 B,
129 slots, unit `StepSeq`), and the channel indicator is
`TChannelSelIndicator` (class ref 0xC2D218, 960 B, 59 slots, unit `StepSeq`).

`TStepSeqForm` publishes the drum and kit controls:

| Offset | Field | Role |
|--------|-------|------|
| 0x778 | `SSGroupMenu` | Step group |
| 0x798 | `SSPlayBtn` | Play the step grid |
| 0x7e0 | `LoopCtrlBtn` | Loop control |
| 0x7f0 | `SSLoopStepsMenu` | Loop step range |
| 0x7f8 | `SSLoopChannelsMenu` | Loop channel range |
| 0x808 | `ShuffleSlider` | Shuffle amount |
| 0x8b0 | `PatternLengthSelect` | Pattern length |
| 0x928 | `GenreSelect` | Kit genre |
| 0x930 | `ReplaceAllSamplesBtn` | Replace all pad samples |
| 0x940 | `KitPopup` | Kit menu |
| 0x948 | `SendToPlaylistBtn` | Send the grid to the playlist |
| 0x958 | `LSReplaceAllSamplesMenu` | Loopstarter sample replace |
| 0x970 | `LSGenerateAllStepsMenu` | Loopstarter step generate |
| 0x980 | `TempoSyncBox` | Tempo sync |
| 0x9a8 | `KeyBtn` | Key control |
| 0x9b0 | `ScalePopUp` | Scale menu |
| 0x9b8 | `RootNoteSep` | Root note separator |
| 0x9c8 | `Samples1` | Sample column |

The string block repeats the same vocabulary:

| RVA | Text |
|-----|------|
| 0x106C303 | `Drum machine` |
| 0x106C310 | `Drum pads` |
| 0x106C362 | `DrumKits` |
| 0x106C36B | `DrumSynth` |
| 0x107B2B9 | `Remap zone(s) as drumkit` |
| 0x107CA64 | `Save entire kit as pad presets...` |
| 0x107AE42 | `Record to step sequencer` |
| 0x1083F96 | `Use both mouse buttons in step sequencer` |

`TDrumStretcher` (class ref 0x866598, 128 B, 0 slots, unit
`DSP_DrumStretching`) is the loop stretcher. It is a sample tool, not a pad
instrument, so the pad model does not use it.

The step grid, its loop range and its shuffle are already in
`rustdaw-sequencer` (`StepSequencer`, `StepRow`). This crate owns the pad
instrument that the grid triggers.

### Model

`DrumMachine` has 16 pads. A pad stores a sample index, a MIDI note, gain,
pan, tune in cents, a linear decay time and a choke group. Pads default to
notes 36..=51. `set_pad` refuses an index outside the array, a sample that is
not loaded, an out-of-range value, and a note that another pad already uses.
The one-to-one note map is a model rule; the reference kit menu implies the
same mapping.

`trigger(pad, velocity)` is the entry point for the step grid and for note-on:

- A pad with no sample is silent.
- A non-zero choke group stops every sounding voice in that group before the
  new voice starts. This is the closed-hat/open-hat rule; the reference name
  for the group is **open**.
- Playback rate is `2^(tune_cents / 1200)`. A drum sample ignores the note
  key, so a pad keeps its pitch across the note map.
- Interpolation is linear and the voice is one-shot; loops are ignored.
- Decay is linear. Zero plays the whole sample.
- Velocity and pad gain scale the signal, pan uses the shared equal-power
  law, and `gain` scales the instrument.
- A 17th voice steals the oldest.

Per-pad effect slots, pad layers and choke groups in the reference kit format
are **open**. The class and control evidence names the kit workflow, not its
record layout.

### Tests

`cargo test -p rustdaw-instruments drums::` covers:

- The note map triggers the right pad sample.
- A choke group stops the previous pad immediately.
- Pad gain and pan reach the output.
- A short decay frees the voice and silences the tail.
- Tune +1200 doubles the playback rate.
- A duplicate note, bad pad, zero velocity and bad gain are rejected.

## 5. FM synthesizer

### Evidence

The engine hosts the FM generator as a plugin channel, like every other
generator. `TChanPlugin` is 336 B with 34 slots, `TExPlugin` is 312 B with 34
and `TDSPPlugin` is 200 B with 30. The generator voice is `TMixVoiceGenPlug`
(688 B, 17 slots, unit `Mixer.Voices`), and the editor shell is
`TWrapperSynthPanel` (1432 B, 82 slots, unit `Wrapper.Panel`).

The FM parameter vocabulary is in the plugin parameter block:

| RVA | Text | Meaning |
|-----|------|---------|
| 0x106F054 | `FM SYNTH` | Generator family |
| 0x106F044 | `FM IN * MOD ENV` | FM input times modulator envelope |
| 0x107AB79 | `RM IN * MOD ENV` | Ring-mod input times modulator envelope |
| 0x106849F | `Carrier Synthesizer` | Carrier path |
| 0x1074FFE | `MOD MATRIX` | Modulation matrix |
| 0x107745B | `OP 1` | Operator 1 |
| 0x1077460 | `OP 2` | Operator 2 |
| 0x1077465 | `OP 3` | Operator 3 |
| 0x107746A | `OP 4` | Operator 4 |
| 0x107746F | `OP 5` | Operator 5 |
| 0x1077474 | `OP 6` | Operator 6 |
| 0x107747E | `OPERATOR [1..6]` | Operator count and range |
| 0x1089700 | `operator 1` | Lower-case operator label |
| 0x1089737 | `operator 6` | Last operator label |
| 0x106F17D | `Factor coarse` | Coarse ratio |
| 0x106EDB3 | `FEEDBACK` | Operator feedback |
| 0x107E993 | `Sine (for FM operators)` | Operator waveform |
| 0x107602A | `Modulator pass-through` | Modulator routing |
| 0x1076041 | `Modulator pitch shift` | Modulator pitch |
| 0x1076014 | `Modulator noise level` | Modulator noise |
| 0x108F561 | `Modulator unison order` | Modulator unison |

`OP 1` through `OP 6` plus `OPERATOR [1..6]` confirm six operators. `MOD
MATRIX` and the carrier/modulator strings confirm a routing matrix with
carrier and modulator roles. The exact matrix entries, the operator waveform
table and the modulation depths are **open**. The bundled Sytrus and Fruity
DX10 generators are separate plugin modules; their DSP is not in this binary.

### Model

`FmSynth` keeps six sine operators and eight fixed algorithms. An algorithm
is a list of `(source, destination)` edges and a carrier list. Every edge runs
from a higher operator index to a lower one, so one descending pass computes
the voice without a graph walk. The algorithm names (`chain`, `two stacks`,
`three pairs`, `five into one`, `branch`, `paired carrier`, `three carriers`,
`parallel and chain`) are Rust labels, not reference names.

An operator stores a frequency ratio, output level, detune in cents, feedback
and ADSR. The default patch has operator 1 as a full-level carrier and the
other five as silent modulators with ratios 2..6.

For each voice and sample:

1. The base increment is `midi_hz(key) / sample_rate`.
2. Operators are computed from index 5 down to 0.
3. Operator phase is its own phase plus the accumulated modulation from its
   sources plus `last_output * feedback * 0.5`.
4. The output is `sin(2π * phase) * level * envelope`.
5. Each edge adds `output * 2.0` to the destination's phase input.
6. The carriers are summed, scaled by velocity and gain, clamped and panned.

The modulation index `2.0` and the feedback gain `0.5` are model values. The
voice is freed when every operator that has a non-zero level is inactive.
A 17th note steals the oldest voice.

The exact six-operator matrix and the saturation path are **open**. The
`MOD MATRIX` string says a matrix exists; it does not give its entries.

### Tests

`cargo test -p rustdaw-instruments fm::` covers:

- Every algorithm is a valid lower-index DAG with a non-empty carrier list.
- A carrier at ratio 1 plays A4 at 440 Hz.
- A note pitch offset of +1200 cents doubles the carrier pitch.
- Ratio 2 doubles the crossing count.
- A modulating operator changes the waveform.
- Note-off runs the release and frees the voice.
- A bad algorithm, ratio, level and operator index are rejected.
- Full feedback stays finite and inside `-1..=1`.

## 6. Rust mapping

| Reference part | Rust type |
|----------------|-----------|
| `TChanPlugin` / `TChannel` | Not modeled; the engine `Instrument` boundary is the host |
| `TMEnvEditor` / `TMEnvelope` / `TMLFO` | `Adsr`, `AdsrState`, `Waveform` |
| `TTS404` / `TMixVoice404` | `SubSynth`, `SynthParams` |
| `TWAVSample` / `TChanWAVSample` / loop points | `Sample`, `SamplerLayer`, `Sampler` |
| `TStepSeqForm` / `TSSGrid` / `TDrumStretcher` | `DrumMachine`, `DrumPad` |
| `OP 1..6` / `MOD MATRIX` / carrier strings | `FmSynth`, `FmOperator`, `FmAlgorithm` |

### Playback wiring

`Engine::set_channel_instrument` is the Rust copy of the channel host. It
holds one instrument per channel, up to 64 channels. A scheduled note goes to
the instrument on its `track` channel. A channel with no instrument uses the
default instrument (`set_sine_instrument` or `set_instrument`), so an
unassigned note still sounds. The engine renders the channel instruments in
channel order after the lanes, then the default instrument. The render path
adds no allocation.

The routing detail is **candidate**: `TChanPlugin` and `TChannel` confirm that
a generator is a channel plugin, but the reference mapping from a playlist
track to a channel index is not read. The Rust model uses the track index as
the channel index.

`crates/rustdaw-sequencer/src/playback.rs` renders one pattern clip through
this path. `one_pattern_clip_renders_through_the_chosen_channel_instrument`
checks the drum samples frame by frame, and
`every_built_in_instrument_renders_the_clip` checks that the synth, sampler,
drum machine and FM synth each produce audio for the same clip.
`cargo run -p rustdaw-app -- --instrument drums` plays a four-bar demo clip
through a chosen instrument on the default device; `--list` names the
choices, and `--seconds` sets the play time. A bad `--seconds` value exits
with an error.

## 7. Open questions

1. The `TTS404` field offsets and the 256-byte record map.
2. The `TTS404` oscillator, filter and FM/RM DSP; the Rust filter is a TPT
   state-variable model.
3. The envelope curve, LFO tension and skew formulas.
4. The meaning of the second sustain control.
5. The generator distortion path (`DistThresWheel`, `DistAmountWheel`,
   `DistTypeSelect`).
6. Sample decoding, tempo sync, loop crossfade (`dwCFLength`), loop snap
   and the `ResampleBox` interpolation kernels.
7. The drum pad record, per-pad effect slots and the choke-group format.
8. The six-operator matrix entries, the operator waveform table and the FM
   saturation path. The eight Rust algorithms are candidate routings.

## 8. Verification

```text
reference: C:/Users/user/RustDAW/reference/reference-engine.dll
MD5:       60a4e5191250b2f4dbaf33c1bc11ca7b
class map: py -3 tools/rtti_map.py <dll> --class TTS404
           py -3 tools/rtti_map.py <dll> --unit DSP_MEnvelope
           py -3 tools/rtti_map.py <dll> --class TChanWAVSample
           py -3 tools/rtti_map.py <dll> --class TStepSeqForm
forms:     TMEnvEditor fields at 0x500..0x760
           TStepSeqForm fields at 0x760..0x9e8
strings:   control blocks 0xB55E00..0xB56800, 0x84D800..0x84F400,
           0x86CC00..0x86D400, 0x106EF00..0x1078000
tests:     cargo test -p rustdaw-instruments
routing:   cargo test -p rustdaw-engine -p rustdaw-sequencer
demo:      cargo run -p rustdaw-app -- --instrument drums
lint:      cargo clippy -p rustdaw-instruments --all-targets -- -D warnings
```
