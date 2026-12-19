//! Patcher visual signal routing graph.
//!
//! The Patcher is a directed acyclic graph of audio nodes. Each node has a
//! canvas position for drag-and-drop editing, an enable flag and one parameter
//! set. Connections carry a linear gain. A topological sort gives the process
//! order, fan-out copies the source block along each connection and fan-in sums
//! the weighted inputs. Every `Output` node sums into the final block.
//!
//! The model is serde-friendly and can be saved and loaded as a
//! [`PatcherDocument`].

use serde::{Deserialize, Serialize};

use rustdaw_effects::{Delay, Distortion, EqBand, Limiter, LimiterParams, ParametricEq, Reverb};
use rustdaw_engine::graph::{BlockContext, Inputs, Processor};
use rustdaw_engine::{AudioBlock, EngineError};

use crate::StockError;

/// Most channels a Patcher block supports.
pub const MAX_CHANNELS: usize = 8;

/// Largest block the Patcher accepts, in frames.
pub const MAX_BLOCK_FRAMES: usize = 16_384;

/// Node kind in a Patcher graph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NodeKind {
    /// External audio enters here.
    Input,
    /// Final audio leaves here. Every Output node sums into the result.
    Output,
    /// Linear gain from `gain_db`.
    Gain,
    /// Three-band EQ, with the middle band set from the parameters.
    Eq,
    /// Algorithmic reverb.
    Reverb,
    /// Stereo delay.
    Delay,
    /// Saturation stage.
    Distortion,
    /// Lookahead brickwall limiter.
    Limiter,
    /// Low-pass state-variable filter.
    Filter,
    /// Sums all incoming connections.
    Merge,
}

impl NodeKind {
    /// Default display name.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Input => "Input",
            Self::Output => "Output",
            Self::Gain => "Gain",
            Self::Eq => "EQ",
            Self::Reverb => "Reverb",
            Self::Delay => "Delay",
            Self::Distortion => "Distortion",
            Self::Limiter => "Limiter",
            Self::Filter => "Filter",
            Self::Merge => "Merge",
        }
    }
}

/// Parameters shared by every node kind. Unused fields stay at their defaults.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeParams {
    /// Gain in dB, `-60..=24`.
    pub gain_db: f32,
    /// Filter, EQ or tone frequency in Hz, `20..=20000`.
    pub frequency: f32,
    /// Filter resonance or EQ width, `0.1..=20`.
    pub resonance: f32,
    /// Dry/wet mix, `0..=1`.
    pub mix: f32,
    /// Distortion drive in dB, `0..=60`.
    pub drive_db: f32,
    /// Delay time in milliseconds, `0..=2000`.
    pub time_ms: f32,
    /// Delay feedback, `0..=0.95`.
    pub feedback: f32,
    /// Delay damping, `0..=1`.
    pub damping: f32,
    /// Limiter threshold in dB, `-30..=0`.
    pub threshold_db: f32,
    /// Limiter ceiling in dB, `-30..=0` and not above the threshold.
    pub ceiling_db: f32,
    /// Limiter release in milliseconds, `1..=1000`.
    pub release_ms: f32,
    /// Reverb decay, `0..=1`.
    pub decay: f32,
}

impl Default for NodeParams {
    fn default() -> Self {
        Self {
            gain_db: 0.0,
            frequency: 1_000.0,
            resonance: 1.0,
            mix: 0.3,
            drive_db: 12.0,
            time_ms: 250.0,
            feedback: 0.4,
            damping: 0.3,
            threshold_db: 0.0,
            ceiling_db: -0.2,
            release_ms: 80.0,
            decay: 0.5,
        }
    }
}

impl NodeParams {
    /// Check every range.
    pub fn validate(&self) -> Result<(), StockError> {
        check("gain_db", self.gain_db, -60.0, 24.0)?;
        check("frequency", self.frequency, 20.0, 20_000.0)?;
        check("resonance", self.resonance, 0.1, 20.0)?;
        check("mix", self.mix, 0.0, 1.0)?;
        check("drive_db", self.drive_db, 0.0, 60.0)?;
        check("time_ms", self.time_ms, 0.0, 2_000.0)?;
        check("feedback", self.feedback, 0.0, 0.95)?;
        check("damping", self.damping, 0.0, 1.0)?;
        check("threshold_db", self.threshold_db, -30.0, 0.0)?;
        check("ceiling_db", self.ceiling_db, -30.0, 0.0)?;
        check("release_ms", self.release_ms, 1.0, 1_000.0)?;
        check("decay", self.decay, 0.0, 1.0)?;
        if self.ceiling_db > self.threshold_db {
            return Err(StockError::InvalidValue {
                field: "ceiling_db",
                value: self.ceiling_db,
            });
        }
        Ok(())
    }
}

/// One node on the Patcher canvas.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatcherNode {
    /// Stable id, starting at 1.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// Processing kind.
    pub kind: NodeKind,
    /// Parameters for the kind.
    pub params: NodeParams,
    /// Canvas position, in pixels.
    pub position: (f32, f32),
    /// Disabled nodes pass silence.
    pub enabled: bool,
}

impl PatcherNode {
    /// Build a node with default parameters.
    pub fn new(id: u32, kind: NodeKind, name: impl Into<String>, x: f32, y: f32) -> Self {
        Self {
            id,
            name: name.into(),
            kind,
            params: NodeParams::default(),
            position: (x, y),
            enabled: true,
        }
    }
}

/// One directed connection with a linear gain.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    /// Source node id.
    pub from: u32,
    /// Destination node id.
    pub to: u32,
    /// Linear gain, `0..=4`.
    pub gain: f32,
}

