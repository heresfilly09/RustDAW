//! Play live loopMIDI notes through the Surge XT VST3 instrument.
//!
//! The input callback feeds `PlaybackSession`, the session drives the VST3
//! instrument on track 0, and the final CPAL callback is tapped for sound.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use midir::MidiOutput;
use rustdaw_effects::Limiter;
use rustdaw_engine::graph::Constant;
use rustdaw_engine::{AudioBlock, CpalDevice, Engine, Lane, LaneSet};
use rustdaw_mixer::{InsertChain, InsertEffect, InsertedInstrument};
use rustdaw_plugins::Vst3Instrument;
use rustdaw_project::{MidiInputDevice, PlaybackSession};
use rustdaw_sequencer::pattern::{Arrangement, PatternBank};
use rustdaw_sequencer::tempo::TempoMap;

const PORT_NAME: &str = "RustDAW Test";

fn surge_xt() -> std::path::PathBuf {
    std::path::PathBuf::from(r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT.vst3")
}

#[cfg(windows)]
#[test]
#[ignore = "requires an active loopMIDI loopback; physical check tracked in issue 6"]
fn live_midi_reaches_surge_xt_and_the_device() {
    let path = surge_xt();
    assert!(
        path.is_dir(),
        "Surge XT is not installed at {}",
        path.display()
    );
    let ports = MidiInputDevice::ports().unwrap();
    let port = ports
        .iter()
        .find(|port| port.name == PORT_NAME)
        .unwrap_or_else(|| panic!("no `{PORT_NAME}` MIDI input"));
    let output = MidiOutput::new("RustDAW instrument test").unwrap();
    let output_port = output
        .ports()
        .into_iter()
        .find(|candidate| output.port_name(candidate).as_deref() == Ok(PORT_NAME))
        .unwrap_or_else(|| panic!("no `{PORT_NAME}` MIDI output"));

    let config = match CpalDevice::default_config() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("skipping the real-device test: {error}");
            return;
        }
    };
    assert_eq!(config.channels, 2);

    let mut lanes = LaneSet::new(config.channels, config.block_frames).unwrap();
    let mut lane = Lane::new("silent", config.channels, config.block_frames).unwrap();
    lane.add(Constant::new(0.0)).unwrap();
    lanes.add(lane).unwrap();
    let mut engine = Engine::new(config, lanes, 1).unwrap();

    let instrument = Vst3Instrument::load(
        &path,
        config.sample_rate,
        config.block_frames,
        config.channels,
    )
    .unwrap();
    let mut chain = InsertChain::new("channel 0", config.channels, config.block_frames).unwrap();
    chain
        .add(InsertEffect::limiter(
            Limiter::new(config.sample_rate).unwrap(),
        ))
        .unwrap();
    engine
        .set_channel_instrument(
            0,
            InsertedInstrument::new(config.sample_rate, instrument, chain).unwrap(),
        )
        .unwrap();

    let mut session = PlaybackSession::new(
        engine,
        PatternBank::new(),
        Arrangement::new(1).unwrap(),
        TempoMap::new(120.0).unwrap(),
    )
    .unwrap();
    let handle = session.handle();
    let input = MidiInputDevice::open(port.index, session.midi_sender()).unwrap();
    let mut connection = output
        .connect(&output_port, "RustDAW instrument test")
        .unwrap();

    let device_peak = Arc::new(AtomicU32::new(0));
    let errors = Arc::new(AtomicU32::new(0));
    let callbacks = Arc::new(AtomicU32::new(0));
    let peak_tap = Arc::clone(&device_peak);
    let error_tap = Arc::clone(&errors);
    let callback_tap = Arc::clone(&callbacks);
    let mut block = AudioBlock::new(config.channels, config.block_frames).unwrap();
    let stream = CpalDevice::open_default(config, move |device_block| {
        callback_tap.fetch_add(1, Ordering::Relaxed);
        if session.render(&mut block).is_err() || device_block.copy_from(&block).is_err() {
            error_tap.fetch_add(1, Ordering::Relaxed);
            device_block.clear();
            return;
        }
        let peak = device_block
            .channel(0)
            .iter()
            .chain(device_block.channel(1).iter())
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        peak_tap.fetch_max(peak.to_bits(), Ordering::Relaxed);
    })
    .expect("open the default output device");

    handle.play();
    thread::sleep(Duration::from_millis(100));
    connection.send(&[0x90, 60, 100]).unwrap();
    thread::sleep(Duration::from_millis(1_200));
    connection.send(&[0x80, 60, 0]).unwrap();
    thread::sleep(Duration::from_millis(50));
    drop(stream);

    let peak = f32::from_bits(device_peak.load(Ordering::Relaxed));
    let error_count = errors.load(Ordering::Relaxed);
    let callback_count = callbacks.load(Ordering::Relaxed);
    println!("callbacks {callback_count}, errors {error_count}, device peak {peak:.4}");
    assert!(callback_count > 0);
    assert_eq!(error_count, 0);
    assert!(
        peak > 0.01,
        "the VST3 instrument reached the device silent: {peak}"
    );
    drop(input);
}
