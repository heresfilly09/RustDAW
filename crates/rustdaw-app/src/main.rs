//! RustDAW demo runner.
//!
//! Plays one four-bar pattern clip on the default output device through a live
//! `PlaybackSession`. The session owns the transport, the loop re-arm and the
//! metronome. The chosen instrument is installed on channel 0, and the clip
//! sits on track 0, so its notes reach that instrument through the sequencer
//! and engine playback path. `--instrument` picks the sound, `--seconds` sets
//! the maximum play time, and `--list` names the choices. `--audio-clip`
//! places an imported WAV, FLAC or MP3 at tick zero. `--sandbox-effect` hosts
//! a VST3 effect in a child process. Type `play`, `record`, `stop` or `quit`
//! while the demo runs.

use core::f32::consts::TAU;
use std::io::BufRead;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use anyhow::{anyhow, bail, Context, Result};
use rustdaw_effects::{Limiter, ParametricEq};
use rustdaw_engine::graph::Constant;
use rustdaw_engine::{CpalDevice, DeviceConfig, Engine, Lane, LaneSet, SineInstrument};
use rustdaw_instruments::{
    Adsr, DrumMachine, DrumPad, FmSynth, Sample, Sampler, SamplerLayer, SubSynth, SynthParams,
    Waveform,
};
use rustdaw_mixer::{InsertChain, InsertEffect as Effect, InsertedInstrument};
use rustdaw_plugins::{
    AsyncSandboxedVst3, SandboxMode, SandboxPolicy, Vst3Instance, Vst3Instrument,
};
use rustdaw_project::{LiveMidiKind, MidiInputDevice, PlaybackSession, SessionHandle};
use rustdaw_sequencer::note::Note;
use rustdaw_sequencer::pattern::{Arrangement, Clip, Pattern, PatternBank};
use rustdaw_sequencer::tempo::TempoMap;
use rustdaw_sequencer::BAR_TICKS;

/// Instruments that the demo can install on channel 0.
const INSTRUMENTS: [&str; 5] = ["sine", "synth", "sampler", "drums", "fm"];

/// Play time when `--seconds` is absent. Twelve seconds crosses the default
/// four-bar loop once at 120 BPM, so the loop re-arm is audible.
const DEFAULT_SECONDS: f32 = 12.0;

/// Longest play time that `--seconds` accepts.
const MAX_SECONDS: f32 = 3_600.0;

const USAGE: &str = "use --editor, --plugin-editor <path>, --instrument <name>, --seconds <number>, --midi <port>, --audio-clip <path>, --vst3-effect <path>, --sandbox-effect <path>, --vst3-instrument <path>, --no-loop, --no-click, --list or --list-midi";

/// What the demo does for this run.
#[derive(Debug)]
enum Command {
    /// Print the instrument names.
    List,
    /// Print the MIDI input ports.
    ListMidi,
    /// Open the piano-roll and step editor.
    Editor,
    /// Open one VST3 plugin's own editor window.
    PluginEditor(String),
    /// Play the demo clip.
    Play(Options),
}

/// Playback choices from the command line.
#[derive(Debug)]
struct Options {
    instrument: String,
    seconds: f32,
    loop_enabled: bool,
    click: bool,
    midi_port: Option<usize>,
    vst3_effect: Option<String>,
    sandbox_effect: Option<String>,
    vst3_instrument: Option<String>,
    audio_clip: Option<String>,
}

fn main() -> Result<()> {
    match parse_args(std::env::args().skip(1))? {
        Command::List => {
            println!("instruments: {}", INSTRUMENTS.join(", "));
            Ok(())
        }
        Command::ListMidi => {
            let ports = MidiInputDevice::ports()?;
            if ports.is_empty() {
                println!("no MIDI input ports");
            }
            for port in ports {
                println!("{}: {}", port.index, port.name);
            }
            Ok(())
        }
        Command::Editor => rustdaw_ui::run().map_err(|error| anyhow!("editor: {error}")),
        Command::PluginEditor(path) => open_plugin_editor(&path),
        Command::Play(options) => play(options),
    }
}