/// Save format for a Patcher graph.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PatcherDocument {
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Block channel count.
    pub channels: usize,
    /// Block frame count.
    pub block_frames: usize,
    /// Canvas nodes.
    pub nodes: Vec<PatcherNode>,
    /// Directed connections.
    pub connections: Vec<Connection>,
}

/// One state-variable filter state.
#[derive(Clone, Copy, Debug, Default)]
struct SvfState {
    ic1: f32,
    ic2: f32,
}

impl SvfState {
    fn process(&mut self, input: f32, cutoff: f32, q: f32, sample_rate: f32) -> f32 {
        let g = (core::f32::consts::PI * cutoff / sample_rate).tan();
        let k = 1.0 / q.max(0.1);
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let a3 = g * a2;
        let v3 = input - self.ic2;
        let v1 = a1 * self.ic1 + a2 * v3;
        let v2 = self.ic2 + a2 * self.ic1 + a3 * v3;
        self.ic1 = 2.0 * v1 - self.ic1;
        self.ic2 = 2.0 * v2 - self.ic2;
        v2
    }
}

/// Low-pass filter bank with one SVF per channel.
struct FilterBank {
    cutoff: f32,
    q: f32,
    sample_rate: f32,
    states: [SvfState; MAX_CHANNELS],
}

impl FilterBank {
    fn new(cutoff: f32, q: f32, sample_rate: f32) -> Self {
        Self {
            cutoff,
            q,
            sample_rate,
            states: [SvfState::default(); MAX_CHANNELS],
        }
    }
}

/// Runtime state for one node.
enum Runtime {
    Input,
    Sum,
    Gain(f32),
    Eq(Box<ParametricEq>),
    Reverb(Box<Reverb>),
    Delay(Box<Delay>),
    Distortion(Box<Distortion>),
    Limiter(Box<Limiter>),
    Filter(Box<FilterBank>),
}

impl Runtime {
    /// Process one input block into `output`. `Sum` and `Input` copy the
    /// single prepared input.
    fn process(
        &mut self,
        context: &BlockContext,
        input: &AudioBlock,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        let sources = [input];
        let inputs = Inputs::direct(&sources);
        match self {
            Self::Input | Self::Sum => output.copy_from(input),
            Self::Gain(gain) => {
                output.copy_from(input)?;
                output.scale(*gain);
                Ok(())
            }
            Self::Eq(eq) => eq.process(context, inputs, output),
            Self::Reverb(reverb) => reverb.process(context, inputs, output),
            Self::Delay(delay) => delay.process(context, inputs, output),
            Self::Distortion(distortion) => distortion.process(context, inputs, output),
            Self::Limiter(limiter) => limiter.process(context, inputs, output),
            Self::Filter(filter) => {
                output.copy_from(input)?;
                let channels = output.channels().min(MAX_CHANNELS);
                for channel in 0..channels {
                    let state = &mut filter.states[channel];
                    for sample in output.channel_mut(channel) {
                        *sample =
                            state.process(*sample, filter.cutoff, filter.q, filter.sample_rate);
                    }
                }
                Ok(())
            }
        }
    }
}

/// A Patcher graph ready to edit and process.
pub struct Patcher {
    sample_rate: u32,
    channels: usize,
    block_frames: usize,
    nodes: Vec<PatcherNode>,
    connections: Vec<Connection>,
    next_id: u32,
    runtimes: Vec<Runtime>,
    blocks: Vec<AudioBlock>,
    scratch: AudioBlock,
    order: Vec<usize>,
    dirty: bool,
}

impl Patcher {
    /// Create an empty Patcher with fixed block geometry.
    pub fn new(sample_rate: u32, channels: usize, block_frames: usize) -> Result<Self, StockError> {
        crate::check_rate(sample_rate)?;
        if channels == 0 || channels > MAX_CHANNELS {
            return Err(StockError::InvalidIndex(channels));
        }
        if block_frames == 0 || block_frames > MAX_BLOCK_FRAMES {
            return Err(StockError::InvalidIndex(block_frames));
        }
        let scratch = AudioBlock::new(channels, block_frames)
            .map_err(|_| StockError::InvalidIndex(channels))?;
        Ok(Self {
            sample_rate,
            channels,
            block_frames,
            nodes: Vec::new(),
            connections: Vec::new(),
            next_id: 1,
            runtimes: Vec::new(),
            blocks: Vec::new(),
            scratch,
            order: Vec::new(),
            dirty: true,
        })
    }

    /// Sample rate in Hz.
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Block channels.
    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// Block frames.
    pub const fn block_frames(&self) -> usize {
        self.block_frames
    }

    /// Nodes in creation order.
    pub fn nodes(&self) -> &[PatcherNode] {
        &self.nodes
    }

    /// Connections in creation order.
    pub fn connections(&self) -> &[Connection] {
        &self.connections
    }

    /// One node by id.
    pub fn node(&self, id: u32) -> Option<&PatcherNode> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// Node count.
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// Connection count.
    pub fn connection_count(&self) -> usize {
        self.connections.len()
    }

    /// Add a node and return its new id.
    pub fn add_node(
        &mut self,
        kind: NodeKind,
        name: impl Into<String>,
        position: (f32, f32),
    ) -> Result<u32, StockError> {
        if !position.0.is_finite() || !position.1.is_finite() {
            return Err(StockError::InvalidValue {
                field: "position",
                value: position.0,
            });
        }
        let name = name.into();
        let name = if name.trim().is_empty() {
            kind.label().to_string()
        } else {
            name
        };
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        self.nodes
            .push(PatcherNode::new(id, kind, name, position.0, position.1));
        self.dirty = true;
        Ok(id)
    }

