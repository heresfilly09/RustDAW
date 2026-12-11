//! End-to-end pipeline against the real default output device.
//!
//! The test builds a pattern clip, plays it through the sine instrument, runs
//! the engine block through a channel strip and the master limiter, meters the
//! result, and sends those samples to the default CPAL device. A callback tap
//! records the highest sample handed to the driver, so silence fails the test.
//!
//! A machine without a default F32 output skips the run instead of failing.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rustdaw_engine::graph::{BlockContext, Constant, Inputs, Processor};
use rustdaw_engine::{AudioBlock, CpalDevice, Engine, Lane, LaneSet, SineInstrument};
use rustdaw_mixer::{ChannelStrip, MasterBus, Meter, MAX_METER_CHANNELS};
use rustdaw_project::PlaybackSession;
use rustdaw_sequencer::note::Note;
use rustdaw_sequencer::pattern::{Arrangement, Clip, PatternBank};
use rustdaw_sequencer::tempo::TempoMap;
use rustdaw_sequencer::BAR_TICKS;

#[test]
fn pattern_to_sine_to_mixer_to_limiter_reaches_a_real_device() {
    let config = match CpalDevice::default_config() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("skipping the real-device test: {error}");
            return;
        }
    };
    if !(1..=MAX_METER_CHANNELS).contains(&config.channels) {
        eprintln!(
            "skipping the real-device test: {} channels is outside the meter range",
            config.channels
        );
        return;
    }

    let mut lanes = LaneSet::new(config.channels, config.block_frames).unwrap();
    let mut lane = Lane::new("silent", config.channels, config.block_frames).unwrap();
    lane.add(Constant::new(0.0)).unwrap();
    lanes.add(lane).unwrap();
    let mut engine = Engine::new(config, lanes, 1).unwrap();
    engine
        .set_channel_instrument(0, SineInstrument::new(config.sample_rate).unwrap())
        .unwrap();

    let mut bank = PatternBank::new();
    let id = bank.create("pipeline", 1).unwrap();
    let pattern = bank.get_mut(id).unwrap();
    for step in 0..8 {
        pattern
            .notes
            .add(Note::new(69 + ((step % 3) * 3) as u8, i64::from(step) * 48, 48).unwrap())
            .unwrap();
    }
    let mut arrangement = Arrangement::new(1).unwrap();
    arrangement
        .add_clip(Clip::new(id, 0, 0, BAR_TICKS, 0).unwrap())
        .unwrap();
    let mut session =
        PlaybackSession::new(engine, bank, arrangement, TempoMap::new(120.0).unwrap()).unwrap();
    let handle = session.handle();

    let mut strip = ChannelStrip::new("channel 0", config.channels, config.block_frames).unwrap();
    strip.set_gain_db(-3.0).unwrap();
    let mut master =
        MasterBus::new(config.sample_rate, config.channels, config.block_frames).unwrap();
    master.set_gain(10.0_f32.powf(-1.0 / 20.0)).unwrap();
    let mut meter = Meter::new(config.sample_rate, config.channels).unwrap();

    let mut engine_block = AudioBlock::new(config.channels, config.block_frames).unwrap();
    let mut strip_block = AudioBlock::new(config.channels, config.block_frames).unwrap();
    let mut master_block = AudioBlock::new(config.channels, config.block_frames).unwrap();
    let mut start_sample = 0_u64;
    let device_peak = Arc::new(AtomicU32::new(0));
    let engine_peak = Arc::new(AtomicU32::new(0));
    let meter_peak = Arc::new(AtomicU32::new(0));
    let limiter_db = Arc::new(AtomicU32::new(0));
    let callbacks = Arc::new(AtomicU32::new(0));
    let errors = Arc::new(AtomicU32::new(0));
    let device_tap = Arc::clone(&device_peak);
    let engine_tap = Arc::clone(&engine_peak);
    let meter_tap = Arc::clone(&meter_peak);
    let limiter_tap = Arc::clone(&limiter_db);
    let callback_tap = Arc::clone(&callbacks);
    let error_tap = Arc::clone(&errors);
    let rate = config.sample_rate;
    let frames = config.block_frames;
    let channels = config.channels;

    let stream = match CpalDevice::open_default(config, move |device_block| {
        callback_tap.fetch_add(1, Ordering::Relaxed);
        if session.render(&mut engine_block).is_err() {
            error_tap.fetch_add(1, Ordering::Relaxed);
            device_block.clear();
            return;
        }
        let raw_peak = (0..engine_block.channels())
            .map(|channel| {
                engine_block
                    .channel(channel)
                    .iter()
                    .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
            })
            .fold(0.0_f32, f32::max);
        engine_tap.fetch_max(raw_peak.to_bits(), Ordering::Relaxed);
        let context = BlockContext::new(rate, frames, start_sample);
        start_sample = start_sample.saturating_add(frames as u64);
        if strip
            .process(&context, Inputs::direct(&[&engine_block]), &mut strip_block)
            .is_err()
        {
            error_tap.fetch_add(1, Ordering::Relaxed);
            device_block.clear();
            return;
        }
        if master
            .render(&context, &[&strip_block], &mut master_block)
            .is_err()
        {
            error_tap.fetch_add(1, Ordering::Relaxed);
            device_block.clear();
            return;
        }
        let reading = match meter.measure(&master_block) {
            Ok(reading) => reading,
            Err(_) => {
                error_tap.fetch_add(1, Ordering::Relaxed);
                device_block.clear();
                return;
            }
        };
        let peak = reading.peak[..channels].iter().copied().fold(0.0, f32::max);
        meter_tap.fetch_max(peak.to_bits(), Ordering::Relaxed);
        let peak = (0..master_block.channels())
            .map(|channel| {
                master_block
                    .channel(channel)
                    .iter()
                    .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
            })
            .fold(0.0_f32, f32::max);
        device_tap.fetch_max(peak.to_bits(), Ordering::Relaxed);
        limiter_tap.fetch_max(
            master.limiter_gain_reduction_db().to_bits(),
            Ordering::Relaxed,
        );
        let _ = device_block.copy_from(&master_block);
    }) {
        Ok(stream) => stream,
        Err(error) => {
            eprintln!("skipping the real-device test: {error}");
            return;
        }
    };

    handle.play();
    thread::sleep(Duration::from_millis(1_200));
    drop(stream);

    let output_peak = f32::from_bits(device_peak.load(Ordering::Relaxed));
    let raw_peak = f32::from_bits(engine_peak.load(Ordering::Relaxed));
    let measured_peak = f32::from_bits(meter_peak.load(Ordering::Relaxed));
    let reduction = f32::from_bits(limiter_db.load(Ordering::Relaxed));
    println!(
        "callbacks {}, errors {}, engine peak {raw_peak:.4}, device peak {output_peak:.4}, meter peak {measured_peak:.4}, limiter {reduction:.1} dB",
        callbacks.load(Ordering::Relaxed),
        errors.load(Ordering::Relaxed)
    );
    assert!(
        output_peak > 0.01,
        "the device callback received silence: peak {output_peak}"
    );
    assert!(
        measured_peak > 0.01,
        "the master meter saw silence: peak {measured_peak}"
    );
    assert!(output_peak <= 1.0, "the limiter let {output_peak} through");
}
