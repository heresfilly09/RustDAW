//! A real-time block graph with backward-only edges.
//!
//! The builder accepts an input only when that node already exists, so the
//! insertion order is a topological order and a cycle cannot form. Each node
//! writes one planar block; a node reads the blocks of earlier nodes.
//!
//! Reference anchors: `TAudioRenderer` (80 bytes, one virtual slot at 0x2A3750)
//! stores the sample-rate timing constants; `TAddRenderedChannelData` (56 bytes,
//! unit `Mixer.Rendering`) consumes a rendered channel and adds it to a target.
//! See `06-core-engine.md` section 2.

use crate::buffer::AudioBlock;
use crate::EngineError;

/// Timing and position for one block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockContext {
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Frames in the block.
    pub frames: usize,
    /// Global sample of frame zero.
    pub start_sample: u64,
}

impl BlockContext {
    /// Build a context.
    pub const fn new(sample_rate: u32, frames: usize, start_sample: u64) -> Self {
        Self {
            sample_rate,
            frames,
            start_sample,
        }
    }

    /// End sample, exclusive.
    pub const fn end_sample(&self) -> u64 {
        self.start_sample + self.frames as u64
    }
}

/// A non-allocating view of a node's input blocks.
///
/// A graph node stores input indices, so the view reads the earlier output
/// blocks directly. A lane passes a direct one-element slice. Neither form
/// collects references into a `Vec` on the block path.
#[derive(Clone, Copy)]
pub struct Inputs<'a> {
    kind: InputKind<'a>,
}

#[derive(Clone, Copy)]
enum InputKind<'a> {
    Direct(&'a [&'a AudioBlock]),
    Indices {
        indices: &'a [usize],
        blocks: &'a [AudioBlock],
    },
}

impl<'a> Inputs<'a> {
    /// View graph inputs by node index.
    pub const fn graph(indices: &'a [usize], blocks: &'a [AudioBlock]) -> Self {
        Self {
            kind: InputKind::Indices { indices, blocks },
        }
    }

    /// View direct input blocks.
    pub const fn direct(blocks: &'a [&'a AudioBlock]) -> Self {
        Self {
            kind: InputKind::Direct(blocks),
        }
    }

    /// An empty input view.
    pub const fn empty() -> Self {
        Self {
            kind: InputKind::Direct(&[]),
        }
    }

    /// Number of inputs.
    pub const fn len(&self) -> usize {
        match self.kind {
            InputKind::Direct(blocks) => blocks.len(),
            InputKind::Indices { indices, .. } => indices.len(),
        }
    }

    /// True when the node has no inputs.
    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// One input block, or `None` outside the input count.
    pub fn get(&self, index: usize) -> Option<&'a AudioBlock> {
        match self.kind {
            InputKind::Direct(blocks) => blocks.get(index).copied(),
            InputKind::Indices { indices, blocks } => {
                indices.get(index).and_then(|&input| blocks.get(input))
            }
        }
    }

    /// Iterate over the input blocks.
    pub fn iter(&self) -> InputsIter<'a> {
        InputsIter {
            inputs: *self,
            index: 0,
        }
    }
}

impl core::ops::Index<usize> for Inputs<'_> {
    type Output = AudioBlock;

    fn index(&self, index: usize) -> &Self::Output {
        self.get(index).expect("input index is in range")
    }
}

/// Iterator over an `Inputs` view.
pub struct InputsIter<'a> {
    inputs: Inputs<'a>,
    index: usize,
}

impl<'a> Iterator for InputsIter<'a> {
    type Item = &'a AudioBlock;

    fn next(&mut self) -> Option<Self::Item> {
        let input = self.inputs.get(self.index)?;
        self.index += 1;
        Some(input)
    }
}