/// Read the arguments. A bad value is an error, never a panic.
fn parse_args(args: impl Iterator<Item = String>) -> Result<Command> {
    let mut instrument = String::from("synth");
    let mut seconds = DEFAULT_SECONDS;
    let mut loop_enabled = true;
    let mut click = true;
    let mut midi_port = None;
    let mut vst3_effect = None;
    let mut sandbox_effect = None;
    let mut vst3_instrument = None;
    let mut audio_clip = None;
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--instrument" => {
                instrument = args.next().context("--instrument needs a name")?;
                if !INSTRUMENTS.contains(&instrument.as_str()) {
                    bail!(
                        "unknown instrument {instrument}; choose one of {}",
                        INSTRUMENTS.join(", ")
                    );
                }
            }
            "--seconds" => {
                let value = args.next().context("--seconds needs a number")?;
                let parsed: f32 = value
                    .parse()
                    .with_context(|| format!("--seconds needs a number, got {value}"))?;
                if !(0.0..=MAX_SECONDS).contains(&parsed) {
                    bail!("--seconds must be between 0 and {MAX_SECONDS}, got {value}");
                }
                seconds = parsed;
            }
            "--no-loop" => loop_enabled = false,
            "--no-click" => click = false,
            "--list" => return Ok(Command::List),
            "--list-midi" => return Ok(Command::ListMidi),
            "--editor" => return Ok(Command::Editor),
            "--plugin-editor" => {
                let path = args
                    .next()
                    .context("--plugin-editor needs a VST3 bundle or module path")?;
                if path.is_empty() {
                    bail!("--plugin-editor needs a path");
                }
                return Ok(Command::PluginEditor(path));
            }
            "--midi" => {
                let value = args.next().context("--midi needs a port index")?;
                midi_port = Some(
                    value
                        .parse()
                        .with_context(|| format!("--midi needs a port index, got {value}"))?,
                );
            }
            "--vst3-effect" => {
                vst3_effect = Some(
                    args.next()
                        .context("--vst3-effect needs a VST3 bundle or module path")?,
                );
                if vst3_effect.as_deref() == Some("") {
                    bail!("--vst3-effect needs a path");
                }
            }
            "--vst3-instrument" => {
                vst3_instrument = Some(
                    args.next()
                        .context("--vst3-instrument needs a VST3 bundle or module path")?,
                );
                if vst3_instrument.as_deref() == Some("") {
                    bail!("--vst3-instrument needs a path");
                }
            }
            "--sandbox-effect" => {
                sandbox_effect = Some(
                    args.next()
                        .context("--sandbox-effect needs a VST3 bundle or module path")?,
                );
                if sandbox_effect.as_deref() == Some("") {
                    bail!("--sandbox-effect needs a path");
                }
            }
            "--audio-clip" => {
                audio_clip = Some(
                    args.next()
                        .context("--audio-clip needs an audio file path")?,
                );
                if audio_clip.as_deref() == Some("") {
                    bail!("--audio-clip needs a path");
                }
            }
            other => bail!("unknown argument {other}; {USAGE}"),
        }
    }
    Ok(Command::Play(Options {
        instrument,
        seconds,
        loop_enabled,
        click,
        midi_port,
        vst3_effect,
        sandbox_effect,
        vst3_instrument,
        audio_clip,
    }))
}

#[cfg(windows)]
fn open_plugin_editor(path: &str) -> Result<()> {
    let instance = Vst3Instance::load(Path::new(path))
        .with_context(|| format!("cannot load VST3 plugin {path}"))?;
    let mut window = rustdaw_plugins::Vst3EditorWindow::open(&instance)
        .with_context(|| format!("cannot open the editor for {path}"))?;
    let size = window.size()?;
    println!(
        "VST3 editor for {path}: {}x{}, window {}",
        size.width,
        size.height,
        window.hwnd()
    );
    while window.is_open() {
        window.pump(std::time::Duration::from_millis(8));
    }
    Ok(())
}

#[cfg(not(windows))]
fn open_plugin_editor(_path: &str) -> Result<()> {
    bail!("the vendor VST3 editor window is Windows-only")
}

