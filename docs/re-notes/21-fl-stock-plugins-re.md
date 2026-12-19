# FL Studio 2026 stock plugin reverse-engineering notes

Date: 2026-12-18. Scope: analyse the installed FL Studio 2026 stock
effects and generators so RustDAW can build clean-room Rust clones of their
behaviour.

## Method and evidence boundary

Read-only inspection of the installed modules under
`C:\Program Files\Image-Line\FL Studio 2026\Plugins\Fruity`:

- PE headers, sections, timestamps, exports and imports through `pefile`.
- Printable ASCII and UTF-16LE string extraction, filtered to Delphi hint
  strings (`ShortHint|LongHint`, where `^b^a` is a line break) and to
  control, class and data-file names.
- The shipped one-line descriptions (`*_Info.rtf`), `Plugin.nfo`, factory
  preset names under `Data\Patches\Plugin presets`, and plugin data
  directories (`Data\Maps`, `Data\Envelopes`, `Data\MIDI`, `Data\Presets`,
  `FLEX\data.json`, FPC note layouts, Dashboard control specification).
- Companion DLL exports (`engine_x64.dll`, `engineV2_x64.dll`,
  `editor_x64.dll`) and `tools/pe_triage.py` for compiler identification.

What this establishes: module inventory, build toolchain, exported host
entry point, the parameter and control vocabulary, preset/mode names, data
file layout, and linked DSP support classes.

What it does **not** establish: the exact arithmetic inside each DSP function
(filter topologies, coefficient tables, attack/release curve constants,
buffer sizes). No DSP function body was decompiled here, no host process was
attached, and no parameter values were read from a running instance. Any
statement marked **[inference]** comes from the observed labels, the shipped
descriptions and public FL Studio manual behaviour, not from disassembly.

Clean-room boundary: the Rust modules in `crates/rustdaw-stock` are
reimplementations of the documented and observed feature set. They do not
copy Image-Line code, resources, factory samples, factory presets or `.fst`
files. They do not implement FL's native `CreatePlugInstance` ABI and they
make no claim of bit-identical output. Bit-exact verification would need
captured impulse/noise/step responses from FL Studio compared against the
clones.

## 1. Build and shared framework

All target modules are x64 PE32+ with the standard Delphi section set
(`.text .data .bss .idata .didata .edata .rdata .reloc .pdata .rsrc`), image
base 0x400000, unpacked `.text` (entropy about 5.8). Every native module
except DirectWave is Delphi / Object Pascal (Embarcadero) and exports the
same three symbols: `CreatePlugInstance`, `__dbk_fcall_wrapper` and
`dbkFCallWrapperAddr`. DirectWave is C++ and exports `CreatePlugInstance`
plus `VSTPluginMain`.

| Module | Bytes | PE timestamp (UTC) | Image | Version info |
|--------|------:|--------------------|------:|--------------|
| `Effects/Edison/Edison_x64.dll` | 6,229,296 | 2026-07-02 14:15 | 0x616000 | 2.2.50.5530 |
| `Effects/Fruity Limiter/Fruity Limiter_x64.dll` | 3,922,736 | 2026-07-02 15:10 | 0x3d3000 | none |
| `Effects/Fruity Parametric EQ 2/Fruity Parametric EQ 2_x64.dll` | 4,090,672 | 2026-07-02 15:12 | 0x3fb000 | Parametric EQ 2 2.3.0.5530 |
| `Effects/Gross Beat/Gross Beat_x64.dll` | 5,856,560 | 2026-07-02 15:18 | 0x5aa000 | 1.0.50.5530 |
| `Effects/Maximus/Maximus_x64.dll` | 5,911,856 | 2026-07-02 15:21 | 0x5b9000 | Maximus, 1.1.0.5530 (Description says "Sytrus Synthesizer") |
| `Effects/Patcher/Patcher_x64.dll` | 7,066,416 | 2026-07-02 15:23 | 0x782000 | Patcher 2.2.53.0 |
| `Effects/Soundgoodizer/Soundgoodizer_x64.dll` | 6,415,664 | 2026-07-02 15:26 | 0x633000 | none |
| `Generators/3x Osc/3x Osc_x64.dll` | 4,359,472 | 2026-07-02 14:12 | 0x49d000 | none |
| `Generators/3x Osc/engine_x64.dll` | 232,240 | 2026-07-02 14:12 | 0x3b000 | export `dispatch` |
| `Generators/Dashboard/Dashboard_x64.dll` | 5,047,088 | 2026-07-02 14:14 | 0x4e2000 | Dashboard 1.0.116.0 |
| `Generators/DirectWave/DirectWave_x64.dll` | 1,131,312 | 2026-07-02 14:14 | 0x112a000 | DirectWave 2.0.2.5530 |
| `Generators/DirectWave/editor_x64.dll` | 6,202,160 | 2026-07-02 14:14 | 0x600000 | 2.0.2.5530; export `dispatcher` |
| `Generators/FLEX/FLEX_x64.dll` | 5,231,920 | 2026-07-02 15:02 | 0x510000 | FruityPlug 2.0.5530 shell |
| `Generators/FLEX/engine_x64.dll` | 5,681,144 | 2026-07-02 15:00 | 0x199d000 | exports `CreatePlugInstance`, `DispatchToEngine` |
| `Generators/FLEX/engineV2_x64.dll` | 8,109,872 | 2026-07-02 15:02 | 0x7e6000 | exports `CreatePlugInstance`, `FLEX2Dispatcher` |
| `Generators/FPC/FPC_x64.dll` | 6,074,672 | 2026-07-02 15:02 | 0x5e2000 | FPC 2.5.25.0 |
| `Generators/Patcher/Patcher_x64.dll` | 7,061,808 | 2026-07-02 15:23 | 0x781000 | Patcher 2.2.53.0 |
| `Generators/Slicex/Slicex_x64.dll` | 6,287,664 | 2026-07-02 15:25 | 0x625000 | Slicex 1.0.50.5530 |
| `Generators/Sytrus/Sytrus_x64.dll` | 6,276,912 | 2026-07-02 15:26 | 0x610000 | Sytrus 2.6.93.5530 |