    /// Rename a node.
    pub fn rename_node(&mut self, id: u32, name: impl Into<String>) -> Result<(), StockError> {
        let name = name.into();
        if name.trim().is_empty() {
            return Err(StockError::InvalidValue {
                field: "name",
                value: 0.0,
            });
        }
        let node = self.node_mut(id)?;
        node.name = name;
        Ok(())
    }

    /// Move a node on the canvas.
    pub fn move_node(&mut self, id: u32, position: (f32, f32)) -> Result<(), StockError> {
        if !position.0.is_finite() || !position.1.is_finite() {
            return Err(StockError::InvalidValue {
                field: "position",
                value: position.0,
            });
        }
        let node = self.node_mut(id)?;
        node.position = position;
        Ok(())
    }

    /// Enable or disable a node. A disabled node outputs silence but keeps its
    /// connections.
    pub fn set_node_enabled(&mut self, id: u32, enabled: bool) -> Result<(), StockError> {
        let node = self.node_mut(id)?;
        node.enabled = enabled;
        self.dirty = true;
        Ok(())
    }

    /// Replace a node's parameters after validation.
    pub fn set_node_params(&mut self, id: u32, params: NodeParams) -> Result<(), StockError> {
        params.validate()?;
        let Some(node) = self.nodes.iter_mut().find(|node| node.id == id) else {
            return Err(StockError::InvalidIndex(id as usize));
        };
        node.params = params;
        self.dirty = true;
        Ok(())
    }

    /// Remove a node and its connections. Returns false when the id is unknown.
    pub fn remove_node(&mut self, id: u32) -> bool {
        let Some(index) = self.nodes.iter().position(|node| node.id == id) else {
            return false;
        };
        self.nodes.remove(index);
        self.connections
            .retain(|connection| connection.from != id && connection.to != id);
        self.dirty = true;
        true
    }

    /// Add a connection. A connection that closes a loop is rejected, and an
    /// existing pair updates its gain instead of duplicating.
    pub fn add_connection(&mut self, from: u32, to: u32, gain: f32) -> Result<(), StockError> {
        if self.node(from).is_none() {
            return Err(StockError::InvalidIndex(from as usize));
        }
        if self.node(to).is_none() {
            return Err(StockError::InvalidIndex(to as usize));
        }
        if from == to {
            return Err(StockError::InvalidValue {
                field: "connection",
                value: from as f32,
            });
        }
        check("connection_gain", gain, 0.0, 4.0)?;
        if self.path_exists(to, from) {
            return Err(StockError::InvalidValue {
                field: "connection",
                value: from as f32,
            });
        }
        if let Some(connection) = self
            .connections
            .iter_mut()
            .find(|connection| connection.from == from && connection.to == to)
        {
            connection.gain = gain;
        } else {
            self.connections.push(Connection { from, to, gain });
        }
        self.dirty = true;
        Ok(())
    }

    /// Remove one connection. Returns false when it does not exist.
    pub fn remove_connection(&mut self, from: u32, to: u32) -> bool {
        let before = self.connections.len();
        self.connections
            .retain(|connection| !(connection.from == from && connection.to == to));
        let removed = self.connections.len() != before;
        if removed {
            self.dirty = true;
        }
        removed
    }

    /// Gain of one connection, or `None` when the pair is not connected.
    pub fn connection_gain(&self, from: u32, to: u32) -> Option<f32> {
        self.connections
            .iter()
            .find(|connection| connection.from == from && connection.to == to)
            .map(|connection| connection.gain)
    }

    /// True when the graph has no cycle. Mutations keep this invariant, and
    /// document loading uses it as a check.
    pub fn is_acyclic(&self) -> bool {
        self.topological_indices().is_some()
    }

    /// Node ids in process order. The order is stable: ready nodes are taken
    /// in creation order.
    pub fn topological_order(&self) -> Vec<u32> {
        self.topological_indices()
            .unwrap_or_default()
            .into_iter()
            .map(|index| self.nodes[index].id)
            .collect()
    }

    /// Routing matrix: rows are source nodes and columns are destination
    /// nodes, both in node list order. A missing connection is zero.
    pub fn routing_matrix(&self) -> Vec<Vec<f32>> {
        let mut matrix = vec![vec![0.0_f32; self.nodes.len()]; self.nodes.len()];
        for connection in &self.connections {
            let from = self
                .nodes
                .iter()
                .position(|node| node.id == connection.from);
            let to = self.nodes.iter().position(|node| node.id == connection.to);
            if let (Some(from), Some(to)) = (from, to) {
                matrix[from][to] += connection.gain;
            }
        }
        matrix
    }

    /// Save the graph as a document.
    pub fn document(&self) -> PatcherDocument {
        PatcherDocument {
            sample_rate: self.sample_rate,
            channels: self.channels,
            block_frames: self.block_frames,
            nodes: self.nodes.clone(),
            connections: self.connections.clone(),
        }
    }

    /// Rebuild a Patcher from a document. Cycles, duplicate ids and invalid
    /// values are rejected.
    pub fn from_document(document: PatcherDocument) -> Result<Self, StockError> {
        let mut patcher = Self::new(
            document.sample_rate,
            document.channels,
            document.block_frames,
        )?;
        let mut ids = Vec::with_capacity(document.nodes.len());
        for node in &document.nodes {
            if node.id == 0 || ids.contains(&node.id) {
                return Err(StockError::InvalidIndex(node.id as usize));
            }
            if !node.position.0.is_finite() || !node.position.1.is_finite() {
                return Err(StockError::InvalidValue {
                    field: "position",
                    value: node.position.0,
                });
            }
            node.params.validate()?;
            ids.push(node.id);
        }
        patcher.nodes = document.nodes;
        patcher.next_id = patcher
            .nodes
            .iter()
            .map(|node| node.id)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        for connection in document.connections {
            patcher.add_connection(connection.from, connection.to, connection.gain)?;
        }
        patcher.dirty = true;
        Ok(patcher)
    }

