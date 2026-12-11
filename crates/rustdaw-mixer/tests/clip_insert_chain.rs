//! One clip rendered through a channel insert chain.
//!
//! The clip is scheduled with the real playback scheduler. Its notes reach a
//! sine instrument on channel 0, the instrument block runs through the channel
//! insert chain, and the engine renders the result. The same clip also renders
//! without inserts, so the test shows the chain changes the audio.

use rustdaw_effects::{EqBand, Limiter, ParametricEq};
use rustdaw_engine::graph::Constant;
use rustdaw_engine::{AudioBlock, DeviceConfig, Engine, Lane, LaneSet, SineInstrument};
use rustdaw_mixer::{InsertChain, InsertEffect, InsertedInstrument};
use rustdaw_sequencer::note::Note;
use rustdaw_sequencer::pattern::{Arrangement, Clip, PatternBank};
use rustdaw_sequencer::playback::PlaybackScheduler;
use rustdaw_sequencer::tempo::TempoMap;
use rustdaw_sequencer::BAR_TICKS;

const RATE: u32 = 48_000;
const BLOCK: usize = 512;

/// One C4 note for one beat on channel 0.
fn song() -> (PatternBank, Arrangement) {
    let mut bank = PatternBank::new();
    let id = bank.create("insert", 1).unwrap();
    bank.get_mut(id)
        .unwrap()
        .notes
        .add(Note::new(69, 0, 96).unwrap())
        .unwrap();
    let mut arrangement = Arrangement::new(1).unwrap();
    arrangement
        .add_clip(Clip::new(id, 0, 0, BAR_TICKS, 0).unwrap())
        .unwrap();
    (bank, arrangement)
}

/// Render the clip with or without an EQ and limiter insert chain.
fn render(inserts: bool) -> Vec<f32> {
    let mut lanes = LaneSet::new(1, BLOCK).unwrap();
    let mut lane = Lane::new("silent", 1, BLOCK).unwrap();
    lane.add(Constant::new(0.0)).unwrap();
    lanes.add(lane).unwrap();
    let config = DeviceConfig::new(RATE, 1, BLOCK).unwrap();
    let mut engine = Engine::new(config, lanes, 1).unwrap();

    let mut sine = SineInstrument::new(RATE).unwrap();
    sine.set_gain(0.5);
    if inserts {
        let mut chain = InsertChain::new("channel 0", 1, BLOCK).unwrap();
        let mut eq = ParametricEq::new(RATE).unwrap();
        eq.set_band(
            0,
            EqBand {
                frequency: 440.0,
                gain_db: 12.0,
                bandwidth: 1.0,
            },
        )
        .unwrap();
        chain.add(InsertEffect::eq(eq)).unwrap();
        chain
            .add(InsertEffect::limiter(Limiter::new(RATE).unwrap()))
            .unwrap();
        engine
            .set_channel_instrument(0, InsertedInstrument::new(RATE, sine, chain).unwrap())
            .unwrap();
    } else {
        engine.set_channel_instrument(0, sine).unwrap();
    }

    let (bank, arrangement) = song();
    let scheduler = PlaybackScheduler::new(RATE, TempoMap::new(120.0).unwrap()).unwrap();
    scheduler
        .schedule_into(&mut engine, &bank, &arrangement, BAR_TICKS)
        .unwrap();

    let mut block = AudioBlock::new(1, BLOCK).unwrap();
    let mut samples = Vec::new();
    for _ in 0..47 {
        block.clear();
        engine.render_next(&mut block).unwrap();
        samples.extend_from_slice(block.channel(0));
    }
    samples
}

#[test]
fn a_clip_renders_through_the_channel_insert_chain() {
    let plain = render(false);
    let inserted = render(true);
    assert!(plain.iter().any(|sample| *sample != 0.0));
    assert!(inserted.iter().any(|sample| *sample != 0.0));
    assert!(inserted.iter().all(|sample| sample.is_finite()));

    let peak = |samples: &[f32]| {
        samples
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    };
    let plain_peak = peak(&plain);
    let inserted_peak = peak(&inserted);
    let ceiling = 10.0_f32.powf(-0.2 / 20.0);
    assert!(plain_peak < ceiling * 0.5, "plain peak {plain_peak}");
    assert!(
        inserted_peak > plain_peak * 2.0,
        "inserts did not change the level: {inserted_peak} against {plain_peak}"
    );
    assert!(
        inserted_peak <= ceiling + 1e-4,
        "limiter let {inserted_peak} past the {ceiling} ceiling"
    );

    let difference = plain
        .iter()
        .zip(inserted.iter())
        .map(|(dry, wet)| (dry - wet).abs())
        .fold(0.0_f32, f32::max);
    assert!(difference > 0.05, "insert chain output equals the dry path");
}
