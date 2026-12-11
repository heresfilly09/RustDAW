//! Parallel render lanes.
//!
//! A lane is an independent processor chain. Lanes render concurrently and
//! are summed in lane order, so the result does not depend on the worker that
//! ran a lane. This matches the reference split between `TMixerThread` worker
//! subclasses (`Output_DirectSound`, `Output_Asio`, `RenderDWP`) and the mix
//! target. See `06-core-engine.md` section 4.

use std::thread::{self, JoinHandle};

use crossbeam_channel::{bounded, Receiver, Sender};

use crate::buffer::AudioBlock;
use crate::graph::{BlockContext, Inputs, Processor};
use crate::latency::LatencyCompensator;
use crate::EngineError;

/// One independent processor chain.
pub struct Lane {
    name: String,
    channels: usize,
    frames: usize,
    processors: Vec<Box<dyn Processor>>,
    stages: Vec<AudioBlock>,
    gain: f32,
}

impl Lane {
    /// Create a lane with a fixed block shape.
    pub fn new(
        name: impl Into<String>,
        channels: usize,
        frames: usize,
    ) -> Result<Self, EngineError> {
        AudioBlock::new(channels, frames)?;
        Ok(Self {
            name: name.into(),
            channels,
            frames,
            processors: Vec::new(),
            stages: Vec::new(),
            gain: 1.0,
        })
    }

    /// Current lane gain.
    pub const fn gain(&self) -> f32 {
        self.gain
    }

    /// Set the lane gain applied after the chain.
    pub fn set_gain(&mut self, gain: f32) {
        self.gain = gain;
    }

    /// Lane name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Block shape.
    pub const fn shape(&self) -> (usize, usize) {
        (self.channels, self.frames)
    }

    /// Number of processors in the chain.
    pub fn len(&self) -> usize {
        self.processors.len()
    }

    /// True when the chain has no processor.
    pub fn is_empty(&self) -> bool {
        self.processors.is_empty()
    }

    /// Append a processor and its stage block.
    pub fn add<P>(&mut self, processor: P) -> Result<(), EngineError>
    where
        P: Processor + 'static,
    {
        self.stages
            .push(AudioBlock::new(self.channels, self.frames)?);
        self.processors.push(Box::new(processor));
        Ok(())
    }

    /// Render the chain into `output`.
    pub fn render(
        &mut self,
        context: &BlockContext,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        if self.processors.is_empty() {
            return Err(EngineError::EmptyGraph);
        }
        if output.channels() != self.channels || output.frames() != self.frames {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: output.channels(),
                actual_frames: output.frames(),
            });
        }
        let Self {
            processors, stages, ..
        } = self;
        for index in 0..processors.len() {
            let (before, after) = stages.split_at_mut(index);
            let target = &mut after[0];
            target.clear();
            if index == 0 {
                processors[index].process(context, Inputs::empty(), target)?;
            } else {
                let inputs = [&before[index - 1]];
                processors[index].process(context, Inputs::direct(&inputs), target)?;
            }
        }
        output.copy_from(stages.last().expect("a lane has a stage"))?;
        if self.gain != 1.0 {
            output.scale(self.gain);
        }
        Ok(())
    }

    /// Total chain latency in samples.
    pub fn latency(&self) -> u32 {
        self.processors.iter().fold(0u32, |sum, processor| {
            sum.saturating_add(processor.latency())
        })
    }
}

/// One gain change carried by a render command.
#[derive(Clone, Copy)]
struct GainChange {
    lane: usize,
    gain: f32,
}

/// One render job for a persistent lane worker.
struct RenderJob {
    context: BlockContext,
    blocks: Vec<AudioBlock>,
    gains: Vec<GainChange>,
}

/// Error for a lane worker that has stopped.
fn worker_stopped() -> EngineError {
    EngineError::Worker("lane worker stopped".to_string())
}

/// One worker reply. The blocks and gain scratch return to the main thread so
/// their capacity is reused on the next block.
struct LaneReply {
    result: Result<(), EngineError>,
    blocks: Vec<AudioBlock>,
    gains: Vec<GainChange>,
}

