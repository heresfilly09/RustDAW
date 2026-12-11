//! Block processing through a plugin chain.
//!
//! The reference has one plugin base for every hosted format:
//! `TBaseAudioPlugin` (1960 B, 119 slots). `TVST3Plugin` (2432 B, 119 slots,
//! unit `VST3Plug`) overrides 55 slots, `TVSTPlugin` (2528 B, 121 slots, unit
//! `VSTPlug`) overrides 51, and `TCLAPPlugin` (2504 B, 119 slots, unit
//! `CLAPPlug`) overrides 32. The host therefore drives every format through one
//! call shape, and the format classes only replace parts of it.
//!
//! VST3 audio crosses the boundary as `IComponent` (14 slots) plus
//! `IAudioPluginStream` (5 slots, unit `AudioPlugIntf`); the generic stream is
//! `TGenericPluginStream` (24 B, 5 slots). See `07-plugin-host.md` section 2.
//!
//! `Vst3Instance` in `vst3.rs` is the real path: it loads a module and drives
//! `IComponent` and `IAudioProcessor`. The trait impl below joins it to the
//! chain, so a loaded module and a safe test stage look the same to the host.

use std::path::Path;

use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError, Instrument, NoteEvent, NoteEventKind};

use crate::vst3::{Vst3Instance, Vst3MidiNote};
use crate::PluginError;

/// Timing and transport for one block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProcessContext {
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Frames in the block.
    pub frames: usize,
    /// Global sample of frame zero.
    pub start_sample: u64,
    /// True while the transport runs.
    pub playing: bool,
    /// Tempo in beats per minute.
    pub tempo: f64,
}

impl ProcessContext {
    /// Build a playing context at the default tempo of 120 BPM.
    pub fn new(sample_rate: u32, frames: usize, start_sample: u64) -> Self {
        Self {
            sample_rate,
            frames,
            start_sample,
            playing: true,
            tempo: 120.0,
        }
    }

    /// End sample, exclusive.
    pub const fn end_sample(&self) -> u64 {
        self.start_sample + self.frames as u64
    }
}

/// One hosted plugin that processes planar blocks.
pub trait PluginProcessor {
    /// Fill `output` from `input`. Both blocks have the chain shape.
    fn process(
        &mut self,
        context: &ProcessContext,
        input: &AudioBlock,
        output: &mut AudioBlock,
    ) -> Result<(), PluginError>;

    /// Processing delay in samples.
    fn latency(&self) -> u32 {
        0
    }

    /// Samples that can follow the last input.
    fn tail(&self) -> u32 {
        0
    }

    /// Drop held samples, for example on a transport jump.
    fn reset(&mut self) {}

    /// Save the plugin state. The default plugin has no state.
    fn save_state(&mut self) -> Result<Vec<u8>, PluginError> {
        Ok(Vec::new())
    }

    /// Load the plugin state. The default accepts only an empty chunk.
    fn load_state(&mut self, bytes: &[u8]) -> Result<(), PluginError> {
        if bytes.is_empty() {
            Ok(())
        } else {
            Err(PluginError::BadState("plugin has no state".into()))
        }
    }
}

impl Processor for Vst3Instance {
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
        let context = ProcessContext {
            sample_rate: context.sample_rate,
            frames: context.frames,
            start_sample: context.start_sample,
            playing: true,
            tempo: 120.0,
        };
        self.process_block(&context, &inputs[0], output)
            .map_err(|error| EngineError::Processor(error.to_string()))
    }

    fn latency(&self) -> u32 {
        self.latency_samples()
    }

    fn name(&self) -> &str {
        "vst3"
    }
}

impl PluginProcessor for Vst3Instance {
    fn process(
        &mut self,
        context: &ProcessContext,
        input: &AudioBlock,
        output: &mut AudioBlock,
    ) -> Result<(), PluginError> {
        self.process_block(context, input, output)
    }

    fn latency(&self) -> u32 {
        self.latency_samples()
    }

    fn tail(&self) -> u32 {
        self.tail_samples()
    }

    fn save_state(&mut self) -> Result<Vec<u8>, PluginError> {
        self.save_plugin_state()
    }

    fn load_state(&mut self, bytes: &[u8]) -> Result<(), PluginError> {
        self.load_plugin_state(bytes)
    }
}

