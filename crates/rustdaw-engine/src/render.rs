//! Parallel render lanes.
//!
//! A lane is an independent processor chain. Lanes render concurrently and
//! are summed in lane order, so the result does not depend on the worker that
//! ran a lane. This matches the reference split between `TMixerThread` worker
//! subclasses (`Output_DirectSound`, `Output_Asio`, `RenderDWP`) and the mix
//! target. See `06-core-engine.md` section 4.

use std::sync::Mutex;

use crate::buffer::AudioBlock;
use crate::graph::{BlockContext, Processor};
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
        if self.processors.is_empty() || self.processors.len() != self.stages.len() {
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
        if context.frames != self.frames {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: output.channels(),
                actual_frames: context.frames,
            });
        }

        let Self {
            processors, stages, ..
        } = self;
        for index in 0..processors.len() {
            let (before, after) = stages.split_at_mut(index);
            let target = &mut after[0];
            target.clear();
            let inputs: Vec<&AudioBlock> = if index == 0 {
                Vec::new()
            } else {
                vec![&before[index - 1]]
            };
            processors[index].process(context, &inputs, target)?;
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

/// A set of independent lanes mixed into one output.
pub struct LaneSet {
    lanes: Vec<Lane>,
    outputs: Vec<AudioBlock>,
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
    pub fn len(&self) -> usize {
        self.lanes.len()
    }

    /// True when no lane exists.
    pub fn is_empty(&self) -> bool {
        self.lanes.is_empty()
    }

    /// Add a lane with the set's block shape and at least one processor.
    pub fn add(&mut self, lane: Lane) -> Result<usize, EngineError> {
        if self.pdc.is_some() {
            return Err(EngineError::LatencyLocked);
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
        let index = self.lanes.len();
        self.lanes.push(lane);
        self.outputs.push(output);
        Ok(index)
    }

    /// Set the post-chain gain of one lane.
    pub fn set_gain(&mut self, lane: usize, gain: f32) -> Result<(), EngineError> {
        let lane = self.lanes.get_mut(lane).ok_or(EngineError::NoLanes)?;
        lane.set_gain(gain);
        Ok(())
    }

    /// Build the PDC from the current lane latencies. It locks the lane set.
    pub fn enable_latency_compensation(&mut self) -> Result<u32, EngineError> {
        if self.lanes.is_empty() {
            return Err(EngineError::NoLanes);
        }
        let latencies: Vec<u32> = self.lanes.iter().map(Lane::latency).collect();
        let pdc = LatencyCompensator::new(self.channels, self.frames, &latencies)?;
        self.compensated = (0..self.lanes.len())
            .map(|_| AudioBlock::new(self.channels, self.frames))
            .collect::<Result<Vec<_>, _>>()?;
        let max = pdc.max_latency();
        self.pdc = Some(pdc);
        Ok(max)
    }

    /// Remove the PDC and unlock lane additions.
    pub fn disable_latency_compensation(&mut self) {
        self.pdc = None;
        self.compensated.clear();
    }

    /// True when the lane set has a PDC.
    pub fn has_latency_compensation(&self) -> bool {
        self.pdc.is_some()
    }

    /// Render every lane with up to `workers` OS threads, then sum the lanes.
    pub fn render(
        &mut self,
        context: &BlockContext,
        output: &mut AudioBlock,
        workers: usize,
    ) -> Result<(), EngineError> {
        if workers == 0 {
            return Err(EngineError::ZeroWorkers);
        }
        if self.lanes.is_empty() {
            return Err(EngineError::NoLanes);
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

        let Self {
            lanes,
            outputs,
            compensated,
            pdc,
            ..
        } = self;
        let worker_count = workers.min(lanes.len());
        let chunk = lanes.len().div_ceil(worker_count);
        let errors: Mutex<Option<EngineError>> = Mutex::new(None);

        std::thread::scope(|scope| {
            for (lane_chunk, out_chunk) in lanes.chunks_mut(chunk).zip(outputs.chunks_mut(chunk)) {
                let errors = &errors;
                scope.spawn(move || {
                    for (lane, lane_out) in lane_chunk.iter_mut().zip(out_chunk.iter_mut()) {
                        if let Err(error) = lane.render(context, lane_out) {
                            if let Ok(mut slot) = errors.lock() {
                                if slot.is_none() {
                                    *slot = Some(error);
                                }
                            }
                            return;
                        }
                    }
                });
            }
        });

        if let Some(error) = errors.into_inner().unwrap_or(None) {
            return Err(error);
        }

        output.clear();
        if let Some(pdc) = pdc {
            for (lane, lane_out) in outputs.iter().enumerate() {
                pdc.process(lane, lane_out, &mut compensated[lane])?;
            }
            for lane_out in compensated.iter() {
                output.add_from(lane_out)?;
            }
        } else {
            for lane_out in outputs.iter() {
                output.add_from(lane_out)?;
            }
        }
        Ok(())
    }

    /// Longest lane latency in samples.
    pub fn latency(&self) -> u32 {
        match &self.pdc {
            Some(pdc) => pdc.max_latency(),
            None => self.lanes.iter().map(Lane::latency).max().unwrap_or(0),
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
        let mut set = LaneSet::new(2, 4).unwrap();
        set.add(lane("a", 1.0)).unwrap();
        set.add(lane("b", 0.25)).unwrap();
        let mut serial = AudioBlock::new(2, 4).unwrap();
        set.render(&context(), &mut serial, 1).unwrap();
        let mut parallel = AudioBlock::new(2, 4).unwrap();
        set.render(&context(), &mut parallel, 4).unwrap();
        assert_eq!(serial, parallel);
        assert_eq!(parallel.channel(0), &[0.625; 4]);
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
    fn latency_is_the_longest_lane() {
        struct Delayed;
        impl Processor for Delayed {
            fn process(
                &mut self,
                _context: &BlockContext,
                inputs: &[&AudioBlock],
                output: &mut AudioBlock,
            ) -> Result<(), EngineError> {
                if inputs.len() != 1 {
                    return Err(EngineError::InputCount {
                        expected: 1,
                        actual: inputs.len(),
                    });
                }
                output.copy_from(inputs[0])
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
