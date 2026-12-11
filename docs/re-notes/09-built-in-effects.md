# 09 - Built-in Effects

Reference: `reference-engine.dll`, MD5 `60a4e5191250b2f4dbaf33c1bc11ca7b`,
image base `0x400000`. The module is x64 Delphi. Evidence labels follow the
other notes: **recovered** means a class map, field offset, instruction body or
UI control proves the statement; **candidate** means the model is consistent
with the evidence but the exact reference value or algorithm is not read.

Tools used in this pass:

- `tools/rtti_map.py` for class references, sizes, parents and virtual slots.
- `tools/disasm_at.py` for method bodies and float constants.
- `tools/effects_scan.py` (new) for printable strings with RVAs.
- `docs/re-notes/dumps/rtti-classes.txt` for the full class table.

## 1. What lives in the engine and what does not

The effect rack is split over two layers.

**In the engine:**

- `FXSettings` unit, `TFXForm` 7640 B / 110 slots, parent `TChildVectorForm`.
  The mixer strip form owns the insert slots, the EQ visual and the delay
  controls.
- `MEEQTool` unit, `TMEEQToolForm` 2104 B / 111 slots and `TMEQMap` 304 B /
  17 slots. `TMEQMap` extends `TMMap` (DSP_MEnvelope) and is the mixer EQ
  curve map.
- `MEReverbTool` unit, `TMEReverbToolForm` 2056 B / 111 slots.
- `MEEnvFilterTool` unit, `TMEEnvFilterToolForm` 2056 B / 111 slots.
- `DSP_Delay`: `TBaseDelayLine` 56 B / 1 slot and `TBasicDelay_32FS` 88 B /
  1 slot, both in `DSP_Delay`.
- `DSP_Reverb`: `TDelayLine` 40 B / 0 slots and `TFilterLine` 48 B / 0 slots.
- `DSP_Lookahead`: `TBaseLookahead` 24 B / 4 slots and `TPeakLookahead` 88 B /
  4 slots.
- `DSP_FFT`: `TFFT` 64 B / 1 slot, `TFFTBankFFT` 96 B / 1, `TFFTBank` 32 B /
  0; `DSP_FFTFilter`: `TFFTFilter` 96 B / 0.
- `DSP_Plugins`: `TDSPPlugin` 200 B / 30 slots, the wrapper that a native
  effect uses to reach the mixer.

**Not in the engine:**

The Fruity effect plugins are separate modules. The reference tree here has
an empty `Plugins/Fruity` directory and only the two VSTi DLLs under `VST2`.
The engine contains the host side, the mixer strip controls and the shared
DSP primitives, but not the plugin DSP bodies for `Fruity Parametric EQ 2`,
`Fruity Compressor`, `Fruity Reeverb 2`, `Fruity Delay 3`, `Fruity Limiter`,
`Fruity Chorus`, `Fruity Phaser`, `Fruity Fast Dist` or `Fruity Convolver`.

So for every component below the notes separate:

- **engine evidence** (class sizes, fields, lookahead math, UI controls,
  parameter strings) and
- **plugin DSP status** (candidate, because the plugin module is absent).

The Rust crate reproduces the engine-side behaviour and a complete, tested
effect implementation. Where the exact plugin curve is not in the module, the
note says so; the implementation uses the recovered parameter names and
standard DSP, not a claim of a byte-exact clone.

## 2. Shared DSP primitives

### 2.1 Lookahead peak detector (`DSP_Lookahead`)

`TPeakLookahead` is 88 bytes. The four virtual slots are at `0x866030`
(reset), `0x8660b0` (set size), `0x866310` and `0x866350` (process variants).
The reset and size bodies give the field map:

| Offset | Type | Role |
|---|---|---|
| `+0x08` | i32 | window size in samples |
| `+0x0C` | i32 | write index |
| `+0x10` | ptr | ring buffer of `f32` |
| `+0x18` | ptr | ring buffer of peak values |
| `+0x20` | i32 | size rounded up to 4 |
| `+0x24` | i32 | extra tail, `((size + mask) >> shift) & ~3` |
| `+0x28` | i32 | power-of-two mask + 1 |
| `+0x2C` | u8 | shift for the power-of-two block |
| `+0x30` | i32 | power-of-two mask |
| `+0x34` | i32 | inverse mask |
| `+0x38` | i32 | last block start |
| `+0x3C` | i32 | block start |
| `+0x40` | i32 | block count - 1 |
| `+0x44` | f32 | current peak |
| `+0x48` | f32 | held peak |