fn play(options: Options) -> Result<()> {
    let name = options.instrument;
    let config = CpalDevice::default_config()?;
    let mut lanes = LaneSet::new(config.channels, config.block_frames)?;
    let mut lane = Lane::new("silent", config.channels, config.block_frames)?;
    lane.add(Constant::new(0.0))?;
    lanes.add(lane)?;
    let mut engine = Engine::new(config, lanes, 1)?;

    install(
        &mut engine,
        &name,
        &config,
        options.vst3_effect.as_deref(),
        options.sandbox_effect.as_deref(),
        options.vst3_instrument.as_deref(),
    )?;
    let (bank, arrangement) = song()?;
    let mut session = PlaybackSession::new(engine, bank, arrangement, TempoMap::new(120.0)?)?;
    if let Some(path) = options.audio_clip.as_deref() {
        let id = session
            .add_audio_clip(0, 0, Path::new(path))
            .with_context(|| format!("cannot import audio clip {path}"))?;
        let clip = session
            .timeline_audio_clips()
            .iter()
            .find(|clip| clip.id == id)
            .context("audio clip was just added")?;
        println!(
            "audio clip {id}: {} frames at {} Hz, {} ticks on track 0",
            clip.source.frames(),
            clip.source.sample_rate(),
            clip.length_tick
        );
    }
    if options.loop_enabled {
        session.set_loop(0, 4 * BAR_TICKS)?;
    }
    session.metronome_mut().set_enabled(options.click);
    let handle = session.handle();
    let midi_sender = session.midi_sender();
    let _midi = match options.midi_port {
        Some(index) => {
            let midi_handle = handle.clone();
            let device = MidiInputDevice::open_with(index, move |event| {
                if event.kind == LiveMidiKind::NoteOn
                    && !midi_handle.is_playing()
                    && !midi_handle.is_recording()
                {
                    midi_handle.play();
                }
                let _ = midi_sender.try_send(event);
            })
            .with_context(|| format!("cannot open MIDI input {index}"))?;
            println!("MIDI input {index} connected");
            Some(device)
        }
        None => None,
    };

    println!(
        "playing channel 0 through the {name} instrument and its insert chain; loop {}, click {}",
        if options.loop_enabled { "on" } else { "off" },
        if options.click { "on" } else { "off" }
    );
    println!("commands: play, record, stop, quit");
    let stream = CpalDevice::open_default(config, move |block| {
        if session.render(block).is_err() {
            block.clear();
        }
    })?;
    handle.play();
    let result = run_commands(&handle, Duration::from_secs_f32(options.seconds));
    drop(stream);
    result
}

/// Read play, record, stop and quit commands until the time limit.
fn run_commands(handle: &SessionHandle, duration: Duration) -> Result<()> {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else { break };
            if sender.send(line).is_err() {
                break;
            }
        }
    });
    let deadline = Instant::now() + duration;
    let mut stdin_open = true;
    while Instant::now() < deadline {
        if !stdin_open {
            std::thread::sleep(Duration::from_millis(25));
            continue;
        }
        match receiver.recv_timeout(Duration::from_millis(25)) {
            Ok(line) => match line.trim() {
                "play" => {
                    handle.play();
                    println!("playing");
                }
                "record" => {
                    handle.record();
                    println!("recording audio and MIDI");
                }
                "stop" => {
                    handle.stop();
                    println!("stopped at the launch tick");
                }
                "quit" => return Ok(()),
                "" => {}
                other => println!("unknown command {other}; use play, record, stop or quit"),
            },
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => stdin_open = false,
        }
    }
    Ok(())
}

fn install(
    engine: &mut Engine,
    name: &str,
    config: &DeviceConfig,
    vst3_effect: Option<&str>,
    sandbox_effect: Option<&str>,
    vst3_instrument: Option<&str>,
) -> Result<()> {
    let rate = config.sample_rate;
    if let Some(path) = vst3_instrument {
        let instrument =
            Vst3Instrument::load(Path::new(path), rate, config.block_frames, config.channels)
                .with_context(|| format!("cannot load VST3 instrument {path}"))?;
        let channel = channel_instrument(rate, config, instrument, vst3_effect, sandbox_effect)?;
        engine.set_channel_instrument(0, channel)?;
        return Ok(());
    }
    match name {
        "sine" => {
            let mut instrument = SineInstrument::new(rate)?;
            instrument.set_gain(0.25);
            let channel =
                channel_instrument(rate, config, instrument, vst3_effect, sandbox_effect)?;
            engine.set_channel_instrument(0, channel)?;
        }
        "synth" => {
            let channel =
                channel_instrument(rate, config, synth(rate)?, vst3_effect, sandbox_effect)?;
            engine.set_channel_instrument(0, channel)?;
        }
        "sampler" => {
            let channel =
                channel_instrument(rate, config, sampler(rate)?, vst3_effect, sandbox_effect)?;
            engine.set_channel_instrument(0, channel)?;
        }
        "drums" => {
            let channel =
                channel_instrument(rate, config, drums(rate)?, vst3_effect, sandbox_effect)?;
            engine.set_channel_instrument(0, channel)?;
        }
        "fm" => {
            let channel = channel_instrument(rate, config, fm(rate)?, vst3_effect, sandbox_effect)?;
            engine.set_channel_instrument(0, channel)?;
        }
        other => bail!("unknown instrument {other}"),
    }
    Ok(())
}

