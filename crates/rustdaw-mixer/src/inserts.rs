//! Per-channel insert effect slots.
//!
//! The reference mixer strip owns the insert rack: the strip form holds the
//! slot controls and the delay, reverb and EQ units sit in `DSP_*` units. This
//! module keeps that slot order in safe Rust. An [`InsertChain`] is a
//! [`Processor`], so a channel chain runs inside a lane or a graph. An
//! [`InsertedInstrument`] puts the chain after one channel instrument, which
//! is the playback path for clips: note, instrument, inserts, output.
//!
//! Every slot holds one of the eight built-in effects from `rustdaw-effects`.
//! A slot can be bypassed. The chain reports the latency of the slots that are
//! enabled, so the lane PDC can align it. Set the bypass state before routing
//! starts, because `Engine` latches the input latencies at the first render.
//!
//! See `docs/re-notes/09-built-in-effects.md` section 13.

use rustdaw_effects::{
    Chorus, Compressor, ConvolutionReverb, Delay, Distortion, Flanger, Limiter, ParametricEq,
    Phaser, Reverb,
};
use std::any::Any;

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError, Instrument};

/// Insert slots that one chain holds (FL Studio mixer inserts have 10 slots).
pub const MAX_INSERTS: usize = 10;

/// A processor from another crate that can be recovered by type, so the host
/// can read parameters and state from a loaded VST3.
pub trait HostedProcessor: Processor {
    /// The processor as `Any`, for a checked downcast.
    fn as_any(&self) -> &dyn Any;
    /// The processor as `Any`, for a checked mutable downcast.
    fn as_any_mut(&mut self) -> &mut dyn Any;
}

impl<T: Processor + 'static> HostedProcessor for T {
    fn as_any(&self) -> &dyn Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn Any {
        self
    }
}

/// One built-in effect in an insert slot.
pub enum InsertEffect {
    /// Three-band strip EQ.
    Eq(Box<ParametricEq>),
    /// Feed-forward compressor.
    Compressor(Box<Compressor>),
    /// Algorithmic reverb.
    Reverb(Box<Reverb>),
    /// Stereo delay.
    Delay(Box<Delay>),
    /// Lookahead limiter.
    Limiter(Box<Limiter>),
    /// Chorus.
    Chorus(Box<Chorus>),
    /// Flanger.
    Flanger(Box<Flanger>),
    /// Phaser.
    Phaser(Box<Phaser>),
    /// Distortion or saturation.
    Distortion(Box<Distortion>),
    /// Partitioned convolution reverb.
    Convolution(Box<ConvolutionReverb>),
    /// A processor supplied by another crate, such as a hosted VST3.
    External(Box<dyn HostedProcessor>),
}

impl InsertEffect {
    /// Wrap a strip EQ.
    pub fn eq(effect: ParametricEq) -> Self {
        Self::Eq(Box::new(effect))
    }

    /// Wrap a compressor.
    pub fn compressor(effect: Compressor) -> Self {
        Self::Compressor(Box::new(effect))
    }

    /// Wrap an algorithmic reverb.
    pub fn reverb(effect: Reverb) -> Self {
        Self::Reverb(Box::new(effect))
    }

    /// Wrap a delay.
    pub fn delay(effect: Delay) -> Self {
        Self::Delay(Box::new(effect))
    }

    /// Wrap a limiter.
    pub fn limiter(effect: Limiter) -> Self {
        Self::Limiter(Box::new(effect))
    }

    /// Wrap a chorus.
    pub fn chorus(effect: Chorus) -> Self {
        Self::Chorus(Box::new(effect))
    }

    /// Wrap a flanger.
    pub fn flanger(effect: Flanger) -> Self {
        Self::Flanger(Box::new(effect))
    }

    /// Wrap a phaser.
    pub fn phaser(effect: Phaser) -> Self {
        Self::Phaser(Box::new(effect))
    }

    /// Wrap a distortion or saturation stage.
    pub fn distortion(effect: Distortion) -> Self {
        Self::Distortion(Box::new(effect))
    }

    /// Wrap a convolution reverb.
    pub fn convolution(effect: ConvolutionReverb) -> Self {
        Self::Convolution(Box::new(effect))
    }

    /// Wrap a processor from another crate, such as a hosted VST3.
    pub fn external(processor: impl Processor + 'static) -> Self {
        Self::External(Box::new(processor))
    }