The processing body at `0x8661E0` writes each new sample into the ring, then
once per power-of-two block recomputes the maximum over the block and updates
the held peak. The helper at `0x8661A0` is the max-over-window kernel; the
SSE body at `0x2A1CA0` computes absolute values (`andps` with the sign mask)
and pairwise maxima. This is the detector shared by the compressor and the
limiter. The engine safety strings are `0.2 dB compressor safety` and
`0.2 dB limiter safety` (`0x01063568`, `0x01063581`).

**Rust:** `LookaheadPeak` in `common.rs` keeps the same rolling peak window and
block peak refresh. `Compressor` and `Limiter` use it and report the lookahead
as processor latency.

### 2.2 Delay storage

`TDelayLine` is 40 bytes. The destructor at `0x527DD0` frees `[+0x08]` with
length `[+0x28]`; the object is a plain pointer/length pair around a sample
buffer. `TFilterLine` is 48 bytes, so it adds one 8-byte field to the delay
line - a filter state or feedback coefficient. `TBaseDelayLine` is 56 bytes
with one virtual slot at `0x527DD0`; `TBasicDelay_32FS` is 88 bytes with the
same slot, i.e. a 32-bit float variant with extra state.

**Rust:** `DelayLine` is a power-of-two ring with fractional read (linear
interpolation) and a one-pole damping filter in the feedback path. Maximum
length is set at construction, so the render path does not allocate.

### 2.3 FFT banks

`TFFT` 64 B / 1 slot, `TFFTBank` 32 B, `TFFTBankFFT` 96 B / 1 and
`TFFTFilter` 96 B / 0 show that spectral processing uses pooled FFT banks, not
one transform per effect instance. The convolution reverb in Rust uses a
partitioned FFT bank with a fixed block size; the geometry is candidate.

### 2.4 Strip EQ controls (`FXSettings`)

The DFM control names at `0x00E770D6..0x00E771D2` are recovered:

```
MixEQFreqLabel, MixEQBWLabel, EQLabel, BandVisual
MixEQLevel1Slider, MixEQLevel2Slider, MixEQLevel3Slider
MixEQFreq1Wheel, MixEQFreq2Wheel, MixEQFreq3Wheel
MixEQBW1Wheel, MixEQBW2Wheel, MixEQBW3Wheel
```

This proves a **three-band** mixer EQ. Each band has a level slider, a
frequency wheel and a bandwidth wheel. That is the reference model for the
Parametric EQ component: three peaking bands, not a seven-band plugin clone.
The per-band ranges are not stored next to the control names; the Rust ranges
are candidate.

### 2.5 Per-voice delay controls

The generator voice form has `DelayFeedWheel`, `DelayPanWheel`,
`DelayFCutWheel`, `DelayFResWheel`, `DelayPitchWheel`, `DelayTimeWheel`,
`PingPongDelayBox`, `FatDelayBox` and `DelayMenuBtn` at `0x00B5578D..`.
`FXSettings` adds `DelayMenu`, `DelayResetMenu`, `DelayAutoMenu`,
`DelaySetMSMenu`, `DelaySetSMenu`, `DelaySetBMenu`, `DelayPingMenu` and the
PDC bypass menu. This gives the delay parameter set: time, feedback, pan,
filter cutoff, resonance, pitch, ping-pong and fat mode, with millisecond,
second and beat time entry.

### 2.6 Reverb controls

`FXSettings` has `FXReverbWheel` and `FXReverbLabel` (`0x00B56398`), plus the
insert-rack strings `DELAY / REVERB`, `REVERB MIX`, `PREDELAY` and
`PREDELAY FB`. The per-voice delay block and the send reverb share the
`DSP_Reverb` delay/filter lines. The exact comb/allpass geometry is not in
the module; it is documented as candidate.

## 3. Parametric EQ