/// A worker thread that owns a contiguous lane chunk.
struct LaneWorker {
    commands: Option<Sender<RenderJob>>,
    replies: Option<Receiver<LaneReply>>,
    join: Option<JoinHandle<()>>,
    lane_base: usize,
    lane_count: usize,
    gains: Vec<GainChange>,
}

/// A set of independent lanes mixed into one output.
///
/// `Engine::start_routing` starts one persistent worker thread per chunk
/// before the device callback. Every block sends a render command to the same
/// threads. A direct `render` starts the pool if the caller did not prepare.
pub struct LaneSet {
    lanes: Vec<Lane>,
    outputs: Vec<AudioBlock>,
    output_chunks: Vec<Vec<AudioBlock>>,
    workers: Vec<LaneWorker>,
    worker_limit: usize,
    lane_count: usize,
    latencies: Vec<u32>,
    input_latencies: Vec<u32>,
    compensated: Vec<AudioBlock>,
    pdc: Option<LatencyCompensator>,
    channels: usize,
    frames: usize,
}

impl LaneSet {
    /// Create an empty lane set.
    pub fn new(channels: usize, frames: usize) -> Result<Self, EngineError> {
        AudioBlock::new(channels, frames)?;
        Ok(Self {
            lanes: Vec::new(),
            outputs: Vec::new(),
            output_chunks: Vec::new(),
            workers: Vec::new(),
            worker_limit: 0,
            lane_count: 0,
            latencies: Vec::new(),
            input_latencies: Vec::new(),
            compensated: Vec::new(),
            pdc: None,
            channels,
            frames,
        })
    }

    /// Block shape.
    pub const fn shape(&self) -> (usize, usize) {
        (self.channels, self.frames)
    }

    /// Number of lanes.
    pub const fn len(&self) -> usize {
        self.lane_count
    }

    /// True when no lane exists.
    pub const fn is_empty(&self) -> bool {
        self.lane_count == 0
    }

    /// Number of running worker threads. Zero before the pool starts.
    pub fn worker_count(&self) -> usize {
        self.workers.len()
    }