    /// Process one block. `input` feeds every `Input` node; when it is `None`
    /// the input nodes receive silence. Every enabled `Output` node is summed
    /// into `output`.
    pub fn process(
        &mut self,
        context: &BlockContext,
        input: Option<&AudioBlock>,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        self.check_block(context, input, output)?;
        if self.dirty {
            self.rebuild();
        }
        let Self {
            nodes,
            connections,
            runtimes,
            blocks,
            scratch,
            order,
            ..
        } = self;
        for block in blocks.iter_mut() {
            block.clear();
        }
        for &index in order.iter() {
            let node = &nodes[index];
            if !node.enabled {
                continue;
            }
            let node_id = node.id;
            if node.kind == NodeKind::Input {
                if let Some(input) = input {
                    blocks[index].copy_from(input)?;
                }
                continue;
            }
            scratch.clear();
            for connection in connections.iter() {
                if connection.to != node_id {
                    continue;
                }
                let Some(source) = nodes.iter().position(|node| node.id == connection.from) else {
                    continue;
                };
                if source == index {
                    continue;
                }
                let (target, source_block) = if source < index {
                    let (left, right) = blocks.split_at_mut(index);
                    (&mut right[0], &left[source])
                } else {
                    let (left, right) = blocks.split_at_mut(source);
                    (&mut left[index], &right[0])
                };
                target.add_scaled(source_block, connection.gain)?;
            }
            scratch.copy_from(&blocks[index])?;
            blocks[index].clear();
            runtimes[index].process(context, scratch, &mut blocks[index])?;
        }
        output.clear();
        for (index, node) in nodes.iter().enumerate() {
            if node.kind == NodeKind::Output && node.enabled {
                output.add_from(&blocks[index])?;
            }
        }
        Ok(())
    }

    fn check_block(
        &self,
        context: &BlockContext,
        input: Option<&AudioBlock>,
        output: &AudioBlock,
    ) -> Result<(), EngineError> {
        let mismatch = |actual_channels: usize, actual_frames: usize| EngineError::ShapeMismatch {
            expected_channels: self.channels,
            expected_frames: self.block_frames,
            actual_channels,
            actual_frames,
        };
        if context.frames != self.block_frames {
            return Err(mismatch(self.channels, context.frames));
        }
        if output.channels() != self.channels || output.frames() != self.block_frames {
            return Err(mismatch(output.channels(), output.frames()));
        }
        if let Some(input) = input {
            if input.channels() != self.channels || input.frames() != self.block_frames {
                return Err(mismatch(input.channels(), input.frames()));
            }
        }
        Ok(())
    }

    fn node_mut(&mut self, id: u32) -> Result<&mut PatcherNode, StockError> {
        self.nodes
            .iter_mut()
            .find(|node| node.id == id)
            .ok_or(StockError::InvalidIndex(id as usize))
    }

    /// True when a directed path from `from` to `to` exists.
    fn path_exists(&self, from: u32, to: u32) -> bool {
        if from == to {
            return true;
        }
        let mut stack = vec![from];
        let mut seen = Vec::new();
        while let Some(current) = stack.pop() {
            if current == to {
                return true;
            }
            if seen.contains(&current) {
                continue;
            }
            seen.push(current);
            for connection in &self.connections {
                if connection.from == current && !seen.contains(&connection.to) {
                    stack.push(connection.to);
                }
            }
        }
        false
    }

    /// Kahn topological sort over node indices. `None` when a cycle exists.
    fn topological_indices(&self) -> Option<Vec<usize>> {
        let count = self.nodes.len();
        let mut indegree = vec![0_usize; count];
        let mut outgoing: Vec<Vec<usize>> = vec![Vec::new(); count];
        for connection in &self.connections {
            let from = self
                .nodes
                .iter()
                .position(|node| node.id == connection.from)?;
            let to = self
                .nodes
                .iter()
                .position(|node| node.id == connection.to)?;
            outgoing[from].push(to);
            indegree[to] += 1;
        }
        let mut ready: Vec<usize> = (0..count).filter(|&index| indegree[index] == 0).collect();
        let mut order = Vec::with_capacity(count);
        while let Some(index) = ready.first().copied() {
            ready.remove(0);
            order.push(index);
            for &next in &outgoing[index] {
                indegree[next] -= 1;
                if indegree[next] == 0 {
                    ready.push(next);
                }
            }
            ready.sort_unstable();
        }
        (order.len() == count).then_some(order)
    }

    /// Rebuild runtime processors, blocks and process order after an edit.
    fn rebuild(&mut self) {
        let order = self
            .topological_indices()
            .unwrap_or_else(|| (0..self.nodes.len()).collect());
        let mut runtimes = Vec::with_capacity(self.nodes.len());
        for node in &self.nodes {
            runtimes.push(self.build_runtime(node));
        }
        self.blocks = (0..self.nodes.len())
            .map(|_| AudioBlock::new(self.channels, self.block_frames))
            .collect::<Result<Vec<_>, _>>()
            .unwrap_or_default();
        self.runtimes = runtimes;
        self.order = order;
        self.dirty = false;
    }