**Engine evidence**

- `TMEEQToolForm` 2104 B / 111 slots, parent `TMEBaseModalForm`, unit
  `MEEQTool`, class ref `0x880FB8`, type info `0x881618`.
- `TMEQMap` 304 B / 17 slots, parent `TMMap`, class ref `0x881718`. The
  constructor `0x79D340` sets byte `+0x44`, dword `+0x48 = -1` and the three
  dwords `+0x4C..+0x54 = -1`; slot `0x79D1B0`/`0x79D1E0` accepts an index
  only in `1..len-2`; slot `0x79D2F0` stores `const - [+0x18]` at `+0xAC`.
- Strip controls: three level/frequency/bandwidth sets (section 2.4).

**Model**

- Three peaking bands per channel, RBJ cookbook peaking EQ, transposed direct
  form II.
- Parameters per band: frequency 20..20000 Hz, gain -24..+24 dB, bandwidth
  0.1..4 octaves. Bandwidth maps to Q as
  `Q = sqrt(2^BW) / (2^BW - 1)`.
- Frequencies are clamped below 0.45 * sample rate at design time, so the
  filter is stable at 8 kHz and 384 kHz.
- Band count is fixed at 3 because the strip proves three sets. The morphing
  map (`TMEQMap`) is a separate curve layer and is not part of the insert EQ.

**Status:** parameter count and UI controls recovered; exact slider ranges and
filter topology candidate.

## 4. Compressor

**Engine evidence**

- `TPeakLookahead` detector with the rolling absolute peak and held peak
  (section 2.1).
- Safety strings at `0x01063568` and `0x01063581`.
- Preset/menu strings: `Fruity Compressor`, `Fruity Multiband Compressor`,
  `MB Compressor`, `0.2 dB compressor safety`.

The compressor body is in the Fruity plugin module, which is absent. The
lookahead detector is the engine-side part that can be reproduced exactly.

**Model**

- Feed-forward, stereo-linked peak compressor.
- Parameters: threshold -60..0 dB, ratio 1..40, knee 0..24 dB,
  attack 0.1..100 ms, release 1..1000 ms, makeup 0..24 dB, lookahead
  0..10 ms.
- Soft-knee gain computer in dB with quadratic interpolation across the knee.
- Attack applies when the required gain falls, release when it rises; both
  are one-pole coefficients from the time constants.
- The detector reads the input; the gain multiplies the lookahead-delayed
  input, so the reduction leads the transient. Latency equals the lookahead.

**Status:** detector recovered; gain computer and ranges candidate.

## 5. Reverb (algorithmic)

**Engine evidence**

- `DSP_Reverb`: `TDelayLine` 40 B and `TFilterLine` 48 B (section 2.2).
- Insert-rack strings: `FX REVERB`, `REVERB`, `REVERB MIX`, `PREDELAY`,
  `PREDELAY FB`, `DELAY / REVERB`, `HI DAMP`, `HIGH DAMPING`.
- `MEReverbTool` form 2056 B / 111 slots is the mixer reverb tool.

The `TFilterLine` extra field is consistent with a damping filter inside the
feedback delay, which is the classic Schroeder/Moorer topology. The exact
delay lengths are not read.

**Model**

- Four parallel damped comb filters followed by two series allpasses per
  channel.
- Room size scales the comb lengths; decay sets feedback; damping sets the
  one-pole low-pass in the feedback path; predelay 0..250 ms; width mixes
  mid/side; mix sets dry/wet.
- Right channel comb lengths are offset from the left, so the tail is stereo.
- Feedback is clamped below 1 for stability.

**Status:** topology family recovered from the filter-line storage and the
damping strings; exact lengths and feedback law candidate.

## 6. Delay

**Engine evidence**

- `TBaseDelayLine` 56 B / 1 slot at `0x527DD0`; `TBasicDelay_32FS` 88 B / 1.
- Delay controls and time entry (section 2.5), including ping-pong and fat
  mode.
- Insert-rack strings: `FRUITY DELAY`, `FX DELAY`, `DELAY TIME`,
  `DELAY MODE`, `DELAY MODEL`, `P. DELAY`, `STEREO DELAY`,
  `MULTIBAND DELAY`, `DELAY / REVERB`.