    /// Add a lane with the set's block shape and at least one processor.
    pub fn add(&mut self, lane: Lane) -> Result<usize, EngineError> {
        if self.pdc.is_some() {
            return Err(EngineError::LatencyLocked);
        }
        if !self.workers.is_empty() {
            return Err(EngineError::WorkersStarted);
        }
        if lane.is_empty() {
            return Err(EngineError::EmptyGraph);
        }
        if lane.shape() != (self.channels, self.frames) {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: lane.channels,
                actual_frames: lane.frames,
            });
        }
        let output = AudioBlock::new(self.channels, self.frames)?;
        let index = self.lane_count;
        self.latencies.push(lane.latency());
        self.lanes.push(lane);
        self.outputs.push(output);
        self.lane_count += 1;
        Ok(index)
    }

    /// Register one pre-rendered input, such as a channel instrument, in the
    /// same PDC and sum stage as the lanes. Call this before the PDC is built.
    pub fn add_input(&mut self, latency: u32) -> Result<usize, EngineError> {
        if self.pdc.is_some() {
            return Err(EngineError::LatencyLocked);
        }
        if !self.workers.is_empty() {
            return Err(EngineError::WorkersStarted);
        }
        if latency > 1_000_000 {
            return Err(EngineError::InvalidDelay(latency));
        }
        let index = self.input_latencies.len();
        self.input_latencies.push(latency);
        Ok(index)
    }

    /// Number of registered inputs.
    pub const fn input_count(&self) -> usize {
        self.input_latencies.len()
    }

    /// Set the post-chain gain of one lane.
    ///
    /// After the pool starts, the change waits in the owner's gain scratch and
    /// is applied at the next render. It does not send a command.
    pub fn set_gain(&mut self, lane: usize, gain: f32) -> Result<(), EngineError> {
        if lane >= self.lane_count {
            return Err(EngineError::NoLanes);
        }
        if self.workers.is_empty() {
            self.lanes[lane].set_gain(gain);
            return Ok(());
        }
        let worker = self
            .workers
            .iter_mut()
            .find(|worker| lane >= worker.lane_base && lane < worker.lane_base + worker.lane_count)
            .ok_or(EngineError::NoLanes)?;
        if let Some(change) = worker.gains.iter_mut().find(|change| change.lane == lane) {
            change.gain = gain;
        } else {
            worker.gains.push(GainChange { lane, gain });
        }
        Ok(())
    }

    /// Build the PDC from the lane and input latencies. It locks additions.
    pub fn enable_latency_compensation(&mut self) -> Result<u32, EngineError> {
        if self.latencies.is_empty() && self.input_latencies.is_empty() {
            return Err(EngineError::NoLanes);
        }
        let latencies: Vec<u32> = self
            .latencies
            .iter()
            .chain(self.input_latencies.iter())
            .copied()
            .collect();
        let pdc = LatencyCompensator::new(self.channels, self.frames, &latencies)?;
        self.compensated = (0..latencies.len())
            .map(|_| AudioBlock::new(self.channels, self.frames))
            .collect::<Result<Vec<_>, _>>()?;
        let max = pdc.max_latency();
        self.pdc = Some(pdc);
        Ok(max)
    }

    /// Remove the PDC.
    pub fn disable_latency_compensation(&mut self) {
        self.pdc = None;
        self.compensated.clear();
    }

    /// True when the lane set has a PDC.
    pub fn has_latency_compensation(&self) -> bool {
        self.pdc.is_some()
    }

    /// Start the persistent workers before the device callback. `Engine::new`
    /// calls this; a direct `render` call also starts them if needed.
    pub fn prepare(&mut self, workers: usize) -> Result<(), EngineError> {
        if workers == 0 {
            return Err(EngineError::ZeroWorkers);
        }
        if self.lane_count == 0 {
            return Err(EngineError::NoLanes);
        }
        if self.workers.is_empty() {
            self.start_workers(workers)?;
        } else if workers.min(self.lane_count) != self.worker_limit {
            return Err(EngineError::WorkerCountChanged {
                active: self.worker_limit,
                requested: workers,
            });
        }
        Ok(())
    }

    /// Render every lane on the persistent workers, then sum the lanes.
    pub fn render(
        &mut self,
        context: &BlockContext,
        output: &mut AudioBlock,
        workers: usize,
    ) -> Result<(), EngineError> {
        self.render_mixed(context, output, workers, &[])
    }

    /// Render the lanes and add registered inputs, all through one PDC.
    ///
    /// The inputs arrive already rendered, in registration order. Their
    /// latencies come from `add_input`. The longest input or lane sets the
    /// output latency; the PDC delays the rest to match.
    pub fn render_mixed(
        &mut self,
        context: &BlockContext,
        output: &mut AudioBlock,
        workers: usize,
        inputs: &[AudioBlock],
    ) -> Result<(), EngineError> {
        if self.lane_count == 0 {
            return Err(EngineError::NoLanes);
        }
        if inputs.len() != self.input_latencies.len() {
            return Err(EngineError::Worker(format!(
                "{} inputs, {} registered",
                inputs.len(),
                self.input_latencies.len()
            )));
        }
        for input in inputs {
            if input.channels() != self.channels || input.frames() != self.frames {
                return Err(EngineError::ShapeMismatch {
                    expected_channels: self.channels,
                    expected_frames: self.frames,
                    actual_channels: input.channels(),
                    actual_frames: input.frames(),
                });
            }
        }
        if output.channels() != self.channels || output.frames() != self.frames {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: output.channels(),
                actual_frames: output.frames(),
            });
        }
        if context.frames != self.frames {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: output.channels(),
                actual_frames: context.frames,
            });
        }
        self.prepare(workers)?;

        for index in 0..self.workers.len() {
            let blocks = core::mem::take(&mut self.output_chunks[index]);
            let worker = &mut self.workers[index];
            let commands = worker.commands.as_ref().ok_or_else(worker_stopped)?;
            let gains = core::mem::take(&mut worker.gains);
            commands
                .send(RenderJob {
                    context: *context,
                    blocks,
                    gains,
                })
                .map_err(|_| worker_stopped())?;
        }

        let mut failure = None;
        for index in 0..self.workers.len() {
            let reply = {
                let worker = &self.workers[index];
                let replies = worker.replies.as_ref().ok_or_else(worker_stopped)?;
                replies.recv()
            };
            match reply {
                Ok(reply) => {
                    self.output_chunks[index] = reply.blocks;
                    self.workers[index].gains = reply.gains;
                    if let Err(error) = reply.result {
                        failure = Some(error);
                    }
                }
                Err(_) => failure = Some(worker_stopped()),
            }
        }
        if let Some(error) = failure {
            return Err(error);
        }

        let Self {
            output_chunks,
            compensated,
            pdc,
            ..
        } = self;
        output.clear();
        if let Some(pdc) = pdc {
            let mut index = 0;
            for blocks in output_chunks.iter() {
                for block in blocks {
                    pdc.process(index, block, &mut compensated[index])?;
                    index += 1;
                }
            }
            for input in inputs {
                pdc.process(index, input, &mut compensated[index])?;
                index += 1;
            }
            for block in compensated.iter() {
                output.add_from(block)?;
            }
        } else {
            for block in output_chunks.iter().flatten() {
                output.add_from(block)?;
            }
            for input in inputs {
                output.add_from(input)?;
            }
        }
        Ok(())
    }

    /// Start the persistent workers once.
    fn start_workers(&mut self, workers: usize) -> Result<(), EngineError> {
        let count = workers.min(self.lane_count);
        let chunk = self.lane_count.div_ceil(count);
        let mut lanes = core::mem::take(&mut self.lanes).into_iter();
        let mut outputs = core::mem::take(&mut self.outputs).into_iter();

        for index in 0..count {
            let lane_base = index * chunk;
            let lane_len = chunk.min(self.lane_count - lane_base);
            let lane_chunk: Vec<Lane> = lanes.by_ref().take(lane_len).collect();
            let output_chunk: Vec<AudioBlock> = outputs.by_ref().take(lane_len).collect();
            let (command_tx, command_rx) = bounded(1);
            let (reply_tx, reply_rx) = bounded(1);
            let join = thread::spawn(move || {
                lane_worker(lane_chunk, lane_base, command_rx, reply_tx);
            });
            self.workers.push(LaneWorker {
                commands: Some(command_tx),
                replies: Some(reply_rx),
                join: Some(join),
                lane_base,
                lane_count: lane_len,
                gains: Vec::with_capacity(lane_len),
            });
            self.output_chunks.push(output_chunk);
        }
        self.worker_limit = count;
        Ok(())
    }

    /// Longest lane or input latency in samples.
    pub fn latency(&self) -> u32 {
        if let Some(pdc) = &self.pdc {
            return pdc.max_latency();
        }
        self.latencies
            .iter()
            .chain(self.input_latencies.iter())
            .copied()
            .max()
            .unwrap_or(0)
    }
}

