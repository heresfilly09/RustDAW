//! Delay lines and plug-in delay compensation (PDC).
//!
//! The reference names `Mixer.PDC`, "Latency compensation" and
//! "Bypass track latency compensation". It also has `TBaseDelayLine` (56 bytes,
//! unit `DSP_Delay`) and `TBasicDelay_32FS` (88 bytes). This module aligns
//! parallel lanes to the longest lane latency. See `06-core-engine.md` section 6.

use crate::buffer::AudioBlock;
use crate::EngineError;

/// A fixed delay in samples for each channel.
#[derive(Debug)]
pub struct DelayLine {
    channels: usize,
    frames: usize,
    delay: u32,
    data: Vec<f32>,
    write: usize,
}

impl DelayLine {
    /// Build a delay line. A delay of zero is a bypass.
    pub fn new(channels: usize, frames: usize, delay: u32) -> Result<Self, EngineError> {
        AudioBlock::new(channels, frames)?;
        if delay > 1_000_000 {
            return Err(EngineError::InvalidDelay(delay));
        }
        let data = if delay == 0 {
            Vec::new()
        } else {
            let samples = channels
                .checked_mul(delay as usize)
                .ok_or(EngineError::InvalidDelay(delay))?;
            vec![0.0; samples]
        };
        Ok(Self {
            channels,
            frames,
            delay,
            data,
            write: 0,
        })
    }

    /// Delay in samples.
    pub const fn delay(&self) -> u32 {
        self.delay
    }

    /// Block shape.
    pub const fn shape(&self) -> (usize, usize) {
        (self.channels, self.frames)
    }

    /// Drop the stored samples.
    pub fn reset(&mut self) {
        self.data.fill(0.0);
        self.write = 0;
    }

    /// Delay one block.
    pub fn process(
        &mut self,
        input: &AudioBlock,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        if input.channels() != self.channels || input.frames() != self.frames {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: input.channels(),
                actual_frames: input.frames(),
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
        if self.delay == 0 {
            output.copy_from(input)?;
            return Ok(());
        }

        let delay = self.delay as usize;
        for frame in 0..self.frames {
            let index = self.write;
            for channel in 0..self.channels {
                let start = channel * delay;
                let src = input.channel(channel)[frame];
                let dst = output.channel_mut(channel);
                dst[frame] = self.data[start + index];
                self.data[start + index] = src;
            }
            self.write = (self.write + 1) % delay;
        }
        Ok(())
    }
}

/// One lane's latency and the delay needed to align it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LatencyPlan {
    /// Longest lane latency.
    pub max_latency: u32,
    /// Delay to add to each lane, in lane order.
    pub delays: Vec<u32>,
}

/// Compute the alignment delays for the given lane latencies.
pub fn plan_latency(latencies: &[u32]) -> Result<LatencyPlan, EngineError> {
    if latencies.is_empty() {
        return Err(EngineError::NoLanes);
    }
    let max_latency = *latencies.iter().max().expect("non-empty");
    if max_latency > 1_000_000 {
        return Err(EngineError::InvalidDelay(max_latency));
    }
    let delays = latencies
        .iter()
        .map(|latency| max_latency.saturating_sub(*latency))
        .collect();
    Ok(LatencyPlan {
        max_latency,
        delays,
    })
}

/// Align a set of lanes by delaying each lane to the longest latency.
#[derive(Debug)]
pub struct LatencyCompensator {
    channels: usize,
    frames: usize,
    plan: LatencyPlan,
    lines: Vec<DelayLine>,
}