Common imports: `user32.dll`, `kernel32.dll`, `gdi32.dll`, `comctl32.dll`,
`ole32.dll`, `oleaut32.dll`, `shell32.dll`, `winmm.dll`, `msacm32.dll`,
`advapi32.dll`. The GUI is VCL, so form and class names remain as Delphi
RTTI strings. DirectWave imports only the C runtime and Windows shell/COM
libraries (no VCL), consistent with its separate `editor_x64.dll`.

Shared DSP vocabulary found in the strings of most effects and generators
(this is linked Image-Line framework code, not proof that each plugin uses
every class):

- `DSP_Lookahead`, `TBaseLookahead`, `TRMSLookahead` (peak/RMS lookahead).
- `DSP_FiltersEx`, `DSP_FFT`, `DSP_FFTFilter`, `DSP_FIR`, `DSP_IIR`,
  `DSP_DCFilter`, `DSP_FastToneBank`.
- `DSP_Oversample`, `DSP_Resample`, `DSP_Smoothing`, `DSP_Tension`,
  `DSP_Mixing`, `DSP_Delay`, `DSP_Monitor`.
- `DSP_MEnvelope` (multi-stage envelope/LFO), `DSP_BeatDetection`,
  `DSP_PitchDetection`, `DSP_SpectralPrint`, `DSP_Declicking`,
  `DSP_Stretching`, `DSP_DrumStretching`.
- `DSP_IPP` and `ippsPhase_32fc` / `ippsPhase_64fc`: Intel IPP is used for
  vector math.
- zplane licence strings `elastique version 2, ... mode` and
  `elastique version 3, ... mode` (default, transient, monophonic, speech):
  the time-stretch users (Gross Beat, Slicex, Edison, FPC, Sytrus, Patcher,
  FLEX, ...) link elastique.
- All plugins also carry the common audio-I/O settings hints `Bit depth`,
  `DVD quality`, `FM radio quality`, `Crossfade length`, `Time stretch
  multiplicator`, `Output noise only` and `Use this for troubleshooting.`
  These are shared framework strings, not per-plugin controls.

