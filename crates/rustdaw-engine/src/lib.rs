#![forbid(unsafe_code)]
//! Safe Rust model of the Core Engine layers in `reference-engine.dll`.
//!
//! The crate keeps the reference behaviour at the layer boundaries: a CPAL
//! output device, a block graph, sample-offset scheduling, parallel render
//! lanes, a planar block pool and latency compensation. It does not call the
//! reference module. RVAs in the notes are evidence labels only.
//!
//! See `docs/re-notes/06-core-engine.md`.

pub mod buffer;
pub mod device;
pub mod engine;
pub mod graph;
pub mod instrument;
pub mod latency;
pub mod notes;
pub mod render;
pub mod schedule;

pub use buffer::{AudioBlock, BufferPool, RingBuffer};
pub use device::{CpalDevice, DeviceConfig, StreamHandle};
pub use engine::{Engine, EngineEvent, MAX_INSTRUMENT_CHANNELS};
pub use graph::{AudioGraph, GraphBuilder, Inputs, Processor};
pub use instrument::{Instrument, SineInstrument};
pub use latency::{plan_latency, DelayLine, LatencyCompensator, LatencyPlan};
pub use notes::{NoteEvent, NoteEventKind, NoteSink};
pub use render::{Lane, LaneSet};
pub use schedule::{EventQueue, SampleClock, ScheduledEvent};

use core::fmt;

/// An engine error. It names the failed layer and the invalid value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EngineError {
    /// A block or pool has no channels.
    InvalidChannels(usize),
    /// An instrument channel is outside `0..MAX_INSTRUMENT_CHANNELS`.
    InvalidInstrumentChannel(usize),
    /// A block or pool has no frames.
    InvalidFrames(usize),
    /// Two blocks must have the same shape.
    ShapeMismatch {
        /// Expected channels.
        expected_channels: usize,
        /// Expected frames.
        expected_frames: usize,
        /// Actual channels.
        actual_channels: usize,
        /// Actual frames.
        actual_frames: usize,
    },
    /// A graph node names an input that is not an earlier node.
    UnknownInput {
        /// Node index.
        node: usize,
        /// Input node index.
        input: usize,
    },
    /// A graph has no nodes.
    EmptyGraph,
    /// A processor received a different input count than it expects.
    InputCount {
        /// Expected inputs.
        expected: usize,
        /// Actual inputs.
        actual: usize,
    },
    /// A lane set has no lanes.
    NoLanes,
    /// The worker count must be at least one.
    ZeroWorkers,
    /// Lane additions are locked after PDC is enabled.
    LatencyLocked,
    /// Lane additions are locked after the worker pool starts.
    WorkersStarted,
    /// A started lane set cannot change its worker count.
    WorkerCountChanged {
        /// Worker count of the running pool.
        active: usize,
        /// Requested worker count.
        requested: usize,
    },
    /// A lane worker stopped or failed.
    Worker(String),
    /// A requested device configuration is outside the safe range.
    InvalidDeviceConfig(String),
    /// The device does not offer the requested format.
    UnsupportedConfig(String),
    /// The device or stream failed.
    Device(String),
    /// A ring buffer has no free frame.
    BufferFull,
    /// A ring buffer has no ready frame.
    BufferEmpty,
    /// A ring buffer frame has the wrong channel count.
    FrameChannels {
        /// Expected channels.
        expected: usize,
        /// Actual channels.
        actual: usize,
    },
    /// A delay line or latency plan is too large.
    InvalidDelay(u32),
    /// An event queue position is older than the read position.
    InvalidEventTime {
        /// Event sample.
        at: u64,
        /// Current sample.
        now: u64,
    },
    /// A hosted processor returned an error.
    Processor(String),
}

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidChannels(value) => write!(f, "invalid channel count: {value}"),
            Self::InvalidInstrumentChannel(channel) => {
                write!(f, "invalid instrument channel {channel}")
            }
            Self::InvalidFrames(value) => write!(f, "invalid frame count: {value}"),
            Self::ShapeMismatch {
                expected_channels,
                expected_frames,
                actual_channels,
                actual_frames,
            } => write!(
                f,
                "block shape {actual_channels}x{actual_frames} does not match {expected_channels}x{expected_frames}"
            ),
            Self::UnknownInput { node, input } => {
                write!(f, "node {node} reads unknown input {input}")
            }
            Self::EmptyGraph => f.write_str("graph has no nodes"),
            Self::InputCount { expected, actual } => {
                write!(f, "processor has {actual} inputs, expected {expected}")
            }
            Self::NoLanes => f.write_str("lane set has no lanes"),
            Self::ZeroWorkers => f.write_str("worker count must be at least one"),
            Self::LatencyLocked => f.write_str("lane set is locked by latency compensation"),
            Self::WorkersStarted => f.write_str("lane set is locked by its worker pool"),
            Self::WorkerCountChanged { active, requested } => write!(
                f,
                "worker count {requested} does not match running pool {active}"
            ),
            Self::Worker(message) => write!(f, "lane worker error: {message}"),
            Self::InvalidDeviceConfig(message) => write!(f, "invalid device config: {message}"),
            Self::UnsupportedConfig(message) => write!(f, "unsupported device config: {message}"),
            Self::Device(message) => write!(f, "audio device error: {message}"),
            Self::BufferFull => f.write_str("ring buffer is full"),
            Self::BufferEmpty => f.write_str("ring buffer is empty"),
            Self::FrameChannels { expected, actual } => {
                write!(f, "frame has {actual} channels, expected {expected}")
            }
            Self::InvalidDelay(value) => write!(f, "invalid delay: {value}"),
            Self::InvalidEventTime { at, now } => {
                write!(f, "event at sample {at} is older than {now}")
            }
            Self::Processor(message) => write!(f, "processor error: {message}"),
        }
    }
}

impl std::error::Error for EngineError {}