impl LatencyCompensator {
    /// Build one delay line per lane.
    pub fn new(channels: usize, frames: usize, latencies: &[u32]) -> Result<Self, EngineError> {
        let plan = plan_latency(latencies)?;
        let lines = plan
            .delays
            .iter()
            .map(|delay| DelayLine::new(channels, frames, *delay))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            channels,
            frames,
            plan,
            lines,
        })
    }

    /// The plan in use.
    pub const fn plan(&self) -> &LatencyPlan {
        &self.plan
    }

    /// Longest lane latency.
    pub const fn max_latency(&self) -> u32 {
        self.plan.max_latency
    }

    /// Delay one lane block.
    pub fn process(
        &mut self,
        lane: usize,
        input: &AudioBlock,
        output: &mut AudioBlock,
    ) -> Result<(), EngineError> {
        let line = self.lines.get_mut(lane).ok_or(EngineError::NoLanes)?;
        line.process(input, output)
    }

    /// Block shape.
    pub const fn shape(&self) -> (usize, usize) {
        (self.channels, self.frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(values: &[f32]) -> AudioBlock {
        let mut block = AudioBlock::new(1, values.len()).unwrap();
        block.channel_mut(0).copy_from_slice(values);
        block
    }

    #[test]
    fn plan_aligns_to_the_longest_lane() {
        let plan = plan_latency(&[0, 10, 5]).unwrap();
        assert_eq!(plan.max_latency, 10);
        assert_eq!(plan.delays, vec![10, 0, 5]);
        assert_eq!(plan_latency(&[]), Err(EngineError::NoLanes));
    }

    #[test]
    fn delay_line_holds_a_block_boundary() {
        let mut line = DelayLine::new(1, 4, 2).unwrap();
        let mut out = AudioBlock::new(1, 4).unwrap();
        line.process(&block(&[1.0, 2.0, 3.0, 4.0]), &mut out)
            .unwrap();
        assert_eq!(out.channel(0), &[0.0, 0.0, 1.0, 2.0]);
        line.process(&block(&[5.0, 6.0, 7.0, 8.0]), &mut out)
            .unwrap();
        assert_eq!(out.channel(0), &[3.0, 4.0, 5.0, 6.0]);
    }

    #[test]
    fn delay_line_keeps_channel_planes_together() {
        let mut input = AudioBlock::new(2, 3).unwrap();
        input.channel_mut(0).copy_from_slice(&[1.0, 2.0, 3.0]);
        input.channel_mut(1).copy_from_slice(&[10.0, 20.0, 30.0]);
        let mut line = DelayLine::new(2, 3, 2).unwrap();
        let mut out = AudioBlock::new(2, 3).unwrap();
        line.process(&input, &mut out).unwrap();
        assert_eq!(out.channel(0), &[0.0, 0.0, 1.0]);
        assert_eq!(out.channel(1), &[0.0, 0.0, 10.0]);
    }

    #[test]
    fn compensator_makes_lane_outputs_align() {
        let mut pdc = LatencyCompensator::new(1, 2, &[0, 2]).unwrap();
        assert_eq!(pdc.max_latency(), 2);

        let mut lane0 = AudioBlock::new(1, 2).unwrap();
        lane0.channel_mut(0).copy_from_slice(&[1.0, 2.0]);
        let mut delayed = AudioBlock::new(1, 2).unwrap();
        pdc.process(0, &lane0, &mut delayed).unwrap();
        assert_eq!(delayed.channel(0), &[0.0, 0.0]);

        let mut lane1 = AudioBlock::new(1, 2).unwrap();
        let mut direct = AudioBlock::new(1, 2).unwrap();
        pdc.process(1, &lane1, &mut direct).unwrap();
        assert_eq!(direct.channel(0), &[0.0, 0.0]);

        lane0.channel_mut(0).copy_from_slice(&[3.0, 4.0]);
        pdc.process(0, &lane0, &mut delayed).unwrap();
        assert_eq!(delayed.channel(0), &[1.0, 2.0]);
        lane1.channel_mut(0).copy_from_slice(&[1.0, 2.0]);
        pdc.process(1, &lane1, &mut direct).unwrap();
        assert_eq!(direct.channel(0), delayed.channel(0));
    }
}
