//! Play a sine note through the real default output device.
//!
//! Run with `cargo run -p rustdaw-engine --example sine_device`. The example
//! opens the default CPAL output, renders 1 second of the engine, and exits.
//! It fails when the machine has no F32 default output at the default config.

use std::thread;
use std::time::Duration;

use rustdaw_engine::graph::Constant;
use rustdaw_engine::{
    CpalDevice, Engine, Lane, LaneSet, NoteEvent, NoteEventKind, NoteSink, SineInstrument,
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = CpalDevice::default_config()?;
    println!(
        "default output: {} Hz, {} channels, {} frame blocks",
        config.sample_rate, config.channels, config.block_frames
    );

    let mut lanes = LaneSet::new(config.channels, config.block_frames)?;
    let mut lane = Lane::new("silent", config.channels, config.block_frames)?;
    lane.add(Constant::new(0.0))?;
    lanes.add(lane)?;
    let mut engine = Engine::new(config, lanes, 1)?;
    engine.set_channel_instrument(0, SineInstrument::new(config.sample_rate)?)?;

    let note = NoteEvent {
        kind: NoteEventKind::On,
        tick: 0,
        track: 0,
        pattern: 0,
        key: 69,
        velocity: 100,
        pan: 0,
        pitch: 0.0,
        slide: false,
        porta: false,
        note_id: 1,
    };
    engine.schedule_note(0, note)?;
    engine.schedule_note(
        u64::from(config.sample_rate),
        NoteEvent {
            kind: NoteEventKind::Off,
            velocity: 0,
            ..note
        },
    )?;
    engine.set_note_sink(CountSink::default());

    let stream = engine.open_device()?;
    thread::sleep(Duration::from_millis(1_100));
    drop(stream);
    println!("sine tone finished on the default device");
    Ok(())
}

/// Keeps the engine note path observable without sharing an engine.
#[derive(Default)]
struct CountSink;

impl NoteSink for CountSink {
    fn handle(&mut self, event: &NoteEvent, offset: usize) {
        println!(
            "note {:?} key {} at block offset {}",
            event.kind, event.key, offset
        );
    }
}
