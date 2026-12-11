//! Play an imported WAV clip through the real output device.
//!
//! The clip is decoded and resampled by the session, placed on track 0 at tick
//! zero, and tapped at the final CPAL callback.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use rustdaw_engine::graph::Constant;
use rustdaw_engine::{AudioBlock, CpalDevice, Engine, Lane, LaneSet};
use rustdaw_project::{write_wav, PlaybackSession, RenderedAudio, WavDepth};
use rustdaw_sequencer::pattern::{Arrangement, PatternBank};
use rustdaw_sequencer::tempo::TempoMap;

#[cfg(windows)]
#[test]
fn an_imported_wav_clip_reaches_the_device() {
    let config = match CpalDevice::default_config() {
        Ok(config) => config,
        Err(error) => {
            eprintln!("skipping the real-device test: {error}");
            return;
        }
    };
    assert_eq!(config.channels, 2, "the clip test needs stereo");

    let path = std::env::temp_dir().join(format!(
        "rustdaw-live-clip-{}-{}.wav",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let frames = config.sample_rate as usize / 2;
    let audio = RenderedAudio {
        sample_rate: config.sample_rate,
        channels: 1,
        frames,
        samples: (0..frames)
            .map(|frame| {
                (std::f32::consts::TAU * 440.0 * frame as f32 / config.sample_rate as f32).sin()
                    * 0.5
            })
            .collect(),
    };
    write_wav(&path, &audio, WavDepth::Float32).unwrap();

    let mut lanes = LaneSet::new(config.channels, config.block_frames).unwrap();
    let mut lane = Lane::new("silent", config.channels, config.block_frames).unwrap();
    lane.add(Constant::new(0.0)).unwrap();
    lanes.add(lane).unwrap();
    let engine = Engine::new(config, lanes, 1).unwrap();
    let mut session = PlaybackSession::new(
        engine,
        PatternBank::new(),
        Arrangement::new(1).unwrap(),
        TempoMap::new(120.0).unwrap(),
    )
    .unwrap();
    session.add_audio_clip(0, 0, &path).unwrap();
    assert_eq!(session.timeline_audio_clips().len(), 1);
    assert_eq!(
        session.timeline_audio_clips()[0]
            .source
            .source_sample_rate(),
        config.sample_rate
    );
    let handle = session.handle();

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
    thread::sleep(Duration::from_millis(800));
    drop(stream);
    std::fs::remove_file(path).unwrap();

    let peak = f32::from_bits(device_peak.load(Ordering::Relaxed));
    let error_count = errors.load(Ordering::Relaxed);
    let callback_count = callbacks.load(Ordering::Relaxed);
    println!("callbacks {callback_count}, errors {error_count}, device peak {peak:.4}");
    assert!(callback_count > 0);
    assert_eq!(error_count, 0);
    assert!(
        peak > 0.01,
        "the audio clip reached the device silent: {peak}"
    );
}
