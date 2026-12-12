//! Send a real note through the loopMIDI port into a playback session.
//!
//! The test opens `RustDAW Test` as an input, opens the same port as a MIDI
//! output, sends note-on and note-off, and renders the session. A second test
//! records notes, a controller change and pitch bend. Both fail when the port
//! is missing on Windows.

use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use midir::MidiOutput;
use rustdaw_engine::graph::Constant;
use rustdaw_engine::{AudioBlock, DeviceConfig, Engine, Lane, LaneSet, SineInstrument};
use rustdaw_project::{LiveMidiKind, MidiInputDevice, PlaybackSession};
use rustdaw_sequencer::pattern::{Arrangement, PatternBank};
use rustdaw_sequencer::tempo::TempoMap;

const PORT_NAME: &str = "RustDAW Test";
const RATE: u32 = 48_000;
const FRAMES: usize = 512;
static PORT_LOCK: Mutex<()> = Mutex::new(());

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
#[ignore = "requires an active loopMIDI loopback; physical check tracked in issue 6"]
fn a_loopmidi_note_reaches_the_sequencer() {
    let _port_guard = PORT_LOCK.lock().unwrap();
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

#[test]
#[ignore = "requires an active loopMIDI loopback; physical check tracked in issue 6"]
fn live_midi_records_notes_controllers_and_bend() {
    let _port_guard = PORT_LOCK.lock().unwrap();
    if !cfg!(windows) {
        eprintln!("skipping: loopMIDI is a Windows driver");
        return;
    }
    let ports = MidiInputDevice::ports().expect("enumerate MIDI inputs");
    let port = ports
        .iter()
        .find(|port| port.name == PORT_NAME)
        .unwrap_or_else(|| {
            panic!("no `{PORT_NAME}` MIDI input; install loopMIDI and create the port")
        });
    let output = MidiOutput::new("RustDAW recording test output").expect("open MIDI output");
    let output_port = output
        .ports()
        .into_iter()
        .find(|candidate| output.port_name(candidate).as_deref() == Ok(PORT_NAME))
        .unwrap_or_else(|| panic!("no `{PORT_NAME}` MIDI output"));

    let mut session = session();
    let sender = session.midi_sender();
    let _input = MidiInputDevice::open(port.index, sender).expect("open the loopMIDI input");
    let mut connection = output
        .connect(&output_port, "RustDAW recording test")
        .expect("open the loopMIDI output");
    let handle = session.handle();
    handle.record();
    let mut block = AudioBlock::new(1, FRAMES).unwrap();
    for _ in 0..3 {
        session.render(&mut block).unwrap();
        thread::sleep(Duration::from_millis(10));
    }

    connection.send(&[0x90, 60, 110]).expect("note-on");
    thread::sleep(Duration::from_millis(30));
    session.render(&mut block).unwrap();
    connection.send(&[0xB0, 1, 64]).expect("controller");
    thread::sleep(Duration::from_millis(30));
    session.render(&mut block).unwrap();
    connection.send(&[0xE0, 0x00, 0x40]).expect("pitch bend");
    thread::sleep(Duration::from_millis(30));
    session.render(&mut block).unwrap();
    connection.send(&[0x80, 60, 0]).expect("note-off");
    thread::sleep(Duration::from_millis(30));
    session.render(&mut block).unwrap();

    handle.stop();
    session.render(&mut block).unwrap();
    let take = session.live_midi_takes().last().expect("a live MIDI take");
    let events = &take.events;
    assert!(
        events.iter().any(|event| event.kind == LiveMidiKind::NoteOn
            && event.data1 == 60
            && event.data2 == 110
            && event.channel == 0),
        "note-on missing: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|event| event.kind == LiveMidiKind::NoteOff && event.data1 == 60),
        "note-off missing: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|event| event.kind == LiveMidiKind::ControlChange
                && event.data1 == 1
                && event.data2 == 64),
        "controller missing: {events:?}"
    );
    assert!(
        events
            .iter()
            .any(|event| event.kind == LiveMidiKind::PitchBend && event.data2 == 64),
        "pitch bend missing: {events:?}"
    );
    let on = events
        .iter()
        .position(|event| event.kind == LiveMidiKind::NoteOn)
        .unwrap();
    let off = events
        .iter()
        .position(|event| event.kind == LiveMidiKind::NoteOff)
        .unwrap();
    assert!(on < off);
    assert!(events[off].tick >= events[on].tick);
    println!("recorded live MIDI events: {events:?}");
}