/// A VST3 instrument driven by the engine note path.
///
/// The plugin receives note events at their block offsets and writes into a
/// fixed output block. The engine adds that block to the channel output, so a
/// VST3 instrument sits behind the same mixer and transport as a built-in.
pub struct Vst3Instrument {
    plugin: Vst3Instance,
    input: AudioBlock,
    wet: AudioBlock,
    notes: [Vst3MidiNote; MAX_INSTRUMENT_EVENTS],
    note_count: usize,
    sample_rate: u32,
}

const MAX_INSTRUMENT_EVENTS: usize = 256;

impl Vst3Instrument {
    /// Load a VST3 instrument for one block shape.
    pub fn load(
        path: &Path,
        sample_rate: u32,
        max_frames: usize,
        channels: usize,
    ) -> Result<Self, PluginError> {
        let plugin = Vst3Instance::load_with(path, f64::from(sample_rate), max_frames)?;
        if plugin.channels() != channels {
            return Err(PluginError::ShapeMismatch {
                expected_channels: channels,
                expected_frames: max_frames,
                actual_channels: plugin.channels(),
                actual_frames: max_frames,
            });
        }
        Ok(Self {
            input: AudioBlock::new(channels, max_frames)
                .map_err(|error| PluginError::Block(error.to_string()))?,
            wet: AudioBlock::new(channels, max_frames)
                .map_err(|error| PluginError::Block(error.to_string()))?,
            plugin,
            notes: [Vst3MidiNote::default(); MAX_INSTRUMENT_EVENTS],
            note_count: 0,
            sample_rate,
        })
    }

    /// The loaded plugin.
    pub const fn plugin(&self) -> &Vst3Instance {
        &self.plugin
    }

    /// The loaded plugin, for state or parameter changes.
    pub fn plugin_mut(&mut self) -> &mut Vst3Instance {
        &mut self.plugin
    }
}

impl Instrument for Vst3Instrument {
    fn note(&mut self, event: &NoteEvent, offset: usize) {
        if self.note_count == MAX_INSTRUMENT_EVENTS || event.key >= 128 {
            return;
        }
        let note_id = if event.note_id == 0 {
            -1
        } else {
            i32::try_from(event.note_id).unwrap_or(-1)
        };
        self.notes[self.note_count] = Vst3MidiNote {
            offset: offset.min(i32::MAX as usize) as i32,
            channel: 0,
            pitch: i16::from(event.key),
            velocity: f32::from(event.velocity) / 127.0,
            on: event.kind == NoteEventKind::On,
            note_id,
        };
        self.note_count += 1;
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
        self.input.clear();
        self.wet.clear();
        let context = ProcessContext::new(self.sample_rate, self.wet.frames(), 0);
        self.plugin
            .process_block_with_midi(
                &context,
                &self.input,
                &mut self.wet,
                &self.notes[..self.note_count],
            )
            .map_err(|error| EngineError::Processor(error.to_string()))?;
        self.note_count = 0;
        output.add_from(&self.wet)
    }

    fn latency(&self) -> u32 {
        self.plugin.latency_samples()
    }

    fn reset(&mut self) {
        self.note_count = 0;
        self.input.clear();
        self.wet.clear();
    }
}

/// A serial chain of plugins with one scratch block per stage.
pub struct Chain {
    processors: Vec<Box<dyn PluginProcessor>>,
    stages: Vec<AudioBlock>,
    bypass: Vec<bool>,
    channels: usize,
    frames: usize,
    active: bool,
}

impl Chain {
    /// Build an empty chain with one fixed block shape.
    pub fn new(channels: usize, frames: usize) -> Result<Self, PluginError> {
        let first = AudioBlock::new(channels, frames)
            .map_err(|error| PluginError::InvalidKind(error.to_string()))?;
        Ok(Self {
            processors: Vec::new(),
            stages: vec![first],
            bypass: Vec::new(),
            channels,
            frames,
            active: true,
        })
    }

    /// Block shape.
    pub const fn shape(&self) -> (usize, usize) {
        (self.channels, self.frames)
    }

    /// Number of plugins.
    pub fn len(&self) -> usize {
        self.processors.len()
    }

    /// True when the chain passes audio through.
    pub fn is_empty(&self) -> bool {
        self.processors.is_empty()
    }

    /// Append one plugin. It gets its own scratch block.
    pub fn add<P>(&mut self, processor: P) -> Result<usize, PluginError>
    where
        P: PluginProcessor + 'static,
    {
        let block = AudioBlock::new(self.channels, self.frames)
            .map_err(|error| PluginError::InvalidKind(error.to_string()))?;
        self.stages.push(block);
        self.bypass.push(false);
        self.processors.push(Box::new(processor));
        Ok(self.processors.len() - 1)
    }