    /// Recover a hosted processor by type, for parameter and state access.
    pub fn external_mut<T: Processor + 'static>(&mut self) -> Option<&mut T> {
        match self {
            Self::External(processor) => processor.as_any_mut().downcast_mut::<T>(),
            _ => None,
        }
    }

    /// Read a hosted processor by type, for parameter and state access.
    pub fn external_ref<T: Processor + 'static>(&self) -> Option<&T> {
        match self {
            Self::External(processor) => processor.as_any().downcast_ref::<T>(),
            _ => None,
        }
    }

    /// Clear delay, reverb and filter state without removing the effect.
    pub fn reset(&mut self) {
        match self {
            Self::Eq(effect) => effect.reset(),
            Self::Compressor(effect) => effect.reset(),
            Self::Reverb(effect) => effect.reset(),
            Self::Delay(effect) => effect.reset(),
            Self::Limiter(effect) => effect.reset(),
            Self::Chorus(effect) => effect.reset(),
            Self::Flanger(effect) => effect.reset(),
            Self::Phaser(effect) => effect.reset(),
            Self::Distortion(effect) => effect.reset(),
            Self::Convolution(effect) => effect.reset(),
            Self::External(_) => {}
        }
    }

    /// Short effect kind.
    pub fn kind(&self) -> &str {
        match self {
            Self::Eq(_) => "eq",
            Self::Compressor(_) => "compressor",
            Self::Reverb(_) => "reverb",
            Self::Delay(_) => "delay",
            Self::Limiter(_) => "limiter",
            Self::Chorus(_) => "chorus",
            Self::Flanger(_) => "flanger",
            Self::Phaser(_) => "phaser",
            Self::Distortion(_) => "distortion",
            Self::Convolution(_) => "convolution-reverb",
            Self::External(processor) => processor.name(),
        }
    }
}

impl Processor for InsertEffect {
    fn process(
        &mut self,
        context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        match self {
            Self::Eq(effect) => effect.process(context, inputs, output),
            Self::Compressor(effect) => effect.process(context, inputs, output),
            Self::Reverb(effect) => effect.process(context, inputs, output),
            Self::Delay(effect) => effect.process(context, inputs, output),
            Self::Limiter(effect) => effect.process(context, inputs, output),
            Self::Chorus(effect) => effect.process(context, inputs, output),
            Self::Flanger(effect) => effect.process(context, inputs, output),
            Self::Phaser(effect) => effect.process(context, inputs, output),
            Self::Distortion(effect) => effect.process(context, inputs, output),
            Self::Convolution(effect) => effect.process(context, inputs, output),
            Self::External(processor) => processor.process(context, inputs, output),
        }
    }

    fn latency(&self) -> u32 {
        match self {
            Self::Eq(effect) => effect.latency(),
            Self::Compressor(effect) => effect.latency(),
            Self::Reverb(effect) => effect.latency(),
            Self::Delay(effect) => effect.latency(),
            Self::Limiter(effect) => effect.latency(),
            Self::Chorus(effect) => effect.latency(),
            Self::Flanger(effect) => effect.latency(),
            Self::Phaser(effect) => effect.latency(),
            Self::Distortion(effect) => effect.latency(),
            Self::Convolution(effect) => effect.latency(),
            Self::External(processor) => processor.latency(),
        }
    }

    fn name(&self) -> &str {
        self.kind()
    }
}

/// One insert slot: one effect and its bypass state.
pub struct InsertSlot {
    effect: InsertEffect,
    enabled: bool,
}

impl InsertSlot {
    /// Wrap an effect in an enabled slot.
    pub const fn new(effect: InsertEffect) -> Self {
        Self {
            effect,
            enabled: true,
        }
    }

    /// True when the slot processes audio.
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Bypass or re-enable the slot.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// The effect in this slot.
    pub const fn effect(&self) -> &InsertEffect {
        &self.effect
    }

    /// The effect in this slot, for parameter changes.
    pub fn effect_mut(&mut self) -> &mut InsertEffect {
        &mut self.effect
    }

    /// Delay this slot adds when it is enabled.
    pub fn latency(&self) -> u32 {
        if self.enabled {
            self.effect.latency()
        } else {
            0
        }
    }
}