`Plugin.nfo` only holds `ps_vendorname=Image-Line`. Each `*_Info.rtf` holds
one sentence, quoted per plugin below. Factory presets are `.fst` files
under `Data\Patches\Plugin presets\{Effects,Generators}\<name>\`.
`Soundgoodizer presets` also exists under `Maximus`, which ties the two.

## 2. Effect plugins

### 2.1 Gross Beat

- Module: `Effects/Gross Beat/Gross Beat_x64.dll`, 1.0.50.5530.
- Description: "A beat repeater effect."
- Factory presets: `Default`, `Flanging`, `Juggling Science`, `Momentary`,
  `Patterns`, `Pitch shifter`, `Repeater`, `Stutter`, `Turntablist`.
- Data: `Data\Maps\Default.fnv` (80 bytes) plus env-filter maps
  (`Env filter - asymmetry/default/flat/small knee.fnv`, 104-128 bytes).
- Observed labels and hints: `Time slot`, `Volume slot`, `Enable envelope`,
  `Time offset (scratching)`, `Slot position synchronization`,
  `Time slot synchronization`, `Link volume slot`, `Time multiplicator`,
  `Time stretch multiplicator`, `Force hold delay (bar repeat)`,
  `Crossfade length`, `Crossfade tension`, `Smoothing envelope time`,
  `Volume smoothing attack`, `Volume smoothing release`,
  `Volume envelope tension`, `Filling method`, `Envelope order`,
  `Tempo-based period extractor`, `Toggle Envelope Visibility`,
  `Click-free (smooth) editing`, `View noise threshold mark`.
- Strings: `Reverse`, `Scratch`, `TScratchWheel`, `Slow Jam`, `Slow Rock`,
  `SlowMotionDiv`, `ElastiqueAPI`, `ElastiqueSoloist`, `Legacy elastique`.
- Inference: Gross Beat is a two-dimensional performance envelope over a
  short buffer (the manual describes a 2-bar time and volume map, with
  shorter pattern lengths available). The **time map** chooses, for each
  output position, a read position in the audio history: advance
  (multiplier/stretch), hold (repeater/bar repeat), move backwards
  (reverse), oscillate (scratch) or freeze (tape stop). The **volume map**
  gates or shapes it. Slot edges crossfade and the smoothing envelope removes
  clicks. `Time stretch multiplicator` + elastique strings show that
  non-unity stretch uses elastique time stretching rather than a plain
  variable-rate read.
- Rust clone: `rustdaw-stock::gross_beat` (`GrossBeat`, `GrossBeatParams`,
  `GrossBeatMode`: Stutter, Gate, Reverse, TapeStop, Scratch, Sidechain;
  implements `Processor`). It delays input in a ring buffer, reads through a
  piecewise time map at 1/8..1/16 step resolution over one or two bars, and
  multiplies a smoothing volume map.

### 2.2 Soundgoodizer

- Module: `Effects/Soundgoodizer/Soundgoodizer_x64.dll` (no version
  resource). Data: `Data\Presets\a.dat`, `b.dat`, `c.dat`, `d.dat`.
  `Maximus` factory presets contain `Soundgoodizer presets\a.fst` ... `d.fst`.
- Observed labels: `Amount`, `AmountWheel`, `ModeSel`, `Soundgoodizer`,
  and the shared Maximus DSP strings (`DSP_Lookahead`, `DSP_FiltersEx`,
  `DSP_Monitor`, `Compression indicator`, `Show main input peaks`, ...).
- Inference: Soundgoodizer is a one-knob front end for four fixed Maximus
  chains. Mode A-D selects a preset; `Amount` scales the drive/mix into the
  chain. The shared Strings show a bass/low band, a compressor and a
  lookahead limiter, i.e. loudness enhancement by low-end emphasis,
  compression and limiting, not a separate DSP engine.
- Rust clone: `rustdaw-stock::soundgoodizer` (`Soundgoodizer`,
  `SoundgoodizerMode::A..D`; implements `Processor`): pre-gain, low shelf,
  three-band RMS compressor and brickwall limiter, with per-mode parameter
  sets and an `amount` control.

### 2.3 Maximus

- Module: `Effects/Maximus/Maximus_x64.dll`, 1.1.0.5530.
- Description: "A multiband maximizer."
- Factory presets: `Default`, `Fancy`, `Insert`, `Mastering`, `Vocals`,
  `De-essing`, `Soundgoodizer presets\a..d.fst`.
- Data: `Data\Maps\` with envelope-filter maps, `Ratio 1.5/2/3/4/8/10/20
  to 1.fnv`, `Comp 1..3.fnv`, `Gate.fnv`, `All through.fnv`,
  `Maxxed out.fnv` - curves are stored as `.fnv` map files.
- Observed labels and hints: `Low band frequency`, `Low band slope`,
  `Mid band`, `High band frequency`, `High band slope`, `LMH mix`,
  `Pre gain`, `Post gain`, `Attack time`, `Release 2 time`,
  `Attack / release 2 curve`, `Sustain window`, `Saturation`, `Mode`,
  `Compression indicator`, `Bands monitor input`, `Show band input peaks`,
  `Show band output peaks`, `Master mid mode`, `Linear Phase`, `Band solo`,
  `Comp OFF`.
- Inference: three-band (low/mid/high) dynamics processor. Low and high
  crossovers have selectable frequency and slope, with an optional linear
  phase mode; each band has its own threshold/ratio/attack/release envelope
  (and a second release stage for program-dependent release), make-up and
  mix. A master stage sums the bands through a limiter with pre/post gain.
- Rust clone: `rustdaw-stock::maximus` (`Maximus`, `MaximusParams`,
  `BandParams`; implements `Processor`): two Linkwitz-Riley crossovers,
  per-band feed-forward compressor with knee and attack/release, per-band
  gain/pan, master limiter and low/high emphasis.

### 2.4 Fruity Limiter

- Module: `Effects/Fruity Limiter/Fruity Limiter_x64.dll` (no version
  resource).
- Description: "A limiter."
- Factory presets: `Default`, `Drum compression`, `Drum compression 2`,
  `Drum compression 3`, `Drum expanding`, `Ducking music behind voice`,
  `For drums`, `For drums (slight saturation)`, `Max loudness`,
  `Max loudness (except noise)`, `Max loudness (slight saturation)`,
  `Noise gate`, `Transient shaping`.
- Observed labels and hints: `Comp threshold`, `Comp ratio`, `Comp knee`,
  `Comp attack time`, `Comp release time`, `Comp curve`,
  `Comp RMS window`, `Sidechain input number`, `Limiter ceiling`,
  `Limiter attack time`, `Limiter release time`, `Limiter attack curve`,
  `Limiter release curve`, `Limiter peak window`,
  `Soft saturation threshold`, `Saturation`, `Noise threshold`,
  `Noise gain`, `Noise release time`, `Show input peaks`,
  `Show output peaks`, `Show level markers`,
  `Show analysis & gain envelopes`.
- Strings: `COMP`, `SIDECHAIN`, `NOISE GATE`, `RMSKneeWheel`,
  `DSP_Lookahead`, `TRMSLookahead`, `TBaseLookahead`.
- Inference: one plugin with three sections. (1) A compressor with RMS
  detection window, soft knee, threshold/ratio/attack/release and selectable
  curve shapes; optional sidechain input; optional soft saturation.
  (2) A lookahead peak limiter with ceiling, attack/release curves and peak
  window (the preset names "Max loudness" and "Ducking" match these two
  engines). (3) A noise gate with threshold, gain and release. The editor
  plots gain/level envelopes from the analysis buffers.
- Rust clone: `rustdaw-stock::fruity_limiter` (`FruityLimiter`,
  `LimiterMode::Compressor | Limiter | NoiseGate`, `LimiterParams`,
  `TransferCurve`; implements `Processor`): RMS/peak detector with
  attack/release, soft-knee gain computer, lookahead limiter path, gate, and
  `gain_reduction_db()` plus `transfer_curve()`/`envelope()` samples for the
  visual display.

### 2.5 Fruity Parametric EQ 2

- Module: `Effects/Fruity Parametric EQ 2/Fruity Parametric EQ 2_x64.dll`,
  2.3.0.5530.
- Description: "A full 7 band parametric equalizer."
- Factory presets: `Default`, `3 bands`, `20Hz + 18kHz cut`,
  `30Hz + 18kHz cut`, `40Hz + 18kHz cut`, `40Hz cut`, `Kick`,
  `Old Telephone`, `Peaking only`, `Quick Low Roll-Off`, `Radio`,
  `Tight Drum Sizzle`, `Vocal Presence`.
- Observed labels and hints: `Band 1..7 freq`, `Band 1..7 level`,
  `Band 1..7 width`, `Band 1..7 type`, `Band 1..7 order`, `Main level`,
  `High quality (oversampling)`, `High quality (decramped)`, `Linear phase`,
  `Band solo on shift`, `View band tokens`, `Monitor`, `Mute / solo`,
  `Band %d`.
- Strings: `Low pass`, `High pass`, `Band pass`, `Band stop`, `Low shelf`,
  `High shelf`, `Peaking`, `Notch`; classes `BandVisual`, `BandMenu`,
  `BandTypeMenu`, `BandOrderMenu`, `BandSoloBandpassMenu`.
- Inference: seven independent bands, each with a filter type (low pass,
  high pass, band pass, band stop/notch, low shelf, high shelf, peaking),
  frequency, gain, bandwidth/width and slope order; plus a main output
  level, per-band solo, high-quality decramped/oversampled and linear-phase
  options. The editor draws the combined response curve and draggable band
  tokens.
- Rust clone: `rustdaw-stock::parametric_eq2` (`ParametricEq2`,
  `Eq2Band`, `Eq2BandType::{LowPass, HighPass, BandPass, BandStop, LowShelf,
  HighShelf, Peaking, Notch}`, `frequency_response(hz)`; implements
  `Processor`).

## 3. Generator plugins

### 3.1 Sytrus

- Module: `Generators/Sytrus/Sytrus_x64.dll`, 2.6.93.5530.
- Description: "A powerful 6 oscillators synthesizer."
- Data: `Data\DX7Algos\Algo1..32.dat`, `Data\Envelopes\*.fnv` (many named
  arpeggio/sequence shapes), `Data\LFO`, `Data\Maps`, `Default.dat`.
- Factory presets: categories `Arp`, `Bass`, `Bell`, `Brass`, `Chromatics`,
  `DX7`, `Drum`, `Experimental`, `FX`, `Guitar`, `Orchestral`, `Organ`,
  `Pad`, `Percussion`, `Piano`, `Plucked`, `Sequence`, `Short synth`,
  `Synth string`, `Vocoder carriers`, `Wind`, `X Nucleon`, `X Olbaid`,
  plus `Default subtractive`.
- Observed labels and hints: `Operator 1..6`, `%s %s to %d %s modulation`
  (modulation-matrix cell text), `Switch frequency / ring modulation
  levels`, `Unison`, `Unison phase`, `UnisonMenu`, `Articulator part`,
  `OVERSAMPLING`, `Filter attack/decay/sustain/release`, `To next filter`,
  `Filter unharmonics`, `Lock harmonics`, `Band-limit waveform`,
  `Starting phase`, `Global / retriggered phase`, `Freq offset (Hz)`,
  `Master pitch`, `Portamento`, `Pitch envelope/LFO amount`,
  `Smooth up modulation`, `Volume decay`, `EQ band 1..3
  freq/level/width`, `Chorus cross`, `Delay time stereo offset`,
  `Delay volume`, `Reverb color`, `Reverb wet volume`, `Declipper
  threshold`, `Envelope order`, `Envelope method`, `Tempo-based time`.
- Strings: `DSP_Envelope`, `DSP_MEnvelope`, `DSP_Oversample`, `DSP_Flanger`,
  `DSP_Phaser`, `DSP_Delay`, `DSP_FFTFilter`.
- Inference: six operators, each a waveform generator with a harmonic
  content control, phase/band-limit options and its own multi-stage
  envelope(s) and LFO; a 6x6 modulation matrix routes FM and/or RM from any
  operator to any other, and each operator has an output level into the mix.
  A multi-filter section (cutoff/resonance with its own envelope and
  keytracking) follows, with unison, up to three EQ bands, phaser, flanger,
  chorus, stereo delay, reverb and oversampling. The DX7 algorithm files
  show the matrix also models the classic 32 DX7 operator routings.
- Rust clone: `rustdaw-stock::sytrus` (`Sytrus`, `SytrusOperator`,
  `ModMatrix`, `SytrusPreset`, `SytrusFx`; implements `Instrument`): six
  sine operators, 6x6 FM + RM matrix, per-operator ADSR, SVF filter, chorus,
  delay, EQ and reverb sends, with factory-style Rust presets (not `.fst`).

### 3.2 3x Osc

- Module: `Generators/3x Osc/3x Osc_x64.dll` (no version resource) with
  `engine_x64.dll` (232,240 bytes, export `dispatch`).
- Description: "Feeds the sampler channel with 3 added oscillators,
  resulting in a good & low-CPU subtracting synth."
- Observed labels and hints: `Osc 1..3 shape`, `Osc 1..3 coarse pitch`,
  `Osc 1..3 fine pitch`, `Osc 1..3 stereo detune`, `Osc 1..3 stereo phase
  offset`, `Stereo phase randomness`, `Osc 1..3 mix level`,
  `Osc 1..3 panning`, `Invert osc 1/2/3`, `Filter type`,
  `Filter frequency (modulation X)`, `Filter bandwidth (modulation Y)`,
  `Use envelope`, `Envelope / LFO target`, `Attack time`, `Hold time`,
  `Decay time`, `Sustain level`, `Release time`, `Attack/Decay/Release
  tension`, `Modulation amount`, `Speed`, `Tempo-based time`,
  `Envelope / instrument settings`.
- Strings: `Oscillator 3 = amplitude modulation`, `saw`,
  `Sawtooth / synthesizer`, `sine`, `DSP_Envelope`, `DSP_Declicking`,
  `High quality (anti aliased oscillators)`.
- Inference: three oscillators with selectable waveform, coarse/fine pitch,
  stereo detune, phase offset and random phase, mix, pan and polarity
  invert. Oscillator 3 can amplitude-modulate the others. A per-voice
  state-variable filter (type, cutoff, resonance/bandwidth) and one
  DAHDSR envelope with tension curves and an LFO provide modulation; an
  anti-aliased high-quality mode is optional.
- Rust clone: `rustdaw-stock::three_osc` (`ThreeOsc`, `OscSettings`,
  `Waveform`, `FilterKind`, `AdsrSettings`; implements `Instrument`):
  band-limited three-oscillator voice with phase randomisation, AM,
  detune/pan, SVF and DAHDSR envelope.

### 3.3 FLEX

- Module: `Generators/FLEX/FLEX_x64.dll` with `engine_x64.dll` (exports
  `CreatePlugInstance`, `DispatchToEngine`) and `engineV2_x64.dll` (exports
  `CreatePlugInstance`, `FLEX2Dispatcher`); `data.json`, `typetags.txt`,
  `styletags.txt`, `missing.png`.
- Observed facts: `data.json` lists 64 products. Each record carries
  `name`, `product_id`, `description`, `price`, `currency`, `real_price`,
  `packpath`, `preset_url`, `file_size`, `file_availability`, `owned`,
  `subscribed`, `file_version`, `color`, `knob_color`, `ui_background`,
  `ui_tile`, `demoUrl`, `genre`, `instrument`, `weight`, `minFLVersion`.
  Pack files live under `Data\Patches\Packs\FLEX\Packs` as `.flexpack` and
  `.flex2pack` (for example `Core 808s.flex2pack`, `Core Synths.flex2pack`,
  `General Midi Library.flexpack`, `Mobile Tuned 808 Bass.flexpack`).
  `typetags.txt`: Arpeggio, Bass, Bell, Brass, Guitar, Keys, Lead, Drone,
  Drum, Organ, Pad, Piano, Pluck, Sequence, String, SFX, Wind.
  `styletags.txt`: Basic, Complex, Bright, Dark, Hard, Soft, Short, Long,
  Layer, Split, Evolving, Modulated.
- Strings: `FLEX`, `FLEX: `, `.flexpack`, `.flex2pack`, `FLEX\Packs\`,
  `FLEX previews`, `PresetsGrid`, `BrowserForm`, `TEdgeBrowser`,
  `presetUrl`, `preset_url`, `packpath`, `Engine: `, `OutputLimiterBtn`.
- Inference: FLEX is a preset player with a metadata-driven browser (tags,
  genre, instrument, pack ownership, online store previews through an Edge
  WebView), a pack-based content folder and two engine generations behind
  the same shell. The shell (`.flex2pack` newest) maps each preset to
  synth/sample layers inside the engine.
- Rust clone: `rustdaw-stock::flex` (`Flex`, `FlexPreset`, `FlexPack`,
  `FlexTag`; implements `Instrument`): built-in Rust presets (pads, plucks,
  808 sub, keys, bass) rendered by an internal sample/subtractive/FM layer
  engine with tag filtering. It does not load proprietary `.flexpack`
  content.

### 3.4 DirectWave

- Module: `Generators/DirectWave/DirectWave_x64.dll`, 2.0.2.5530, plus
  `editor_x64.dll` (separate C++ editor, export `dispatcher`). Description:
  "A sampler."
- Imports: `imagehlp.dll`, `MSACM32.dll`, `SHLWAPI.dll`, `ole32.dll` - C++
  host-style module, not VCL; exports `CreatePlugInstance` and
  `VSTPluginMain`.
- Observed labels and strings: `Sample Pos`, `Sample Start`, `Sample end
  offset`, `Sample start offset` (shared), `Smpl Loop A`, `Smpl Loop B`,
  `Loop Start`, `Loop End`, `Zone Env 1`, `Zone Env 2`, `Zone Lfo 1`,
  `Zone Lfo 2`, `<New Zone %.3d>`, `Note Velocity`, `DirectWave Player`,
  `DirectWave VSTi Player`, `DirectWave|Error: This sample hasn't been saved
  yet.`, `Use sample loop points`, `Remove sample`, `Pitch shift`,
  `Formant shift amount`, `Time stretch`.
- Data folder: `Artwork`, `Envelopes`, `LFO`, `Maps`, `Spectrum gradients`.
- Inference: multi-layer sampler. Samples are split into zones with key and
  velocity ranges; each zone has its own start/end offsets, loop points,
  pitch, two envelopes and two LFOs. The player modes correspond to the
  FL-native wrapper and a VST instrument build.
- Rust clone: `rustdaw-stock::directwave` (`DirectWave`, `DwSample`,
  `DwZone`, `DwLayer`; implements `Instrument`): layered zones with key and
  velocity ranges, loop points, start/end offsets, per-zone ADSR and LFO,
  polyphonic voices, optional velocity-to-volume.

### 3.5 FPC

- Module: `Generators/FPC/FPC_x64.dll`, 2.5.25.0. Description: "A pad-based
  drum synthesizer."
- Factory presets: `Acoustic`, `Electronic`, `Default`, `Empty`,
  `Multi audio output`. Data: `Data\Envelopes`, `Data\MIDI\GM Drums.txt`,
  `Data\Maps`, and note layouts `default`, `FIRE`, `Launchkey`,
  `padKontrol`, `starts at C5`, `trigger finger`; `paths.dat` lists sample
  search paths; `Data\Artwork`.
- Observed labels and hints: `Main Pad 1..16`, `Bank A`, `Bank B`,
  `mnuBankA`, `Pad volume`, `Pad pan`, `Pad name`, `Pad output offset`,
  `LayerUpBtn`, `Create a new layer`, `Load sample`, `layer=%d`,
  `Scale volume with velocity`, `Spread velocity range across layers`,
  `Lock layers`, `Volume envelope`, `Active range:`, `Mute`, `Solo`,
  `Swing`, `Kit name`, `SaveKitDialog`, `Previous/Next MIDI drum loop`.
- Inference: 16 pads arranged as x4x4 with at least two banks (A/B), each
  pad holding up to several sample layers with velocity ranges, per-pad
  volume, pan, tuning, envelope, mute/solo and output routing. Kits are
  saved as `.fst`; external controller note layouts map pad triggers.
- Rust clone: `rustdaw-stock::fpc` (`Fpc`, `FpcPad`, `FpcLayer`,
  `FpcKit`, `NoteLayout`; implements `Instrument`): 16 pads, banks A/B,
  layers with velocity ranges, choke groups, per-pad pan/volume/tune,
  kit save/load, GM note layout.

### 3.6 Slicex

- Module: `Generators/Slicex/Slicex_x64.dll`, 1.0.50.5530. Description:
  "Drumloop slicer & rearranger."
- Factory presets: `Default`, `Minimal`, `Sustaining`. Data:
  `Data\Default\{Cut,LFO,Pan,Res,Speed,Vol}.fnv`, `Data\Envelopes`,
  `Data\LFO`, `Data\MIDI`, `Data\Maps`, `Data\Samples`, `Data\Artwork`.
- Observed labels and hints: `Auto-slice`, `Transient detection factor`,
  `Check for rhythmic content`, `Tempo-based period extractor`,
  `slices`, `Regions`, `Drum layering mode`, `Filter cutoff frequency`,
  `Filter resonance`, `Filter cutoff envelope / LFO amount`,
  `Pitch`, `Master pitch`, `Low mapping note`, `High mapping note`,
  `Output track offset`, `Slice up before stretching`, `Multiplier`,
  `Time stretch multiplicator`, `Tempo-based time`, `Enter Current deck`,
  `Scrub wheel`, `Run script / run last script`, `Apply correction
  profile`, `Declicker sensitivity`, `Enable denoiser`,
  `Set pitch in sample properties`, `Unassigned`.
- Strings: `TBDSlice`, `TBDSlices`, `DSP_BeatDetection`,
  `DSP_PitchDetection`, `DSP_SpectralPrint`, `DSP_Stretching`,
  `DSP_Declicking`, `DSP_Reverb`.
- Inference: loads one drum loop into a "deck", detects onsets/transients
  (beat + pitch + spectral-print helpers) and splits it into slices. Each
  slice gets a MIDI key from the mapping note range so slices can be
  re-triggered/rearranged, with per-slice pitch, filter, envelope, LFO and
  gain, optional time-stretch (elastique), declick fades and layering.
- Rust clone: `rustdaw-stock::slicex` (`Slicex`, `Slice`, `SliceDeck`;
  implements `Instrument`): energy/spectral onset detection, slicing with
  padding/crossfades, chromatic key map, per-slice playback with pitch,
  gain, reverse and time-stretch ratio.

## 4. Editors, routing and control plugins (and Edison)

### 4.1 Edison

- Module: `Effects/Edison/Edison_x64.dll`, 2.2.50.5530. Description: "An
  audio editor & recorder."
- Factory presets: `Default`, `3 min audio logger (input)`, `3 min audio
  logger (on play)`, `Record on audio input`, `Record on song playback`.
  Data: `Artwork`, `Envelopes`, `LFO`, `MIDI`, `Maps`, `Samples`,
  `Scripts\Examples\testdll_x64.dll`, `Spectrum gradients`.
- Observed labels and hints: `When / what to record`, `Regions`,
  `Selections`, `Edit`, `Preview`, `Zoom out full`, `Space Play / pause`,
  `Space Stop`, `Target tempo`, `Tempo-sync`, `Bin window width`,
  `Blur...`, `Blur scale`, `Blur order`, `Blur amount`,
  `Declicker sensitivity`, `Enable denoiser`, `Declipper threshold`,
  `Run script / run last script`, `Claw machine...` (menu easter egg),
  `Resample to this samplerate`, `Time stretch multiplicator`.
- Strings: `Spectrum`, `Spectral1`, `Spectral mask`, `TSpectralPrint`,
  `Convolution reverb...`, `Equalize...`, `Click-free (smooth) editing`,
  `elastique`, `DSP_FFT`, `DSP_Resample`, `DSP_Declicking`, `DSP_Reverb`,
  `DSP_IIR`.
- Inference: a large audio buffer (up to minutes long) with recording
  triggers (audio input, song playback/play, on-play logger), region and
  selection editing, clipboard edit operations, normalize/amplify, fades,
  reverse, resample, elastique time-stretch, spectral processing
  (FFT blur/denoise/spectral mask), declicker, convolution reverb and a
  scripting hook that can call external DLL scripts.
- Rust clone: `rustdaw-stock::edison` (`Edison`, `EdisonBuffer`,
  `Selection`, `RecordTrigger`; plain model, not a plugin ABI): sample
  buffer, selection, trim/cut/copy/paste, normalize, fade in/out, reverse,
  resample, WSOLA time-stretch, peak buckets for the waveform view and
  undo/redo of edits.

### 4.2 Patcher

- Modules: `Effects/Patcher/Patcher_x64.dll` (7,066,416 bytes) and
  `Generators/Patcher/Patcher_x64.dll` (7,061,808 bytes), both 2.2.53.0,
  same exports. Description: "A modular plugin."
- Factory presets: `Default`, `Compression`, `Filter`, `Special`,
  `X Day Hill`, `X WiseLabs`, `X Xenofish`, `X Youlean`.
- Observed labels and hints: `Surface`, `Control Surface`,
  `Show audio connections`, `Show parameter connections`, `Plugin editor`,
  `Instrument`, `Effects target`, `Patch number`, `Minimap Options`,
  `Quick fade out`, `Pitch shift`, `Overtone`, `Sample start/end offset`,
  `Use sample loop points`, `Normalize to 0dB`, `Add clipping at 0dB`,
  `Upsample to mixing frequency`, `Formant shift amount`, `time stretch`
  (many are shared framework labels).
- Strings: `TNode`, `TNodeList`, `Connection`, `Patcher`, `Surface`.
- Inference: Patcher hosts other plugins as nodes inside one plugin and
  routes audio, MIDI and parameter/control signals between them (the two
  builds are the effect and generator versions of the same patch host).
  The editor draws a surface with nodes and connection wires; a patch
  remembers nodes, positions, connections and plugin states.
- Rust clone: `rustdaw-stock::patcher` (`Patcher`, `PatchNode`,
  `PatchConnection`, `PatchPort`, `PatchSignal`; plain model): nodes with
  named audio/control ports, audio and control edges with gain, cycle
  rejection, topological processing order, graph rendering data.

### 4.3 Dashboard

- Module: `Generators/Dashboard/Dashboard_x64.dll`, 1.0.116.0.
  Description: "User-definable dashboard. (internal controller plugin)".
- Factory presets: `Empty`, `MIDI Out`, `Peavey`, `PhatBoy`, `Sliders`,
  `Wheels`, `XP30` (the hardware names map to MIDI controller templates).
  Data: `Artwork\3x8xosc`, `Dashboard Control Design.txt` (INI
  specification: sections `[Info]`, `[Properties]`, `[Items]`; every
  control has a unique name; bitmaps resolve relative to `Artwork` or the
  `.ini` folder).
- Observed labels and hints: `MIDI channel number`, `Coarse bank number
  (CC #0)`, `Fine bank number (CC #32)`, `Output port number`,
  `Patch number`, `Click to move one pixel up/down/left/right`,
  `Click to resize the control`, `Click to lock the editor`,
  `Click to unlock the editor`, `(click to configure) Unassigned`,
  `Control`, `Slider`, `OnPaintKnob`, `TSetKnobWidth`.
  Classes: `TDashboardPanel`, `TDashboardItem`, `TDashboardControl`,
  `TDashboardOption`.
- Inference: Dashboard is a panel of custom controls (sliders, knobs,
  wheels, sliders in `X3x8` grids) drawn from an INI/bitmap layout, with a
  design mode that moves/resizes/locks them. Each control is assigned a
  MIDI channel, bank (CC#0/CC#32), program/patch and output port, so the
  panel translates GUI moves into MIDI messages.
- Rust clone: `rustdaw-stock::dashboard` (`Dashboard`, `DashControl`,
  `ControlKind`, `MidiMapping`, `MidiMessage`; plain model): control
  rectangles, design/edit operations, MIDI CC mapping with learn, value
  curves and bank/port fields.

## 5. Rust clone map

| FL plugin | `rustdaw-stock` module | Interface | Main parameters / behaviour |
|-----------|------------------------|-----------|------------------------------|
| Gross Beat | `gross_beat` | `Processor` | mode, time/volume maps, length, crossfade, smoothing |
| Soundgoodizer | `soundgoodizer` | `Processor` | mode A-D, amount, pre-gain, low shelf, comp, limiter |
| Maximus | `maximus` | `Processor` | 3 bands, crossover freq/slope, per-band comp, pre/post gain, limiter |
| Fruity Limiter | `fruity_limiter` | `Processor` | comp threshold/ratio/knee/attack/release/RMS, ceiling, lookahead, gate, saturation |
| Parametric EQ 2 | `parametric_eq2` | `Processor` | 7 bands: type, freq, level, width, order; output; response curve |
| 3x Osc | `three_osc` | `Instrument` | 3 oscillators, shapes, pitch, detune, phase, pan, mix, invert, filter, DAHDSR |
| Sytrus | `sytrus` | `Instrument` | 6 operators, 6x6 FM/RM matrix, envelopes, filter, FX, presets |
| FLEX | `flex` | `Instrument` | preset packs, tags, layered preset engine, built-in presets |
| DirectWave | `directwave` | `Instrument` | sample zones per key/velocity, loops, envelopes, LFOs |
| FPC | `fpc` | `Instrument` | 16 pads, banks, layers, velocity ranges, kits, layouts |
| Slicex | `slicex` | `Instrument` | transient auto-slice, key map, per-slice pitch/filter/stretch |
| Edison | `edison` | model | buffer, selection, trim/copy/paste, normalize, fades, reverse, stretch, peaks |
| Patcher | `patcher` | model | nodes, ports, audio/control connections, processing order |
| Dashboard | `dashboard` | model | controls, layout, design edits, MIDI CC mapping, learn |

## 6. Open verification items

1. Capture reference renders from FL Studio (sine sweep, impulse, noise,
   step envelopes, distortion curves) for each effect and compare spectra
   and gain curves with the Rust clones. Without this, "sounds identical" is
   unproven; the clones currently match the documented control set and
   qualitative behaviour.
2. Disassemble the curve-generation and filter-coefficient functions in
   `Fruity Limiter`, `Maximus`, `Sytrus` and `3x Osc` with `tools/disasm_at.py`
   if exact coefficient constants are needed. This was not done here.
3. The `.fnv` maps and `.fst` presets are binary Image-Line formats; the
   clones define their own Rust preset structs and do not parse them.
4. No FL-native plugin ABI hosting is added; these are built-in Rust
   plugins exposed through RustDAW's own instrument/processor traits.