    fn build_runtime(&self, node: &PatcherNode) -> Runtime {
        let params = &node.params;
        let rate = self.sample_rate;
        match node.kind {
            NodeKind::Input => Runtime::Input,
            NodeKind::Output | NodeKind::Merge => Runtime::Sum,
            NodeKind::Gain => Runtime::Gain(10.0_f32.powf(params.gain_db / 20.0)),
            NodeKind::Eq => {
                let mut eq = ParametricEq::new(rate).unwrap_or_else(|_| unreachable!());
                let bandwidth = (1.0 / params.resonance.sqrt()).clamp(0.1, 4.0);
                let band = EqBand {
                    frequency: params.frequency,
                    gain_db: params.gain_db,
                    bandwidth,
                };
                let _ = eq.set_band(1, band);
                Runtime::Eq(Box::new(eq))
            }
            NodeKind::Reverb => {
                let mut reverb = Reverb::new(rate).unwrap_or_else(|_| unreachable!());
                let _ = reverb.set_mix(params.mix);
                let _ = reverb.set_decay(params.decay);
                let _ = reverb.set_damping(params.damping);
                Runtime::Reverb(Box::new(reverb))
            }
            NodeKind::Delay => {
                let mut delay = Delay::new(rate).unwrap_or_else(|_| unreachable!());
                let _ = delay.set_time_ms(params.time_ms);
                let _ = delay.set_feedback(params.feedback);
                let _ = delay.set_mix(params.mix);
                let _ = delay.set_damping(params.damping);
                Runtime::Delay(Box::new(delay))
            }
            NodeKind::Distortion => {
                let mut distortion = Distortion::new(rate).unwrap_or_else(|_| unreachable!());
                let _ = distortion.set_drive_db(params.drive_db);
                let _ = distortion.set_mix(params.mix);
                Runtime::Distortion(Box::new(distortion))
            }
            NodeKind::Limiter => {
                let mut limiter = Limiter::new(rate).unwrap_or_else(|_| unreachable!());
                let limiter_params = LimiterParams {
                    threshold_db: params.threshold_db,
                    ceiling_db: params.ceiling_db,
                    release_ms: params.release_ms,
                    lookahead_ms: 2.0,
                };
                let _ = limiter.set_params(limiter_params);
                Runtime::Limiter(Box::new(limiter))
            }
            NodeKind::Filter => Runtime::Filter(Box::new(FilterBank::new(
                params.frequency,
                params.resonance,
                rate as f32,
            ))),
        }
    }
}

/// Check a finite value inside an inclusive range.
fn check(field: &'static str, value: f32, min: f32, max: f32) -> Result<(), StockError> {
    if !value.is_finite() || value < min || value > max {
        return Err(StockError::InvalidValue { field, value });
    }
    Ok(())
}