/// An insert-chain error. It names the rejected slot or the engine failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InsertError {
    /// The chain already holds [`MAX_INSERTS`] slots.
    InsertLimit {
        /// Largest accepted slot count.
        limit: usize,
    },
    /// A slot index is outside the chain.
    InvalidSlot(usize),
    /// A block or instrument call failed.
    Block(EngineError),
}

impl core::fmt::Display for InsertError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InsertLimit { limit } => write!(f, "insert chain is full: limit {limit}"),
            Self::InvalidSlot(index) => write!(f, "invalid insert slot {index}"),
            Self::Block(error) => write!(f, "insert chain block error: {error}"),
        }
    }
}

impl std::error::Error for InsertError {}

impl From<EngineError> for InsertError {
    fn from(error: EngineError) -> Self {
        Self::Block(error)
    }
}

/// One channel insert chain, in slot order.
///
/// The chain has one input and one output. It copies the input once, runs each
/// enabled slot in order and reuses two fixed blocks, so the render path does
/// not allocate.
pub struct InsertChain {
    name: String,
    channels: usize,
    frames: usize,
    slots: Vec<InsertSlot>,
    stage: AudioBlock,
    scratch: AudioBlock,
}

impl InsertChain {
    /// Build an empty chain for a fixed block shape.
    pub fn new(
        name: impl Into<String>,
        channels: usize,
        frames: usize,
    ) -> Result<Self, InsertError> {
        Ok(Self {
            name: name.into(),
            channels,
            frames,
            slots: Vec::new(),
            stage: AudioBlock::new(channels, frames)?,
            scratch: AudioBlock::new(channels, frames)?,
        })
    }

    /// Chain name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Clear every effect tail. A stop calls this before playback resumes.
    pub fn reset(&mut self) {
        for slot in &mut self.slots {
            slot.effect.reset();
        }
    }

    /// Block shape.
    pub const fn shape(&self) -> (usize, usize) {
        (self.channels, self.frames)
    }

    /// Channel count.
    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// Frame count.
    pub const fn frames(&self) -> usize {
        self.frames
    }

    /// Number of slots.
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    /// True when the chain has no slot.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// The slots in signal order.
    pub fn slots(&self) -> &[InsertSlot] {
        &self.slots
    }

    /// One slot.
    pub fn slot(&self, index: usize) -> Option<&InsertSlot> {
        self.slots.get(index)
    }

    /// One slot, for parameter changes.
    pub fn slot_mut(&mut self, index: usize) -> Option<&mut InsertSlot> {
        self.slots.get_mut(index)
    }

    /// Append a slot. The new slot keeps the returned index.
    pub fn add(&mut self, effect: InsertEffect) -> Result<usize, InsertError> {
        self.insert(self.slots.len(), effect)
    }

    /// Insert a slot at `index`, shifting later slots up. An index past the
    /// end appends the slot.
    pub fn insert(&mut self, index: usize, effect: InsertEffect) -> Result<usize, InsertError> {
        if self.slots.len() == MAX_INSERTS {
            return Err(InsertError::InsertLimit { limit: MAX_INSERTS });
        }
        let index = index.min(self.slots.len());
        self.slots.insert(index, InsertSlot::new(effect));
        Ok(index)
    }

    /// Remove one slot and shift the later slots down. The render path reads
    /// the new chain on the next block.
    pub fn remove(&mut self, index: usize) -> Option<InsertSlot> {
        if index >= self.slots.len() {
            return None;
        }
        Some(self.slots.remove(index))
    }

    /// Bypass or re-enable one slot.
    pub fn set_enabled(&mut self, index: usize, enabled: bool) -> Result<(), InsertError> {
        let slot = self
            .slots
            .get_mut(index)
            .ok_or(InsertError::InvalidSlot(index))?;
        slot.set_enabled(enabled);
        Ok(())
    }

    /// Total delay of the enabled slots, in samples.
    pub fn latency(&self) -> u32 {
        self.slots
            .iter()
            .fold(0u32, |sum, slot| sum.saturating_add(slot.latency()))
    }
}