/// One node in a block graph.
pub trait Processor: Send {
    /// Fill `output` from `inputs`.
    fn process(
        &mut self,
        context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError>;

    /// Processing delay in samples. The default is zero.
    fn latency(&self) -> u32 {
        0
    }

    /// Short diagnostic name.
    fn name(&self) -> &str {
        "processor"
    }
}

/// A source that writes one constant to every sample.
#[derive(Clone, Copy, Debug)]
pub struct Constant {
    /// Value written to every channel and frame.
    pub value: f32,
}

impl Constant {
    /// Build a constant source.
    pub const fn new(value: f32) -> Self {
        Self { value }
    }
}

impl Processor for Constant {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        if !inputs.is_empty() {
            return Err(EngineError::InputCount {
                expected: 0,
                actual: inputs.len(),
            });
        }
        output.fill(self.value);
        Ok(())
    }

    fn name(&self) -> &str {
        "constant"
    }
}

/// A one-input gain stage.
#[derive(Clone, Copy, Debug)]
pub struct Gain {
    /// Linear gain.
    pub gain: f32,
}

impl Gain {
    /// Build a gain stage.
    pub const fn new(gain: f32) -> Self {
        Self { gain }
    }
}

impl Processor for Gain {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        if inputs.len() != 1 {
            return Err(EngineError::InputCount {
                expected: 1,
                actual: inputs.len(),
            });
        }
        output.copy_from(&inputs[0])?;
        output.scale(self.gain);
        Ok(())
    }

    fn name(&self) -> &str {
        "gain"
    }
}

/// A processor that sums every input.
#[derive(Clone, Copy, Debug, Default)]
pub struct Sum;

impl Processor for Sum {
    fn process(
        &mut self,
        _context: &BlockContext,
        inputs: Inputs<'_>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        output.clear();
        for input in inputs.iter() {
            output.add_from(input)?;
        }
        Ok(())
    }

    fn name(&self) -> &str {
        "sum"
    }
}

struct Node {
    name: String,
    inputs: Vec<usize>,
    processor: Box<dyn Processor>,
}

/// Builder that checks input order at insertion time.
pub struct GraphBuilder {
    channels: usize,
    frames: usize,
    nodes: Vec<Node>,
}

impl GraphBuilder {
    /// Start an empty graph with one fixed block shape.
    pub fn new(channels: usize, frames: usize) -> Result<Self, EngineError> {
        AudioBlock::new(channels, frames)?;
        Ok(Self {
            channels,
            frames,
            nodes: Vec::new(),
        })
    }

    /// Add a node. Every input must be an earlier node index.
    pub fn add<P>(
        &mut self,
        name: impl Into<String>,
        inputs: impl Into<Vec<usize>>,
        processor: P,
    ) -> Result<usize, EngineError>
    where
        P: Processor + 'static,
    {
        let inputs = inputs.into();
        let index = self.nodes.len();
        for &input in &inputs {
            if input >= index {
                return Err(EngineError::UnknownInput { node: index, input });
            }
        }
        self.nodes.push(Node {
            name: name.into(),
            inputs,
            processor: Box::new(processor),
        });
        Ok(index)
    }

    /// Finish the graph.
    pub fn build(self) -> Result<AudioGraph, EngineError> {
        if self.nodes.is_empty() {
            return Err(EngineError::EmptyGraph);
        }
        let outputs = (0..self.nodes.len())
            .map(|_| AudioBlock::new(self.channels, self.frames))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(AudioGraph {
            nodes: self.nodes,
            outputs,
            channels: self.channels,
            frames: self.frames,
        })
    }
}

/// A compiled graph with one output block per node.
pub struct AudioGraph {
    nodes: Vec<Node>,
    outputs: Vec<AudioBlock>,
    channels: usize,
    frames: usize,
}

impl AudioGraph {
    /// Block shape.
    pub const fn shape(&self) -> (usize, usize) {
        (self.channels, self.frames)
    }

    /// Node count.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Node name.
    pub fn node_name(&self, index: usize) -> Option<&str> {
        self.nodes.get(index).map(|node| node.name.as_str())
    }