    /// Bypass one plugin, or clear its bypass.
    pub fn set_bypass(&mut self, index: usize, bypass: bool) -> Result<(), PluginError> {
        let slot = self
            .bypass
            .get_mut(index)
            .ok_or(PluginError::InvalidStage(index))?;
        *slot = bypass;
        Ok(())
    }

    /// True when one plugin is bypassed.
    pub fn is_bypassed(&self, index: usize) -> Result<bool, PluginError> {
        self.bypass
            .get(index)
            .copied()
            .ok_or(PluginError::InvalidStage(index))
    }

    /// Enable or disable the chain. A disabled chain refuses to process.
    pub fn set_active(&mut self, active: bool) {
        self.active = active;
    }

    /// True when the chain processes audio.
    pub const fn is_active(&self) -> bool {
        self.active
    }

    /// Process one block. An empty chain copies the input.
    pub fn process(
        &mut self,
        context: &ProcessContext,
        input: &AudioBlock,
        output: &mut AudioBlock,
    ) -> Result<(), PluginError> {
        if !self.active {
            return Err(PluginError::NotActive);
        }
        if context.frames != self.frames {
            return Err(PluginError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: input.channels(),
                actual_frames: context.frames,
            });
        }
        check_shape(self.channels, self.frames, input)?;
        check_shape(self.channels, self.frames, output)?;

        let Self {
            processors,
            stages,
            bypass,
            ..
        } = self;
        stages[0].copy_from(input)?;
        for index in 0..processors.len() {
            let (left, right) = stages.split_at_mut(index + 1);
            let source = &left[index];
            let target = &mut right[0];
            if bypass[index] {
                target.copy_from(source)?;
            } else {
                processors[index].process(context, source, target)?;
            }
        }
        output.copy_from(stages.last().expect("a chain has one stage"))?;
        Ok(())
    }

    /// Total chain latency in samples.
    pub fn latency(&self) -> u32 {
        self.processors.iter().fold(0u32, |sum, processor| {
            sum.saturating_add(processor.latency())
        })
    }

    /// Total tail in samples.
    pub fn tail(&self) -> u32 {
        self.processors
            .iter()
            .fold(0u32, |sum, processor| sum.saturating_add(processor.tail()))
    }

    /// Reset every plugin.
    pub fn reset(&mut self) {
        for processor in &mut self.processors {
            processor.reset();
        }
    }
}