impl Processor for InsertChain {
    fn process(
        &mut self,
        context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        if inputs.len() != 1 {
            return Err(EngineError::InputCount {
                expected: 1,
                actual: inputs.len(),
            });
        }
        let input = &inputs[0];
        if input.channels() != self.channels || input.frames() != self.frames {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: input.channels(),
                actual_frames: input.frames(),
            });
        }
        let Self {
            slots,
            stage,
            scratch,
            ..
        } = self;
        stage.copy_from(input)?;
        for slot in slots.iter_mut().filter(|slot| slot.is_enabled()) {
            scratch.clear();
            let source = [&*stage];
            slot.effect
                .process(context, Inputs::direct(&source), scratch)?;
            core::mem::swap(stage, scratch);
        }
        output.copy_from(&*stage)
    }

    fn latency(&self) -> u32 {
        InsertChain::latency(self)
    }

    fn name(&self) -> &str {
        &self.name
    }
}

/// One channel instrument followed by its insert chain.
///
/// The engine sends notes to the inner instrument. Its dry block then runs
/// through [`InsertChain`] before it is added to the output, so a clip that
/// plays this instrument is processed by every enabled insert.
pub struct InsertedInstrument {
    chain: InsertChain,
    inner: Box<dyn Instrument>,
    sample_rate: u32,
    dry: AudioBlock,
    wet: AudioBlock,
}

impl InsertedInstrument {
    /// Wrap an instrument and a chain that share one block shape.
    pub fn new(
        sample_rate: u32,
        instrument: impl Instrument + 'static,
        chain: InsertChain,
    ) -> Result<Self, InsertError> {
        let (channels, frames) = chain.shape();
        Ok(Self {
            dry: AudioBlock::new(channels, frames)?,
            wet: AudioBlock::new(channels, frames)?,
            chain,
            inner: Box::new(instrument),
            sample_rate,
        })
    }

    /// The insert chain.
    pub const fn chain(&self) -> &InsertChain {
        &self.chain
    }

    /// The insert chain, for parameter changes.
    pub fn chain_mut(&mut self) -> &mut InsertChain {
        &mut self.chain
    }

    /// Delay the insert chain adds, in samples.
    pub fn latency(&self) -> u32 {
        self.chain.latency()
    }
}

impl Instrument for InsertedInstrument {
    fn reset(&mut self) {
        self.inner.reset();
        self.chain.reset();
    }

    fn note(&mut self, event: &rustdaw_engine::NoteEvent, offset: usize) {
        self.inner.note(event, offset);
    }

    fn latency(&self) -> u32 {
        self.chain.latency()
    }