- `FXSettings` PDC menus: `DelayCompensateMasterMenu`,
  `DelayBypassLatencyCompMenu`, `DelayNeverBypassLatencyCompMenu`,
  `DelayAlwaysBypassLatencyCompMenu`. The delay reports latency so the host
  can compensate it.

**Model**

- Stereo delay with fractional read, feedback, damping low-pass, mix,
  ping-pong and a stereo offset.
- Time 1..2000 ms; feedback 0..0.95; damping 0..1; mix 0..1.
- Tempo sync: divisions 1/1, 1/2, 1/4, 1/8, 1/16 plus dotted and triplet
  variants; `set_tempo` recomputes the delay from the division.
- `latency()` is zero because the dry path is immediate; the wet delay is
  part of the effect, not host latency.

**Status:** buffer classes, controls and time-entry modes recovered; the
feedback topology and ranges candidate.

## 7. Limiter

**Engine evidence**

- `TPeakLookahead` (section 2.1), the same detector as the compressor.
- Strings `0.2 dB limiter safety` (`0x01063581`), `LIMITER`,
  `Basic with limiter`, `Piano roll - limiter / transposer`.
- The master bus row in the README is still open; this component is the
  insert/master limiter model, not the mixer master chain.

**Model**

- Lookahead brickwall: threshold -30..0 dB, ceiling -30..0 dB, release
  1..1000 ms, lookahead 0..10 ms.
- Gain target is `ceiling / peak` when the peak exceeds the ceiling, held by
  the lookahead detector; release is one-pole.
- A final hard clamp guarantees the ceiling between updates.
- Latency equals the lookahead.

**Status:** detector and safety value recovered; attack/release law and ranges
candidate.

## 8. Chorus / Flanger / Phaser

**Engine evidence**

- Parameter strings in the plugin tables:
  `Chorus speed`, `Chorus depth`, `Chorus delay`, `Chorus feedback`,
  `Chorus blur`, `Chorus color` (`0x01068C5A..0x01068C84`);
  `Phaser Freq`, `Phaser Mix`, `Phaser mask`, `Phaser offset`,
  `Phaser shape`, `Phaser width` (`0x01078B79..0x01078BD6`);
  preset names `CHORUS`, `VINTAGE CHORUS`, `PHASER`, `VINTAGE PHASER`,
  `Alt flanger`, `Fast flanger`, `Surround flanger`, `Deep chorus`.
- No modulation DSP class exists in the engine class table; the bodies are in
  the absent plugin modules. The parameter names are recovered from the
  engine's plugin parameter tables.

**Model**

- `Chorus`: modulated delay 5..40 ms, rate 0.05..10 Hz, depth 0..1,
  feedback 0..0.9, mix 0..1, stereo LFO phase offset; a one-pole tone control
  models the recovered "color"/"blur" pair.
- `Flanger`: modulated delay 0.5..10 ms, feedback -0.95..0.95, depth, rate,
  mix; shorter delay and stronger feedback than the chorus.
- `Phaser`: 2..12 cascaded first-order allpass stages, rate, depth,
  feedback, centre frequency 100..8000 Hz, mix.
- All LFOs are per-channel with a quadrature offset for stereo.

**Status:** parameter names and preset families recovered; DSP curves and
ranges candidate.

## 9. Distortion / Saturation

**Engine evidence**

- Strings `DISTORTION` (`0x0106ACA1`), `FEEDBACK DISTORTION`
  (`0x0106EDBC`), `SATURATION` (`0x0107C37B`), `Saturation curve`,
  `Saturation mix`, `saturation mode A`, `saturation mode B`
  (`0x01089F02`, `0x01089F14`), `Harmonic clipping threshold`
  (`0x01071864`), `&Distortion` (`0x0106153E`).
- No distortion DSP class is in the class table; the plugin module is absent.

**Model**

- `Distortion` with drive 0..48 dB, tone 500..20000 Hz, mix 0..1,
  output -24..+24 dB, feedback 0..0.9 and four shapes: soft (tanh), hard
  (clip), fold (triangle fold) and tube (asymmetric).