impl Drop for LaneSet {
    fn drop(&mut self) {
        // Close both directions first. A worker blocked in send or recv then
        // exits, so join cannot hang on a queued render.
        for worker in &mut self.workers {
            worker.commands.take();
            worker.replies.take();
        }
        for worker in &mut self.workers {
            if let Some(join) = worker.join.take() {
                let _ = join.join();
            }
        }
    }
}

/// Worker loop. It owns its lanes and output blocks for its whole life.
fn lane_worker(
    mut lanes: Vec<Lane>,
    lane_base: usize,
    jobs: Receiver<RenderJob>,
    replies: Sender<LaneReply>,
) {
    while let Ok(RenderJob {
        context,
        mut blocks,
        mut gains,
    }) = jobs.recv()
    {
        for change in gains.drain(..) {
            if let Some(local) = change.lane.checked_sub(lane_base) {
                if let Some(lane) = lanes.get_mut(local) {
                    lane.set_gain(change.gain);
                }
            }
        }
        if blocks.len() != lanes.len() {
            let _ = replies.send(LaneReply {
                result: Err(EngineError::Worker(
                    "lane block count does not match".into(),
                )),
                blocks,
                gains,
            });
            continue;
        }
        let mut result = Ok(());
        for (lane, block) in lanes.iter_mut().zip(blocks.iter_mut()) {
            if let Err(error) = lane.render(&context, block) {
                result = Err(error);
                break;
            }
        }
        if result.is_err() {
            for block in blocks.iter_mut() {
                block.clear();
            }
        }
        if replies
            .send(LaneReply {
                result,
                blocks,
                gains,
            })
            .is_err()
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{Constant, Gain};

    fn context() -> BlockContext {
        BlockContext::new(48_000, 4, 0)
    }

    fn lane(name: &str, value: f32) -> Lane {
        let mut lane = Lane::new(name, 2, 4).unwrap();
        lane.add(Constant::new(value)).unwrap();
        lane.add(Gain::new(0.5)).unwrap();
        lane
    }

    #[test]
    fn lane_runs_its_chain() {
        let mut lane = lane("a", 1.0);
        assert_eq!(lane.len(), 2);
        let mut out = AudioBlock::new(2, 4).unwrap();
        lane.render(&context(), &mut out).unwrap();
        assert_eq!(out.channel(0), &[0.5; 4]);
    }

    #[test]
    fn lanes_render_in_parallel_and_sum() {
        let mut serial_set = LaneSet::new(2, 4).unwrap();
        serial_set.add(lane("a", 1.0)).unwrap();
        serial_set.add(lane("b", 0.25)).unwrap();
        let mut serial = AudioBlock::new(2, 4).unwrap();
        serial_set.render(&context(), &mut serial, 1).unwrap();

        let mut parallel_set = LaneSet::new(2, 4).unwrap();
        parallel_set.add(lane("a", 1.0)).unwrap();
        parallel_set.add(lane("b", 0.25)).unwrap();
        let mut parallel = AudioBlock::new(2, 4).unwrap();
        parallel_set.render(&context(), &mut parallel, 4).unwrap();
        assert_eq!(serial, parallel);
        assert_eq!(parallel.channel(0), &[0.625; 4]);
    }

    #[test]
    fn lane_set_reuses_workers_and_takes_gain_after_start() {
        let mut set = LaneSet::new(2, 4).unwrap();
        set.add(lane("a", 1.0)).unwrap();
        set.add(lane("b", 0.25)).unwrap();
        let mut out = AudioBlock::new(2, 4).unwrap();
        set.render(&context(), &mut out, 2).unwrap();
        assert_eq!(set.worker_count(), 2);
        set.set_gain(0, 0.5).unwrap();
        set.render(&context(), &mut out, 2).unwrap();
        assert_eq!(out.channel(0), &[0.375; 4]);
        assert_eq!(
            set.render(&context(), &mut out, 1),
            Err(EngineError::WorkerCountChanged {
                active: 2,
                requested: 1
            })
        );
    }

    #[test]
    fn lane_set_rejects_bad_worker_count_and_shape() {
        let mut set = LaneSet::new(2, 4).unwrap();
        set.add(lane("a", 1.0)).unwrap();
        let mut out = AudioBlock::new(2, 4).unwrap();
        assert_eq!(
            set.render(&context(), &mut out, 0),
            Err(EngineError::ZeroWorkers)
        );
        let mut wrong = AudioBlock::new(1, 4).unwrap();
        assert!(matches!(
            set.render(&context(), &mut wrong, 1),
            Err(EngineError::ShapeMismatch { .. })
        ));
    }

    #[test]
    fn lane_error_returns_blocks_and_recovers() {
        struct FailOnce(bool);
        impl Processor for FailOnce {
            fn process(
                &mut self,
                _context: &BlockContext,
                inputs: Inputs<'_>,
                output: &mut AudioBlock,
            ) -> Result<(), EngineError> {
                if !self.0 {
                    self.0 = true;
                    return Err(EngineError::EmptyGraph);
                }
                output.copy_from(&inputs[0])
            }
        }

        let mut set = LaneSet::new(1, 4).unwrap();
        let mut lane = Lane::new("retry", 1, 4).unwrap();
        lane.add(Constant::new(1.0)).unwrap();
        lane.add(FailOnce(false)).unwrap();
        set.add(lane).unwrap();
        let mut out = AudioBlock::new(1, 4).unwrap();
        assert!(set.render(&context(), &mut out, 1).is_err());
        set.render(&context(), &mut out, 1).unwrap();
        assert_eq!(out.channel(0), &[1.0; 4]);
    }

    #[test]
    fn prepare_starts_workers_before_the_first_render() {
        let mut set = LaneSet::new(2, 4).unwrap();
        set.add(lane("a", 1.0)).unwrap();
        set.add(lane("b", 1.0)).unwrap();
        set.prepare(2).unwrap();
        assert_eq!(set.worker_count(), 2);
        assert_eq!(
            set.prepare(1),
            Err(EngineError::WorkerCountChanged {
                active: 2,
                requested: 1
            })
        );
    }

    #[test]
    fn worker_count_is_capped_at_the_lane_count() {
        let mut set = LaneSet::new(2, 4).unwrap();
        set.add(lane("a", 1.0)).unwrap();
        set.add(lane("b", 1.0)).unwrap();
        set.prepare(4).unwrap();
        assert_eq!(set.worker_count(), 2);
        set.prepare(2).unwrap();
        set.prepare(4).unwrap();
        assert_eq!(
            set.prepare(1),
            Err(EngineError::WorkerCountChanged {
                active: 2,
                requested: 1
            })
        );
    }

    #[test]
    fn latency_compensation_after_the_pool_starts() {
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
                2
            }
        }

        let mut set = LaneSet::new(1, 4).unwrap();
        let mut direct = Lane::new("direct", 1, 4).unwrap();
        direct.add(Constant::new(1.0)).unwrap();
        set.add(direct).unwrap();
        let mut delayed = Lane::new("delayed", 1, 4).unwrap();
        delayed.add(Constant::new(2.0)).unwrap();
        delayed.add(Delayed).unwrap();
        set.add(delayed).unwrap();

        let mut out = AudioBlock::new(1, 4).unwrap();
        set.render(&context(), &mut out, 2).unwrap();
        assert_eq!(set.enable_latency_compensation().unwrap(), 2);
        set.render(&context(), &mut out, 2).unwrap();
        assert_eq!(out.channel(0), &[2.0, 2.0, 3.0, 3.0]);
        set.render(&context(), &mut out, 2).unwrap();
        assert_eq!(out.channel(0), &[3.0; 4]);
    }

    #[test]
    fn lane_set_locks_lane_adds_after_start() {
        let mut set = LaneSet::new(2, 4).unwrap();
        set.add(lane("a", 1.0)).unwrap();
        let mut out = AudioBlock::new(2, 4).unwrap();
        set.render(&context(), &mut out, 1).unwrap();
        assert_eq!(set.add(lane("b", 1.0)), Err(EngineError::WorkersStarted));
    }

    #[test]
    fn latency_is_the_longest_lane() {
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
                7
            }
        }

        let mut set = LaneSet::new(1, 4).unwrap();
        let mut short = Lane::new("short", 1, 4).unwrap();
        short.add(Constant::new(1.0)).unwrap();
        set.add(short).unwrap();
        let mut long = Lane::new("long", 1, 4).unwrap();
        long.add(Constant::new(1.0)).unwrap();
        long.add(Delayed).unwrap();
        set.add(long).unwrap();
        assert_eq!(set.latency(), 7);
    }
}