    /// Process every node in order and copy the last node to `output`.
    pub fn process(
        &mut self,
        context: &BlockContext,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        if context.frames != self.frames {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: output.channels(),
                actual_frames: context.frames,
            });
        }
        if output.channels() != self.channels || output.frames() != self.frames {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: output.channels(),
                actual_frames: output.frames(),
            });
        }

        let Self { nodes, outputs, .. } = self;
        for (index, node) in nodes.iter_mut().enumerate() {
            let (left, right) = outputs.split_at_mut(index);
            let target = &mut right[0];
            target.clear();
            node.processor
                .process(context, Inputs::graph(&node.inputs, left), target)?;
        }
        output.copy_from(outputs.last().expect("a built graph has a node"))?;
        Ok(())
    }

    /// Longest path latency through the graph, in samples.
    pub fn latency(&self) -> u32 {
        let mut latency = vec![0u32; self.nodes.len()];
        for (index, node) in self.nodes.iter().enumerate() {
            let input = node
                .inputs
                .iter()
                .map(|&input| latency[input])
                .max()
                .unwrap_or(0);
            latency[index] = input.saturating_add(node.processor.latency());
        }
        latency.into_iter().max().unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(frames: usize) -> BlockContext {
        BlockContext::new(48_000, frames, 0)
    }

    #[test]
    fn graph_runs_source_gain_and_sum() {
        let mut builder = GraphBuilder::new(2, 4).unwrap();
        let a = builder.add("a", Vec::new(), Constant::new(1.0)).unwrap();
        let b = builder.add("b", Vec::new(), Constant::new(0.5)).unwrap();
        let gain = builder.add("gain", vec![a], Gain::new(0.25)).unwrap();
        let sum = builder.add("sum", vec![gain, b], Sum).unwrap();
        let mut graph = builder.build().unwrap();
        assert_eq!(graph.node_count(), 4);
        assert_eq!(graph.node_name(sum), Some("sum"));

        let mut out = AudioBlock::new(2, 4).unwrap();
        graph.process(&ctx(4), &mut out).unwrap();
        assert_eq!(out.channel(0), &[0.75; 4]);
        assert_eq!(out.channel(1), &[0.75; 4]);
    }

    #[test]
    fn graph_rejects_unknown_input() {
        let mut builder = GraphBuilder::new(1, 4).unwrap();
        assert_eq!(
            builder.add("bad", vec![1], Constant::new(0.0)),
            Err(EngineError::UnknownInput { node: 0, input: 1 })
        );
    }

    #[test]
    fn graph_rejects_empty_and_bad_shape() {
        let builder = GraphBuilder::new(1, 4).unwrap();
        assert_eq!(builder.build().err(), Some(EngineError::EmptyGraph));

        let mut builder = GraphBuilder::new(2, 4).unwrap();
        builder.add("a", Vec::new(), Constant::new(1.0)).unwrap();
        let mut graph = builder.build().unwrap();
        let mut wrong = AudioBlock::new(1, 4).unwrap();
        assert!(matches!(
            graph.process(&ctx(4), &mut wrong),
            Err(EngineError::ShapeMismatch { .. })
        ));
    }

    #[test]
    fn latency_is_the_longest_path() {
        struct Delayed;
        impl Processor for Delayed {
            fn process(
                &mut self,
                _context: &BlockContext,
                inputs: Inputs<'_>,
                output: &mut AudioBlock,
            ) -> Result<(), EngineError> {
                if inputs.len() != 1 {
                    return Err(EngineError::InputCount {
                        expected: 1,
                        actual: inputs.len(),
                    });
                }
                output.copy_from(&inputs[0])
            }

            fn latency(&self) -> u32 {
                10
            }
        }

        let mut builder = GraphBuilder::new(1, 4).unwrap();
        let source = builder
            .add("source", Vec::new(), Constant::new(0.0))
            .unwrap();
        let short = builder.add("short", vec![source], Delayed).unwrap();
        builder.add("long", vec![short], Delayed).unwrap();
        let graph = builder.build().unwrap();
        assert_eq!(graph.latency(), 20);
    }
}