- The feedback path uses the previous shaped sample, matching the recovered
  "feedback distortion" name.
- Odd-symmetric shapes keep even harmonics low; the tube shape adds the
  second harmonic on purpose.

**Status:** parameter names recovered; transfer curves candidate.

## 10. Convolution reverb

**Engine evidence**

- `TFFT` 64 B / 1 slot, `TFFTBank` 32 B, `TFFTBankFFT` 96 B / 1,
  `TFFTFilter` 96 B / 0 (section 2.3).
- Strings `Convolution reverb`, `Convolution reverb...`
  (`0x01069E36`, `0x01069E49`).
- The IR file loader is part of the absent plugin; the engine only exposes
  the FFT bank.

**Model**

- Uniform partitioned convolution, block size 1024, FFT size 2048.
- Mono IR applied to every channel, or a stereo IR pair; IR length up to
  10 seconds at the engine rate.
- Spectral history ring per channel; overlap-add output.
- Latency is one block (1024 samples at 48 kHz, about 21 ms), reported to the
  host.
- Predelay 0..250 ms, gain -24..+24 dB, mix 0..1.
- The FFT is a hand-written radix-2 implementation, so the crate adds no new
  dependency.

**Status:** FFT bank evidence recovered; partition geometry and IR limits
candidate.

## 11. Rust mapping

New crate `crates/rustdaw-effects`:

| Reference | Rust |
|---|---|
| strip EQ (`MixEQLevel/Freq/BW`) | `eq::ParametricEq`, `EqBand` |
| `TPeakLookahead` | `common::LookaheadPeak` |
| compressor plugin table | `compressor::Compressor` |
| `DSP_Reverb` lines | `reverb::Reverb` |
| `DSP_Delay` lines | `delay::Delay`, `DelayDivision` |
| limiter plugin table | `limiter::Limiter` |
| chorus/flanger/phaser tables | `modulation::{Chorus, Flanger, Phaser}` |
| distortion/saturation tables | `distortion::{Distortion, Shape}` |
| `TFFT` banks | `convolution::ConvolutionReverb` |

Every effect implements `rustdaw_engine::Processor`, takes exactly one input
and writes one output block. DSP state is fixed at construction or on a
parameter change; the render path does not allocate. Effects that delay the
signal report `latency()` so the engine PDC can align them.

## 12. Verification

```text
tests:     cargo test -p rustdaw-effects
workspace: cargo test --workspace
lint:      cargo clippy --workspace --all-targets -- -D warnings
strings:   python tools/effects_scan.py reference/reference-engine.dll "reverb|delay" --from-rva 0x01060000
rtti:      python tools/rtti_map.py reference/reference-engine.dll --class TPeakLookahead
```

## 13. Mixer insert wiring

`rustdaw-mixer::inserts` puts the eight effects in per-channel insert slots.

- `InsertEffect` wraps one effect; the eight components map to the enum with
  `chorus`, `flanger` and `phaser` as separate slot variants.
- `InsertSlot` holds one effect and its bypass state. A bypassed slot adds no
  latency and passes the block through.
- `InsertChain` is the ordered rack. It implements `Processor` with one input
  and one output, so it runs in a lane or a graph. It copies the input once
  and reuses two fixed blocks; the render path does not allocate. The chain is
  limited to `MAX_INSERTS` (8) slots, and `latency()` sums the enabled slots.
- `InsertedInstrument` wraps a channel instrument. The engine sends notes to
  the inner instrument, then the chain processes its block before the audio
  is added to the output. This is the clip playback path: scheduler, engine
  note queue, instrument, inserts, output.

`Engine` latches the lane PDC at construction, so a chain must have its final
bypass state before the engine starts. Insert latency on an instrument is not
compensated by the lane PDC; it delays the whole output by the chain latency.

## 14. Open questions

1. The Fruity effect plugin DLLs are not in the reference tree, so their
   exact DSP bodies cannot be read from `reference-engine.dll`.
2. Exact strip EQ ranges and the `TMEQMap` curve law.
3. `TFilterLine`'s extra 8-byte field (damping coefficient vs filter state).
4. Reverb delay lengths and the feedback/damping law.
5. Convolution partition size and IR length limit.