    fn render(&mut self, output: &mut AudioBlock) -> Result<(), EngineError> {
        if output.channels() != self.wet.channels() || output.frames() != self.wet.frames() {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.wet.channels(),
                expected_frames: self.wet.frames(),
                actual_channels: output.channels(),
                actual_frames: output.frames(),
            });
        }
        self.dry.clear();
        self.inner.render(&mut self.dry)?;
        let context = BlockContext::new(self.sample_rate, self.dry.frames(), 0);
        let source = [&self.dry];
        self.wet.clear();
        self.chain
            .process(&context, Inputs::direct(&source), &mut self.wet)?;
        output.add_from(&self.wet)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustdaw_engine::graph::Constant;

    const RATE: u32 = 48_000;

    fn chain() -> InsertChain {
        InsertChain::new("channel 0", 1, 64).unwrap()
    }

    fn all_eight() -> InsertChain {
        let mut chain = chain();
        chain
            .add(InsertEffect::eq(ParametricEq::new(RATE).unwrap()))
            .unwrap();
        chain
            .add(InsertEffect::compressor(Compressor::new(RATE).unwrap()))
            .unwrap();
        chain
            .add(InsertEffect::reverb(Reverb::new(RATE).unwrap()))
            .unwrap();
        chain
            .add(InsertEffect::delay(Delay::new(RATE).unwrap()))
            .unwrap();
        chain
            .add(InsertEffect::limiter(Limiter::new(RATE).unwrap()))
            .unwrap();
        chain
            .add(InsertEffect::chorus(Chorus::new(RATE).unwrap()))
            .unwrap();
        chain
            .add(InsertEffect::distortion(Distortion::new(RATE).unwrap()))
            .unwrap();
        chain
            .add(InsertEffect::convolution(
                ConvolutionReverb::new(RATE).unwrap(),
            ))
            .unwrap();
        chain
    }

    #[test]
    fn insert_shifts_later_slots() {
        let mut chain = chain();
        chain
            .add(InsertEffect::eq(ParametricEq::new(RATE).unwrap()))
            .unwrap();
        chain
            .add(InsertEffect::compressor(Compressor::new(RATE).unwrap()))
            .unwrap();
        assert_eq!(
            chain
                .insert(1, InsertEffect::limiter(Limiter::new(RATE).unwrap()))
                .unwrap(),
            1
        );
        let kinds: Vec<&str> = chain
            .slots()
            .iter()
            .map(|slot| slot.effect().kind())
            .collect();
        assert_eq!(kinds, ["eq", "limiter", "compressor"]);
    }

    #[test]
    fn all_eight_effects_run_in_slot_order() {
        let mut chain = all_eight();
        assert_eq!(chain.len(), 8);
        let sum: u32 = chain.slots().iter().map(|slot| slot.latency()).sum();
        assert_eq!(chain.latency(), sum);
        assert!(chain.latency() >= 1_024);
        let kinds: Vec<&str> = chain
            .slots()
            .iter()
            .map(|slot| slot.effect().kind())
            .collect();
        assert_eq!(
            kinds,
            [
                "eq",
                "compressor",
                "reverb",
                "delay",
                "limiter",
                "chorus",
                "distortion",
                "convolution-reverb"
            ]
        );
        // FL mixer inserts hold 10 slots: fill the two spare slots, then refuse an 11th.
        chain
            .add(InsertEffect::eq(ParametricEq::new(RATE).unwrap()))
            .unwrap();
        chain
            .add(InsertEffect::eq(ParametricEq::new(RATE).unwrap()))
            .unwrap();
        assert_eq!(chain.len(), MAX_INSERTS);
        assert_eq!(
            chain.add(InsertEffect::eq(ParametricEq::new(RATE).unwrap())),
            Err(InsertError::InsertLimit { limit: MAX_INSERTS })
        );

        let mut source = rustdaw_engine::Lane::new("source", 1, 64).unwrap();
        source.add(Constant::new(0.5)).unwrap();
        let context = BlockContext::new(RATE, 64, 0);
        let mut input = AudioBlock::new(1, 64).unwrap();
        let mut output = AudioBlock::new(1, 64).unwrap();
        for _ in 0..100 {
            source.render(&context, &mut input).unwrap();
            chain
                .process(&context, Inputs::direct(&[&input]), &mut output)
                .unwrap();
            assert!(output.channel(0).iter().all(|sample| sample.is_finite()));
        }
    }

    #[test]
    fn a_bypassed_slot_passes_the_input_through() {
        let mut chain = chain();
        let index = chain
            .add(InsertEffect::limiter(Limiter::new(RATE).unwrap()))
            .unwrap();
        assert_eq!(chain.latency(), 96);
        chain.set_enabled(index, false).unwrap();
        assert_eq!(chain.latency(), 0);

        let input = AudioBlock::filled(1, 64, 0.25).unwrap();
        let mut output = AudioBlock::new(1, 64).unwrap();
        chain
            .process(
                &BlockContext::new(RATE, 64, 0),
                Inputs::direct(&[&input]),
                &mut output,
            )
            .unwrap();
        assert_eq!(output, input);
        assert_eq!(
            chain.set_enabled(MAX_INSERTS, false),
            Err(InsertError::InvalidSlot(MAX_INSERTS))
        );
    }

    #[test]
    fn an_empty_chain_needs_one_input_and_the_right_shape() {
        let mut chain = chain();
        let input = AudioBlock::filled(1, 64, 0.25).unwrap();
        let mut output = AudioBlock::new(1, 64).unwrap();
        chain
            .process(
                &BlockContext::new(RATE, 64, 0),
                Inputs::direct(&[&input]),
                &mut output,
            )
            .unwrap();
        assert_eq!(output, input);
        assert!(matches!(
            chain.process(
                &BlockContext::new(RATE, 64, 0),
                Inputs::empty(),
                &mut output
            ),
            Err(EngineError::InputCount {
                expected: 1,
                actual: 0
            })
        ));
        let stereo = AudioBlock::new(2, 64).unwrap();
        assert!(matches!(
            chain.process(
                &BlockContext::new(RATE, 64, 0),
                Inputs::direct(&[&stereo]),
                &mut output
            ),
            Err(EngineError::ShapeMismatch { .. })
        ));
    }
}