impl Default for Connection {
    fn default() -> Self {
        Self {
            from: 0,
            to: 0,
            gain: 1.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(patcher: &Patcher) -> BlockContext {
        BlockContext::new(patcher.sample_rate(), patcher.block_frames(), 0)
    }

    fn constant_block(patcher: &Patcher, value: f32) -> AudioBlock {
        AudioBlock::filled(patcher.channels(), patcher.block_frames(), value).unwrap()
    }

    fn peak(block: &AudioBlock) -> f32 {
        block
            .channel(0)
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    }

    fn rms(samples: &[f32]) -> f32 {
        (samples.iter().map(|sample| sample * sample).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn a_gain_chain_scales_the_input() {
        let mut patcher = Patcher::new(48_000, 2, 64).unwrap();
        let input = patcher.add_node(NodeKind::Input, "In", (0.0, 0.0)).unwrap();
        let gain = patcher
            .add_node(NodeKind::Gain, "Trim", (80.0, 0.0))
            .unwrap();
        let output = patcher
            .add_node(NodeKind::Output, "Out", (160.0, 0.0))
            .unwrap();
        let params = NodeParams {
            gain_db: -6.0,
            ..NodeParams::default()
        };
        patcher.set_node_params(gain, params).unwrap();
        patcher.add_connection(input, gain, 1.0).unwrap();
        patcher.add_connection(gain, output, 1.0).unwrap();
        let source = constant_block(&patcher, 1.0);
        let mut result = AudioBlock::new(2, 64).unwrap();
        patcher
            .process(&context(&patcher), Some(&source), &mut result)
            .unwrap();
        let expected = 10.0_f32.powf(-6.0 / 20.0);
        assert!((result.channel(0)[0] - expected).abs() < 1e-4);
        assert_eq!(result.channel(0), result.channel(1));
        // Without an input the graph stays silent.
        patcher
            .process(&context(&patcher), None, &mut result)
            .unwrap();
        assert_eq!(peak(&result), 0.0);
    }

    #[test]
    fn fan_out_and_fan_in_sum_with_connection_gains() {
        let mut patcher = Patcher::new(48_000, 1, 32).unwrap();
        let input = patcher.add_node(NodeKind::Input, "In", (0.0, 0.0)).unwrap();
        let half = patcher
            .add_node(NodeKind::Gain, "Half", (80.0, -40.0))
            .unwrap();
        let merge = patcher
            .add_node(NodeKind::Merge, "Mix", (160.0, 0.0))
            .unwrap();
        let output = patcher
            .add_node(NodeKind::Output, "Out", (240.0, 0.0))
            .unwrap();
        patcher
            .set_node_params(
                half,
                NodeParams {
                    gain_db: 20.0 * 0.5_f32.log10(),
                    ..NodeParams::default()
                },
            )
            .unwrap();
        patcher.add_connection(input, half, 1.0).unwrap();
        patcher.add_connection(half, merge, 1.0).unwrap();
        patcher.add_connection(input, merge, 0.25).unwrap();
        patcher.add_connection(merge, output, 1.0).unwrap();
        let source = constant_block(&patcher, 1.0);
        let mut result = AudioBlock::new(1, 32).unwrap();
        patcher
            .process(&context(&patcher), Some(&source), &mut result)
            .unwrap();
        assert!((result.channel(0)[0] - 0.75).abs() < 1e-4);
        let matrix = patcher.routing_matrix();
        let names: Vec<u32> = patcher.nodes().iter().map(|node| node.id).collect();
        let row = names.iter().position(|id| *id == input).unwrap();
        let col = names.iter().position(|id| *id == merge).unwrap();
        assert_eq!(matrix[row][col], 0.25);
    }

    #[test]
    fn cycles_and_self_connections_are_rejected() {
        let mut patcher = Patcher::new(48_000, 1, 32).unwrap();
        let a = patcher.add_node(NodeKind::Gain, "A", (0.0, 0.0)).unwrap();
        let b = patcher.add_node(NodeKind::Gain, "B", (10.0, 0.0)).unwrap();
        let c = patcher.add_node(NodeKind::Gain, "C", (20.0, 0.0)).unwrap();
        patcher.add_connection(a, b, 1.0).unwrap();
        patcher.add_connection(b, c, 1.0).unwrap();
        assert!(patcher.add_connection(a, a, 1.0).is_err());
        assert!(patcher.add_connection(c, a, 1.0).is_err());
        assert!(patcher.add_connection(c, b, 1.0).is_err());
        assert!(patcher.is_acyclic());
        assert_eq!(patcher.connection_count(), 2);
        assert_eq!(patcher.topological_order(), vec![a, b, c]);
        // Updating an existing connection changes the gain, not the count.
        patcher.add_connection(a, b, 0.5).unwrap();
        assert_eq!(patcher.connection_count(), 2);
        assert_eq!(patcher.connection_gain(a, b), Some(0.5));
    }

    #[test]
    fn disabled_nodes_remove_and_remove_node_cleans_connections() {
        let mut patcher = Patcher::new(48_000, 1, 16).unwrap();
        let input = patcher.add_node(NodeKind::Input, "In", (0.0, 0.0)).unwrap();
        let gain = patcher.add_node(NodeKind::Gain, "G", (10.0, 0.0)).unwrap();
        let output = patcher
            .add_node(NodeKind::Output, "Out", (20.0, 0.0))
            .unwrap();
        patcher.add_connection(input, gain, 1.0).unwrap();
        patcher.add_connection(gain, output, 1.0).unwrap();
        let source = constant_block(&patcher, 0.5);
        let mut result = AudioBlock::new(1, 16).unwrap();
        patcher
            .process(&context(&patcher), Some(&source), &mut result)
            .unwrap();
        assert!((result.channel(0)[0] - 0.5).abs() < 1e-6);

        patcher.set_node_enabled(gain, false).unwrap();
        patcher
            .process(&context(&patcher), Some(&source), &mut result)
            .unwrap();
        assert_eq!(peak(&result), 0.0);
        patcher.set_node_enabled(gain, true).unwrap();
        patcher
            .process(&context(&patcher), Some(&source), &mut result)
            .unwrap();
        assert!(peak(&result) > 0.4);

        assert!(patcher.remove_node(gain));
        assert!(!patcher.remove_node(gain));
        assert_eq!(patcher.connection_count(), 0);
        patcher
            .process(&context(&patcher), Some(&source), &mut result)
            .unwrap();
        assert_eq!(peak(&result), 0.0);
    }

    #[test]
    fn a_reverb_node_rings_after_the_input_stops() {
        let mut patcher = Patcher::new(48_000, 2, 512).unwrap();
        let input = patcher.add_node(NodeKind::Input, "In", (0.0, 0.0)).unwrap();
        let reverb = patcher
            .add_node(NodeKind::Reverb, "Verb", (80.0, 0.0))
            .unwrap();
        let output = patcher
            .add_node(NodeKind::Output, "Out", (160.0, 0.0))
            .unwrap();
        patcher
            .set_node_params(
                reverb,
                NodeParams {
                    mix: 1.0,
                    decay: 0.8,
                    ..NodeParams::default()
                },
            )
            .unwrap();
        patcher.add_connection(input, reverb, 1.0).unwrap();
        patcher.add_connection(reverb, output, 1.0).unwrap();
        let mut source = AudioBlock::new(2, 512).unwrap();
        source.channel_mut(0)[0] = 1.0;
        let mut result = AudioBlock::new(2, 512).unwrap();
        let context = context(&patcher);
        patcher
            .process(&context, Some(&source), &mut result)
            .unwrap();
        let first = peak(&result);
        let mut tail = 0.0_f32;
        for _ in 0..40 {
            patcher.process(&context, None, &mut result).unwrap();
            tail = tail.max(peak(&result));
        }
        assert!(first > 1e-6 || tail > 1e-6);
        assert!(tail > 1e-5, "the reverb tail was silent: {tail}");
    }

    #[test]
    fn a_filter_node_attenuates_high_frequencies() {
        let frames = 4_800;
        let mut patcher = Patcher::new(48_000, 1, frames).unwrap();
        let input = patcher.add_node(NodeKind::Input, "In", (0.0, 0.0)).unwrap();
        let filter = patcher
            .add_node(NodeKind::Filter, "LP", (80.0, 0.0))
            .unwrap();
        let output = patcher
            .add_node(NodeKind::Output, "Out", (160.0, 0.0))
            .unwrap();
        patcher
            .set_node_params(
                filter,
                NodeParams {
                    frequency: 500.0,
                    resonance: 0.707,
                    ..NodeParams::default()
                },
            )
            .unwrap();
        patcher.add_connection(input, filter, 1.0).unwrap();
        patcher.add_connection(filter, output, 1.0).unwrap();
        let context = context(&patcher);
        let mut result = AudioBlock::new(1, frames).unwrap();

        let mut low = AudioBlock::new(1, frames).unwrap();
        for (index, sample) in low.channel_mut(0).iter_mut().enumerate() {
            *sample = (core::f32::consts::TAU * 100.0 * index as f32 / 48_000.0).sin();
        }
        patcher.process(&context, Some(&low), &mut result).unwrap();
        let low_rms = rms(&result.channel(0)[1_000..]);

        let mut high = AudioBlock::new(1, frames).unwrap();
        for (index, sample) in high.channel_mut(0).iter_mut().enumerate() {
            *sample = (core::f32::consts::TAU * 8_000.0 * index as f32 / 48_000.0).sin();
        }
        patcher.process(&context, Some(&high), &mut result).unwrap();
        let high_rms = rms(&result.channel(0)[1_000..]);
        assert!(low_rms > 0.5, "low band was cut: {low_rms}");
        assert!(high_rms < 0.1, "high band passed: {high_rms}");
    }

    #[test]
    fn a_limiter_node_clamps_a_hot_signal() {
        let mut patcher = Patcher::new(48_000, 1, 256).unwrap();
        let input = patcher.add_node(NodeKind::Input, "In", (0.0, 0.0)).unwrap();
        let limiter = patcher
            .add_node(NodeKind::Limiter, "Lim", (80.0, 0.0))
            .unwrap();
        let output = patcher
            .add_node(NodeKind::Output, "Out", (160.0, 0.0))
            .unwrap();
        patcher
            .set_node_params(
                limiter,
                NodeParams {
                    threshold_db: -6.0,
                    ceiling_db: -6.0,
                    ..NodeParams::default()
                },
            )
            .unwrap();
        patcher.add_connection(input, limiter, 1.0).unwrap();
        patcher.add_connection(limiter, output, 1.0).unwrap();
        let source = constant_block(&patcher, 2.0);
        let mut result = AudioBlock::new(1, 256).unwrap();
        let context = context(&patcher);
        let mut highest = 0.0_f32;
        for _ in 0..6 {
            patcher
                .process(&context, Some(&source), &mut result)
                .unwrap();
            highest = highest.max(peak(&result));
        }
        assert!(highest <= 0.51, "limiter left {highest} above -6 dB");
        assert!(highest > 0.4, "limiter reduced too far: {highest}");
    }

    #[test]
    fn delay_and_distortion_nodes_change_the_signal() {
        let mut patcher = Patcher::new(48_000, 1, 512).unwrap();
        let input = patcher.add_node(NodeKind::Input, "In", (0.0, 0.0)).unwrap();
        let delay = patcher
            .add_node(NodeKind::Delay, "Echo", (80.0, 0.0))
            .unwrap();
        let output = patcher
            .add_node(NodeKind::Output, "Out", (160.0, 0.0))
            .unwrap();
        patcher
            .set_node_params(
                delay,
                NodeParams {
                    time_ms: 5.0,
                    feedback: 0.5,
                    mix: 0.5,
                    ..NodeParams::default()
                },
            )
            .unwrap();
        patcher.add_connection(input, delay, 1.0).unwrap();
        patcher.add_connection(delay, output, 1.0).unwrap();
        let mut source = AudioBlock::new(1, 512).unwrap();
        source.channel_mut(0)[0] = 1.0;
        let mut result = AudioBlock::new(1, 512).unwrap();
        let context = context(&patcher);
        patcher
            .process(&context, Some(&source), &mut result)
            .unwrap();
        let echo = result.channel(0)[240]; // 5 ms at 48 kHz
        assert!(echo.abs() > 0.05, "the delay echo was silent: {echo}");

        patcher.remove_node(delay);
        let dist = patcher
            .add_node(NodeKind::Distortion, "Drive", (80.0, 0.0))
            .unwrap();
        patcher
            .set_node_params(
                dist,
                NodeParams {
                    drive_db: 24.0,
                    mix: 1.0,
                    ..NodeParams::default()
                },
            )
            .unwrap();
        patcher.add_connection(input, dist, 1.0).unwrap();
        patcher.add_connection(dist, output, 1.0).unwrap();
        let mut result2 = AudioBlock::new(1, 512).unwrap();
        patcher
            .process(&context, Some(&source), &mut result2)
            .unwrap();
        assert!(peak(&result2) > 0.0);
        assert!(result2.channel(0).iter().all(|sample| sample.is_finite()));
    }

    #[test]
    fn document_round_trip_keeps_geometry_and_processes_the_same() {
        let mut patcher = Patcher::new(44_100, 2, 128).unwrap();
        let input = patcher
            .add_node(NodeKind::Input, "In", (10.0, 20.0))
            .unwrap();
        let gain = patcher
            .add_node(NodeKind::Gain, "Gain", (100.0, 20.5))
            .unwrap();
        let output = patcher
            .add_node(NodeKind::Output, "Out", (200.0, 20.0))
            .unwrap();
        patcher.move_node(input, (12.0, 22.0)).unwrap();
        patcher.rename_node(gain, "Trim").unwrap();
        patcher
            .set_node_params(
                gain,
                NodeParams {
                    gain_db: -12.0,
                    ..NodeParams::default()
                },
            )
            .unwrap();
        patcher.add_connection(input, gain, 1.0).unwrap();
        patcher.add_connection(gain, output, 1.0).unwrap();
        let document = patcher.document();
        assert_eq!(document.nodes.len(), 3);
        assert_eq!(document.nodes[0].position, (12.0, 22.0));
        assert_eq!(document.nodes[1].name, "Trim");

        let mut loaded = Patcher::from_document(document.clone()).unwrap();
        assert_eq!(loaded.document(), document);
        assert_eq!(loaded.topological_order(), vec![input, gain, output]);
        let source = AudioBlock::filled(2, 128, 1.0).unwrap();
        let mut result = AudioBlock::new(2, 128).unwrap();
        let context = BlockContext::new(44_100, 128, 0);
        loaded
            .process(&context, Some(&source), &mut result)
            .unwrap();
        assert!((result.channel(0)[0] - 0.251_189).abs() < 1e-3);
        // Adding a node after load gets a fresh id.
        let extra = loaded.add_node(NodeKind::Merge, "", (0.0, 0.0)).unwrap();
        assert_eq!(extra, 4);
        assert_eq!(loaded.node(extra).unwrap().name, "Merge");
    }

    #[test]
    fn invalid_values_ids_and_shapes_are_rejected() {
        let mut patcher = Patcher::new(48_000, 1, 32).unwrap();
        assert_eq!(
            Patcher::new(1_000, 1, 32).err(),
            Some(StockError::InvalidSampleRate(1_000))
        );
        assert_eq!(
            Patcher::new(48_000, 0, 32).err(),
            Some(StockError::InvalidIndex(0))
        );
        assert_eq!(
            Patcher::new(48_000, 1, 0).err(),
            Some(StockError::InvalidIndex(0))
        );
        let node = patcher.add_node(NodeKind::Gain, "G", (0.0, 0.0)).unwrap();
        assert!(matches!(
            patcher.add_node(NodeKind::Gain, "Bad", (f32::NAN, 0.0)),
            Err(StockError::InvalidValue {
                field: "position",
                ..
            })
        ));
        assert!(patcher
            .set_node_params(
                node,
                NodeParams {
                    gain_db: 100.0,
                    ..NodeParams::default()
                }
            )
            .is_err());
        assert!(patcher
            .set_node_params(
                99,
                NodeParams {
                    gain_db: 1.0,
                    ..NodeParams::default()
                }
            )
            .is_err());
        assert!(matches!(
            patcher.add_connection(node, 99, 1.0),
            Err(StockError::InvalidIndex(99))
        ));
        assert!(matches!(
            patcher.add_connection(node, node, 1.0),
            Err(StockError::InvalidValue {
                field: "connection",
                ..
            })
        ));
        assert!(patcher.move_node(node, (f32::INFINITY, 0.0)).is_err());
        assert!(patcher.rename_node(node, "  ").is_err());
        assert!(patcher.add_connection(node, node, 5.0).is_err());
        assert!(patcher
            .set_node_params(
                node,
                NodeParams {
                    threshold_db: -12.0,
                    ceiling_db: -3.0,
                    ..NodeParams::default()
                }
            )
            .is_err());

        let mut bad_doc = PatcherDocument {
            sample_rate: 48_000,
            channels: 1,
            block_frames: 32,
            nodes: vec![
                PatcherNode::new(1, NodeKind::Input, "in", 0.0, 0.0),
                PatcherNode::new(2, NodeKind::Output, "out", 0.0, 0.0),
            ],
            connections: vec![
                Connection {
                    from: 1,
                    to: 2,
                    gain: 1.0,
                },
                Connection {
                    from: 2,
                    to: 1,
                    gain: 1.0,
                },
            ],
        };
        assert!(Patcher::from_document(bad_doc.clone()).is_err());
        bad_doc.connections = vec![Connection {
            from: 1,
            to: 1,
            gain: 1.0,
        }];
        assert!(Patcher::from_document(bad_doc.clone()).is_err());
        bad_doc.connections.clear();
        bad_doc.nodes[1].id = 1;
        assert!(Patcher::from_document(bad_doc).is_err());

        let source = AudioBlock::new(2, 32).unwrap();
        let mut wrong = AudioBlock::new(1, 16).unwrap();
        assert!(patcher
            .process(&BlockContext::new(48_000, 16, 0), Some(&source), &mut wrong)
            .is_err());
    }

    #[test]
    fn zero_gain_connection_mutes_one_branch() {
        let mut patcher = Patcher::new(48_000, 1, 16).unwrap();
        let input = patcher.add_node(NodeKind::Input, "In", (0.0, 0.0)).unwrap();
        let output = patcher
            .add_node(NodeKind::Output, "Out", (50.0, 0.0))
            .unwrap();
        patcher.add_connection(input, output, 1.0).unwrap();
        let source = constant_block(&patcher, 1.0);
        let mut result = AudioBlock::new(1, 16).unwrap();
        patcher
            .process(&context(&patcher), Some(&source), &mut result)
            .unwrap();
        assert_eq!(result.channel(0)[0], 1.0);
        patcher.add_connection(input, output, 0.0).unwrap();
        assert_eq!(patcher.connection_gain(input, output), Some(0.0));
        patcher
            .process(&context(&patcher), Some(&source), &mut result)
            .unwrap();
        assert_eq!(result.channel(0)[0], 0.0);
        assert!(patcher.remove_connection(input, output));
        assert!(!patcher.remove_connection(input, output));
    }
}
