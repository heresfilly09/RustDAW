//! Play a built-in instrument through Surge XT Effects to a real output.
//!
//! The effect is a hosted VST3 in the channel insert chain. The test taps the
//! final CPAL buffer and fails on silence or a processing error.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rustdaw_engine::graph::{BlockContext, Constant, Inputs, Processor};
use rustdaw_engine::{AudioBlock, CpalDevice, Engine, Lane, LaneSet, SineInstrument};
use rustdaw_mixer::{ChannelStrip, InsertChain, InsertEffect, InsertedInstrument, MasterBus};
use rustdaw_plugins::Vst3Instance;
use rustdaw_project::PlaybackSession;
use rustdaw_sequencer::note::Note;
use rustdaw_sequencer::pattern::{Arrangement, Clip, PatternBank};
use rustdaw_sequencer::tempo::TempoMap;
use rustdaw_sequencer::BAR_TICKS;

fn surge_effects() -> std::path::PathBuf {
    std::path::PathBuf::from(
        r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
    )
}

#[cfg(windows)]
#[test]
fn synth_through_surge_xt_effect_reaches_the_device() {
    let path = surge_effects();
    assert!(
        path.is_dir(),
        "Surge XT Effects is not installed at {}",
        path.display()
    );
    let config = match CpalDevice::default_config() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("skipping the real-device test: {error}");
            return;
        }
    };
    assert_eq!(config.channels, 2, "the Surge effect test needs stereo");

    let mut lanes = LaneSet::new(config.channels, config.block_frames).unwrap();
    let mut lane = Lane::new("silent", config.channels, config.block_frames).unwrap();
    lane.add(Constant::new(0.0)).unwrap();
    lanes.add(lane).unwrap();
    let mut engine = Engine::new(config, lanes, 1).unwrap();

    let effect =
        Vst3Instance::load_with(&path, f64::from(config.sample_rate), config.block_frames).unwrap();
    let mut chain = InsertChain::new("channel 0", config.channels, config.block_frames).unwrap();
    chain.add(InsertEffect::external(effect)).unwrap();
    let mut sine = SineInstrument::new(config.sample_rate).unwrap();
    sine.set_gain(0.5);
    engine
        .set_channel_instrument(
            0,
            InsertedInstrument::new(config.sample_rate, sine, chain).unwrap(),
        )
        .unwrap();

    let mut bank = PatternBank::new();
    let id = bank.create("vst3 effect", 1).unwrap();
    bank.get_mut(id)
        .unwrap()
        .notes
        .add(Note::new(69, 0, BAR_TICKS).unwrap())
        .unwrap();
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
    let mut engine_block = AudioBlock::new(config.channels, config.block_frames).unwrap();
    let mut strip_block = AudioBlock::new(config.channels, config.block_frames).unwrap();
    let mut master_block = AudioBlock::new(config.channels, config.block_frames).unwrap();
    let device_peak = Arc::new(AtomicU32::new(0));
    let errors = Arc::new(AtomicU32::new(0));
    let callbacks = Arc::new(AtomicU32::new(0));
    let device_tap = Arc::clone(&device_peak);
    let error_tap = Arc::clone(&errors);
    let callback_tap = Arc::clone(&callbacks);
    let rate = config.sample_rate;
    let frames = config.block_frames;
    let mut start_sample = 0_u64;

    let stream = CpalDevice::open_default(config, move |device_block| {
        callback_tap.fetch_add(1, Ordering::Relaxed);
        if session.render(&mut engine_block).is_err()
            || strip
                .process(
                    &BlockContext::new(rate, frames, start_sample),
                    Inputs::direct(&[&engine_block]),
                    &mut strip_block,
                )
                .is_err()
            || master
                .render(
                    &BlockContext::new(rate, frames, start_sample),
                    &[&strip_block],
                    &mut master_block,
                )
                .is_err()
            || device_block.copy_from(&master_block).is_err()
        {
            error_tap.fetch_add(1, Ordering::Relaxed);
            device_block.clear();
            return;
        }
        start_sample = start_sample.saturating_add(frames as u64);
        let peak = device_block
            .channel(0)
            .iter()
            .chain(device_block.channel(1).iter())
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
        device_tap.fetch_max(peak.to_bits(), Ordering::Relaxed);
    })
    .expect("open the default output device");

    handle.play();
    thread::sleep(Duration::from_millis(1_200));
    drop(stream);

    let peak = f32::from_bits(device_peak.load(Ordering::Relaxed));
    let error_count = errors.load(Ordering::Relaxed);
    let callback_count = callbacks.load(Ordering::Relaxed);
    println!("callbacks {callback_count}, errors {error_count}, device peak {peak:.4}");
    assert!(callback_count > 0);
    assert_eq!(error_count, 0);
    assert!(
        peak > 0.01,
        "the VST3 effect chain reached the device silent: {peak}"
    );
}