/// Put the channel instrument behind the insert chain.
fn channel_instrument(
    rate: u32,
    config: &DeviceConfig,
    instrument: impl rustdaw_engine::Instrument + 'static,
    vst3_effect: Option<&str>,
    sandbox_effect: Option<&str>,
) -> Result<InsertedInstrument> {
    let mut chain = InsertChain::new("channel 0", config.channels, config.block_frames)?;
    let mut eq = ParametricEq::new(rate)?;
    eq.set_gain(0, 3.0)?;
    chain.add(Effect::eq(eq))?;
    chain.add(Effect::limiter(Limiter::new(rate)?))?;
    if let Some(path) = vst3_effect {
        let effect = Vst3Instance::load_with(Path::new(path), f64::from(rate), config.block_frames)
            .with_context(|| format!("cannot load VST3 effect {path}"))?;
        chain.add(Effect::external(effect))?;
    }
    if let Some(path) = sandbox_effect {
        let effect = AsyncSandboxedVst3::spawn(
            Path::new(path),
            rate,
            config.block_frames,
            config.channels,
            SandboxPolicy::new(SandboxMode::SharedMemory).with_timeouts(500, 250),
        )
        .with_context(|| format!("cannot start sandboxed VST3 effect {path}"))?;
        chain.add(Effect::external(effect))?;
    }
    Ok(InsertedInstrument::new(rate, instrument, chain)?)
}

/// One 4/4 bar of an arpeggio with a bass note.
fn song() -> Result<(PatternBank, Arrangement)> {
    let mut bank = PatternBank::new();
    let id = bank.create("demo", 1)?;
    let pattern: &mut Pattern = bank.get_mut(id).context("pattern was just created")?;
    for (key, tick) in [
        (60u8, 0i64),
        (64, 12),
        (67, 24),
        (72, 36),
        (67, 48),
        (64, 60),
        (55, 72),
        (48, 84),
    ] {
        pattern.notes.add(Note::new(key, tick, 12)?)?;
    }
    let mut arrangement = Arrangement::new(1)?;
    for bar in 0..4 {
        arrangement.add_clip(Clip::new(id, 0, bar * BAR_TICKS, BAR_TICKS, 0)?)?;
    }
    Ok((bank, arrangement))
}

fn synth(rate: u32) -> Result<SubSynth> {
    let params = SynthParams {
        osc1_wave: Waveform::Saw,
        osc2_wave: Waveform::Square,
        osc_mix: 0.35,
        cutoff_hz: 1_600.0,
        resonance: 0.35,
        filter_env: 0.6,
        amp: Adsr {
            attack: 0.01,
            decay: 0.15,
            sustain: 0.6,
            release: 0.2,
        },
        gain: 0.3,
        ..Default::default()
    };
    params.validate()?;
    Ok(SubSynth::new(rate, params)?)
}

fn sampler(rate: u32) -> Result<Sampler> {
    let frames = rate as usize / 2;
    let data = (0..frames)
        .map(|index| {
            let time = index as f32 / rate as f32;
            (TAU * 220.0 * time).sin() * (-6.0 * time).exp() * 0.8
        })
        .collect();
    let mut sampler = Sampler::new(rate)?;
    let sample = sampler.add_sample(Sample::new(data, rate, 60)?)?;
    sampler.add_layer(SamplerLayer::new(sample))?;
    sampler.set_gain(0.8)?;
    Ok(sampler)
}

fn drums(rate: u32) -> Result<DrumMachine> {
    let mut machine = DrumMachine::new(rate)?;
    let kick = machine.add_sample(Sample::new(kick_sample(rate), rate, 60)?)?;
    let snare = machine.add_sample(Sample::new(snare_sample(rate), rate, 60)?)?;
    let hat = machine.add_sample(Sample::new(hat_sample(rate), rate, 60)?)?;
    for (pad_index, (note, sample)) in [(60u8, kick), (64, snare), (67, hat), (72, kick)]
        .iter()
        .enumerate()
    {
        let mut pad = DrumPad::new(*note);
        pad.sample = Some(*sample);
        machine.set_pad(pad_index, pad)?;
    }
    machine.set_gain(0.8)?;
    Ok(machine)
}

fn fm(rate: u32) -> Result<FmSynth> {
    Ok(FmSynth::new(rate)?)
}

/// A pitch-swept sine kick.
fn kick_sample(rate: u32) -> Vec<f32> {
    let frames = rate as usize / 4;
    (0..frames)
        .map(|index| {
            let time = index as f32 / rate as f32;
            let frequency = 120.0 * (-30.0 * time).exp() + 45.0;
            (TAU * frequency * time).sin() * (-18.0 * time).exp()
        })
        .collect()
}

