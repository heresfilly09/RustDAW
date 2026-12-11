//! Send a real note through the loopMIDI port into a playback session.
//!
//! The test opens `RustDAW Test` as an input, opens the same port as a MIDI
//! output, sends note-on and note-off, and renders the session. It skips only
//! when the loopMIDI port is not installed.

use std::thread;
use std::time::{Duration, Instant};

use midir::MidiOutput;
use rustdaw_engine::graph::Constant;
use rustdaw_engine::{AudioBlock, DeviceConfig, Engine, Lane, LaneSet, SineInstrument};
use rustdaw_project::{MidiInputDevice, PlaybackSession};
use rustdaw_sequencer::pattern::{Arrangement, PatternBank};
use rustdaw_sequencer::tempo::TempoMap;

const PORT_NAME: &str = "RustDAW Test";
const RATE: u32 = 48_000;
const FRAMES: usize = 512;

fn session() -> PlaybackSession {
    let config = DeviceConfig::new(RATE, 1, FRAMES).unwrap();
    let mut lanes = LaneSet::new(1, FRAMES).unwrap();
    let mut lane = Lane::new("silent", 1, FRAMES).unwrap();
    lane.add(Constant::new(0.0)).unwrap();
    lanes.add(lane).unwrap();
    let mut engine = Engine::new(config, lanes, 1).unwrap();
    engine
        .set_channel_instrument(0, SineInstrument::new(RATE).unwrap())
        .unwrap();
    PlaybackSession::new(
        engine,
        PatternBank::new(),
        Arrangement::new(1).unwrap(),
        TempoMap::new(120.0).unwrap(),
    )
    .unwrap()
}

fn peak(block: &AudioBlock) -> f32 {
    block
        .channel(0)
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
}

#[test]
fn a_loopmidi_note_reaches_the_sequencer() {
    if !cfg!(windows) {
        eprintln!("skipping: loopMIDI is a Windows driver");
        return;
    }
    let ports = MidiInputDevice::ports().expect("enumerate MIDI inputs");
    let Some(port) = ports.iter().find(|port| port.name == PORT_NAME) else {
        panic!("no `{PORT_NAME}` MIDI input; install loopMIDI and create the port");
    };

    let output = MidiOutput::new("RustDAW loopback test output").expect("open MIDI output");
    let Some(output_port) = output
        .ports()
        .into_iter()
        .find(|candidate| output.port_name(candidate).as_deref() == Ok(PORT_NAME))
    else {
        panic!("no `{PORT_NAME}` MIDI output; install loopMIDI and create the port");
    };

    let mut session = session();
    let sender = session.midi_sender();
    let input = MidiInputDevice::open(port.index, sender).expect("open the loopMIDI input");
    let mut connection = output
        .connect(&output_port, "RustDAW loopback test")
        .expect("open the loopMIDI output");
    let handle = session.handle();
    handle.play();
    let mut block = AudioBlock::new(1, FRAMES).unwrap();

    println!("sending note-on through `{}`", port.name);
    connection.send(&[0x90, 60, 100]).expect("send note-on");
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut heard = 0.0_f32;
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
        session.render(&mut block).unwrap();
        heard = heard.max(peak(&block));
        if heard > 0.01 {
            break;
        }
    }
    assert!(heard > 0.01, "the loopMIDI note was silent: {heard}");

    connection.send(&[0x80, 60, 0]).expect("send note-off");
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut tail = f32::MAX;
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
        session.render(&mut block).unwrap();
        tail = peak(&block);
        if tail < 0.01 {
            break;
        }
    }
    assert!(tail < 0.01, "the loopMIDI note did not stop: {tail}");
    println!("note reached the session at peak {heard:.4}, tail {tail:.4}");
    drop(input);
}
