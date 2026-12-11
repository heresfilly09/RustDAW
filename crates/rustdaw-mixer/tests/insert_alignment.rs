//! A channel insert chain takes part in the engine PDC.
//!
//! Channel 0 runs a limiter with 96 samples of lookahead. Channel 1 has no
//! insert. Both instruments write an impulse on frame zero. The engine must
//! delay the bare channel by 96 samples, so the two impulses land together.

use rustdaw_effects::Limiter;
use rustdaw_engine::graph::Constant;
use rustdaw_engine::{
    AudioBlock, DeviceConfig, Engine, EngineError, Instrument, Lane, LaneSet, NoteEvent,
};
use rustdaw_mixer::{InsertChain, InsertEffect, InsertedInstrument};

const RATE: u32 = 48_000;
const FRAMES: usize = 512;

struct Impulse;

impl Instrument for Impulse {
    fn note(&mut self, _event: &NoteEvent, _offset: usize) {}

    fn render(&mut self, output: &mut AudioBlock) -> Result<(), EngineError> {
        for channel in 0..output.channels() {
            output.channel_mut(channel)[0] += 1.0;
        }
        Ok(())
    }
}

fn first_nonzero(samples: &[f32]) -> Option<usize> {
    samples.iter().position(|sample| *sample != 0.0)
}

fn engine() -> Engine {
    let mut lanes = LaneSet::new(2, FRAMES).unwrap();
    let mut silent = Lane::new("silent", 2, FRAMES).unwrap();
    silent.add(Constant::new(0.0)).unwrap();
    lanes.add(silent).unwrap();
    Engine::new(DeviceConfig::new(RATE, 2, FRAMES).unwrap(), lanes, 1).unwrap()
}

#[test]
fn limiter_latency_is_compensated_against_a_bare_channel() {
    let mut chain = InsertChain::new("channel 0", 2, FRAMES).unwrap();
    chain
        .add(InsertEffect::limiter(Limiter::new(RATE).unwrap()))
        .unwrap();
    assert_eq!(chain.latency(), 96);

    let wrapped = InsertedInstrument::new(RATE, Impulse, chain).unwrap();
    assert_eq!(wrapped.latency(), 96);

    let mut engine = engine();
    engine.set_channel_instrument(0, wrapped).unwrap();
    engine.set_channel_instrument(1, Impulse).unwrap();
    let mut block = AudioBlock::new(2, FRAMES).unwrap();
    engine
        .render_block_into(
            &rustdaw_engine::graph::BlockContext::new(RATE, FRAMES, 0),
            &mut block,
        )
        .unwrap();

    assert_eq!(first_nonzero(block.channel(0)), Some(96));
    assert_eq!(first_nonzero(block.channel(1)), Some(96));
    assert!(block.channel(0)[96] > 0.9);
    assert!(block.channel(1)[96] > 0.9);
}