/// Noise plus a short low tone.
fn snare_sample(rate: u32) -> Vec<f32> {
    let frames = rate as usize / 4;
    let mut state = 0x1234_5678_u32;
    (0..frames)
        .map(|index| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (state >> 8) as f32 / 16_777_216.0 - 1.0;
            let time = index as f32 / rate as f32;
            (noise * 0.6 + (TAU * 180.0 * time).sin() * 0.4) * (-14.0 * time).exp()
        })
        .collect()
}

/// Bright short noise.
fn hat_sample(rate: u32) -> Vec<f32> {
    let frames = rate as usize / 8;
    let mut state = 0x9E37_79B9_u32;
    (0..frames)
        .map(|index| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (state >> 8) as f32 / 16_777_216.0 - 1.0;
            let time = index as f32 / rate as f32;
            noise * (-60.0 * time).exp() * 0.5
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Command> {
        parse_args(args.iter().map(|arg| (*arg).to_string()))
    }

    fn options(args: &[&str]) -> Options {
        match parse(args).unwrap() {
            Command::Play(options) => options,
            Command::List | Command::ListMidi | Command::Editor | Command::PluginEditor(_) => {
                panic!("expected a play command")
            }
        }
    }

    #[test]
    fn the_defaults_play_the_synth_for_eight_seconds() {
        let options = options(&[]);
        assert_eq!(options.instrument, "synth");
        assert_eq!(options.seconds, DEFAULT_SECONDS);
        assert!(options.loop_enabled);
        assert!(options.click);
    }

    #[test]
    fn loop_and_click_can_be_turned_off() {
        let options = options(&["--no-loop", "--no-click"]);
        assert!(!options.loop_enabled);
        assert!(!options.click);
    }

    #[test]
    fn a_finite_seconds_value_is_accepted() {
        assert_eq!(options(&["--seconds", "2.5"]).seconds, 2.5);
        assert_eq!(options(&["--seconds", "0"]).seconds, 0.0);
    }

    #[test]
    fn a_bad_seconds_value_is_an_error() {
        for value in ["-1", "nan", "inf", "-inf", "4000", "fast", "", "1e10"] {
            let error = match parse(&["--seconds", value]) {
                Ok(command) => panic!("--seconds {value} was accepted: {command:?}"),
                Err(error) => error,
            };
            assert!(
                error.to_string().contains("--seconds"),
                "--seconds {value} gave: {error}"
            );
        }
    }

    #[test]
    fn a_missing_seconds_value_is_an_error() {
        let error = parse(&["--seconds"]).unwrap_err();
        assert!(error.to_string().contains("--seconds"));
    }

    #[test]
    fn list_names_the_instruments_and_bad_names_are_errors() {
        assert!(matches!(parse(&["--list"]), Ok(Command::List)));
        assert!(matches!(parse(&["--list-midi"]), Ok(Command::ListMidi)));
        assert!(matches!(parse(&["--editor"]), Ok(Command::Editor)));
        assert!(matches!(
            parse(&["--plugin-editor", "effect.vst3"]),
            Ok(Command::PluginEditor(path)) if path == "effect.vst3"
        ));
        assert!(parse(&["--plugin-editor"]).is_err());
        assert!(parse(&["--plugin-editor", ""]).is_err());
        assert!(parse(&["--instrument", "bogus"]).is_err());
        assert!(parse(&["--wat"]).is_err());
        assert_eq!(options(&["--instrument", "drums"]).instrument, "drums");
    }

    #[test]
    fn a_midi_port_is_optional_and_checked() {
        assert_eq!(options(&[]).midi_port, None);
        assert_eq!(options(&["--midi", "2"]).midi_port, Some(2));
        assert!(parse(&["--midi"]).is_err());
        assert!(parse(&["--midi", "fast"]).is_err());
    }

    #[test]
    fn an_audio_clip_and_a_sandbox_effect_are_optional_paths() {
        let options = options(&[
            "--audio-clip",
            "drums.wav",
            "--sandbox-effect",
            "effect.vst3",
        ]);
        assert_eq!(options.audio_clip.as_deref(), Some("drums.wav"));
        assert_eq!(options.sandbox_effect.as_deref(), Some("effect.vst3"));
        assert!(parse(&["--audio-clip"]).is_err());
        assert!(parse(&["--sandbox-effect", ""]).is_err());
    }
}