fn check_shape(channels: usize, frames: usize, block: &AudioBlock) -> Result<(), PluginError> {
    if block.channels() == channels && block.frames() == frames {
        return Ok(());
    }
    Err(PluginError::ShapeMismatch {
        expected_channels: channels,
        expected_frames: frames,
        actual_channels: block.channels(),
        actual_frames: block.frames(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(start_sample: u64) -> ProcessContext {
        ProcessContext::new(48_000, 8, start_sample)
    }

    fn block(value: f32) -> AudioBlock {
        AudioBlock::filled(1, 8, value).unwrap()
    }

    struct Add(f32);

    impl PluginProcessor for Add {
        fn process(
            &mut self,
            _context: &ProcessContext,
            input: &AudioBlock,
            output: &mut AudioBlock,
        ) -> Result<(), PluginError> {
            output.copy_from(input)?;
            for sample in output.data_mut() {
                *sample += self.0;
            }
            Ok(())
        }
    }

    struct Multiply(f32);

    impl PluginProcessor for Multiply {
        fn process(
            &mut self,
            _context: &ProcessContext,
            input: &AudioBlock,
            output: &mut AudioBlock,
        ) -> Result<(), PluginError> {
            output.copy_from(input)?;
            output.scale(self.0);
            Ok(())
        }

        fn latency(&self) -> u32 {
            3
        }

        fn tail(&self) -> u32 {
            9
        }
    }

    /// Writes the block start sample into every frame.
    struct Stamp;

    impl PluginProcessor for Stamp {
        fn process(
            &mut self,
            context: &ProcessContext,
            _input: &AudioBlock,
            output: &mut AudioBlock,
        ) -> Result<(), PluginError> {
            output.fill(context.start_sample as f32);
            Ok(())
        }
    }

    /// Adds one per call and resets to zero.
    struct Counter(f32);

    impl PluginProcessor for Counter {
        fn process(
            &mut self,
            _context: &ProcessContext,
            _input: &AudioBlock,
            output: &mut AudioBlock,
        ) -> Result<(), PluginError> {
            self.0 += 1.0;
            output.fill(self.0);
            Ok(())
        }

        fn reset(&mut self) {
            self.0 = 0.0;
        }
    }

    #[test]
    fn chain_runs_in_order() {
        let mut chain = Chain::new(1, 8).unwrap();
        chain.add(Add(1.0)).unwrap();
        chain.add(Multiply(2.0)).unwrap();
        let mut output = AudioBlock::new(1, 8).unwrap();
        chain
            .process(&context(0), &block(0.5), &mut output)
            .unwrap();
        assert_eq!(output.channel(0), &[3.0; 8]);
        assert_eq!(chain.len(), 2);
        assert_eq!(chain.latency(), 3);
        assert_eq!(chain.tail(), 9);
    }

    #[test]
    fn empty_chain_passes_the_input_through() {
        let mut chain = Chain::new(1, 8).unwrap();
        assert!(chain.is_empty());
        let mut output = AudioBlock::new(1, 8).unwrap();
        chain
            .process(&context(0), &block(0.25), &mut output)
            .unwrap();
        assert_eq!(output.channel(0), &[0.25; 8]);
    }

    #[test]
    fn bypass_skips_one_stage_and_checks_the_index() {
        let mut chain = Chain::new(1, 8).unwrap();
        chain.add(Add(1.0)).unwrap();
        chain.add(Multiply(2.0)).unwrap();
        chain.set_bypass(1, true).unwrap();
        assert!(chain.is_bypassed(1).unwrap());
        let mut output = AudioBlock::new(1, 8).unwrap();
        chain
            .process(&context(0), &block(0.5), &mut output)
            .unwrap();
        assert_eq!(output.channel(0), &[1.5; 8]);
        assert_eq!(chain.set_bypass(2, true), Err(PluginError::InvalidStage(2)));
        assert_eq!(chain.is_bypassed(2), Err(PluginError::InvalidStage(2)));
    }

    #[test]
    fn chain_checks_the_block_shape() {
        let mut chain = Chain::new(1, 8).unwrap();
        let mut output = AudioBlock::new(2, 8).unwrap();
        assert!(matches!(
            chain.process(&context(0), &block(0.0), &mut output),
            Err(PluginError::ShapeMismatch {
                actual_channels: 2,
                ..
            })
        ));
        let mut short = AudioBlock::new(1, 8).unwrap();
        let wrong_context = ProcessContext::new(48_000, 4, 0);
        assert!(matches!(
            chain.process(&wrong_context, &block(0.0), &mut short),
            Err(PluginError::ShapeMismatch {
                actual_frames: 4,
                ..
            })
        ));
    }

    #[test]
    fn the_context_reaches_every_plugin() {
        let mut chain = Chain::new(1, 8).unwrap();
        chain.add(Stamp).unwrap();
        let mut output = AudioBlock::new(1, 8).unwrap();
        chain
            .process(&context(320), &block(0.0), &mut output)
            .unwrap();
        assert_eq!(output.channel(0), &[320.0; 8]);
    }

    #[test]
    fn an_inactive_chain_refuses_to_process() {
        let mut chain = Chain::new(1, 8).unwrap();
        chain.set_active(false);
        assert!(!chain.is_active());
        let mut output = AudioBlock::new(1, 8).unwrap();
        assert_eq!(
            chain.process(&context(0), &block(0.0), &mut output),
            Err(PluginError::NotActive)
        );
        chain.set_active(true);
        chain
            .process(&context(0), &block(0.0), &mut output)
            .unwrap();
    }

    #[test]
    fn reset_clears_held_state() {
        let mut chain = Chain::new(1, 8).unwrap();
        chain.add(Counter(0.0)).unwrap();
        let mut output = AudioBlock::new(1, 8).unwrap();
        chain
            .process(&context(0), &block(0.0), &mut output)
            .unwrap();
        chain
            .process(&context(8), &block(0.0), &mut output)
            .unwrap();
        assert_eq!(output.channel(0), &[2.0; 8]);
        chain.reset();
        chain
            .process(&context(16), &block(0.0), &mut output)
            .unwrap();
        assert_eq!(output.channel(0), &[1.0; 8]);
    }
}
