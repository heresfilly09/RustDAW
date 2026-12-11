//! External input monitoring.
//!
//! The reference names four external-input monitor modes in the playlist
//! menu: off, auto, on and when armed. The monitor also carries input volume,
//! stereo separation, a level meter that can stay visible while monitoring is
//! off, direct monitoring and latency compensation. See
//! `docs/re-notes/10-audio-recording.md` section 1.

use rustdaw_engine::AudioBlock;

use crate::RecordError;

/// External input monitor mode.
///
/// The four variants are the menu strings `ExtInputMonitorOffMenu`,
/// `ExtInputMonitorAutoMenu`, `ExtInputMonitorOnMenu` and
/// `ExtInputMonitorWhenArmedMenu` (confirmed names; candidate semantics).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MonitorMode {
    /// Never send the input to the monitor bus.
    #[default]
    Off,
    /// Monitor while the transport runs and the track is armed.
    Auto,
    /// Always monitor.
    On,
    /// Monitor only while the track is armed.
    WhenArmed,
}

impl MonitorMode {
    /// True when this mode sends input to the monitor bus.
    ///
    /// `Auto` is the reference's automatic mode. This model treats it as
    /// "armed and the transport is running"; that rule is candidate.
    pub const fn monitors(self, armed: bool, transport_running: bool) -> bool {
        match self {
            Self::Off => false,
            Self::Auto => armed && transport_running,
            Self::On => true,
            Self::WhenArmed => armed,
        }
    }
}

/// One external input on the monitor bus.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorInput {
    track: u32,
    gain: f32,
    separation: f32,
    enabled: bool,
}

impl MonitorInput {
    /// Create an enabled input at unity gain and full stereo separation.
    pub const fn new(track: u32) -> Self {
        Self {
            track,
            gain: 1.0,
            separation: 1.0,
            enabled: true,
        }
    }

    /// Playlist track that receives this input.
    pub const fn track(&self) -> u32 {
        self.track
    }

    /// Input volume.
    pub const fn gain(&self) -> f32 {
        self.gain
    }

    /// Stereo separation: 0 is mono, 1 is unchanged, 2 is wide.
    pub const fn separation(&self) -> f32 {
        self.separation
    }

    /// True when the input is enabled.
    pub const fn enabled(&self) -> bool {
        self.enabled
    }

    /// Set the input volume. The value must be finite and not negative.
    pub fn set_gain(&mut self, gain: f32) -> Result<(), RecordError> {
        if !gain.is_finite() || gain < 0.0 {
            return Err(RecordError::InvalidGain(gain));
        }
        self.gain = gain;
        Ok(())
    }

    /// Set stereo separation. 0 is mono, 1 is unchanged, 2 is wide.
    pub fn set_separation(&mut self, separation: f32) -> Result<(), RecordError> {
        if !separation.is_finite() || !(0.0..=2.0).contains(&separation) {
            return Err(RecordError::InvalidSeparation(separation));
        }
        self.separation = separation;
        Ok(())
    }

    /// Enable or disable the input.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    fn shape(&self, block: &AudioBlock, channels: usize, frames: usize) -> Result<(), RecordError> {
        if block.channels() == channels && block.frames() == frames {
            return Ok(());
        }
        Err(RecordError::ShapeMismatch {
            expected_channels: channels,
            expected_frames: frames,
            actual_channels: block.channels(),
            actual_frames: block.frames(),
        })
    }
}

/// Summed external input monitor with metering and latency compensation.
#[derive(Clone, Debug, PartialEq)]
pub struct MonitorBus {
    channels: usize,
    frames: usize,
    mode: MonitorMode,
    always_show_levels: bool,
    compensate_latency: bool,
    direct_monitoring: bool,
    inputs: Vec<MonitorInput>,
    levels: Vec<(u32, f32)>,
    delay: Vec<f32>,
    latency: usize,
    position: usize,
}

impl MonitorBus {
    /// Create a silent monitor bus for one block shape.
    pub fn new(channels: usize, frames: usize, latency: usize) -> Result<Self, RecordError> {
        if channels == 0 {
            return Err(RecordError::InvalidChannels(channels));
        }
        if frames == 0 {
            return Err(RecordError::InvalidFrames(frames));
        }
        let samples = channels
            .checked_mul(latency)
            .ok_or(RecordError::InvalidLatency(latency))?;
        Ok(Self {
            channels,
            frames,
            mode: MonitorMode::Off,
            always_show_levels: false,
            compensate_latency: true,
            direct_monitoring: false,
            inputs: Vec::new(),
            levels: Vec::new(),
            delay: vec![0.0; samples],
            latency,
            position: 0,
        })
    }

    /// Block channel count.
    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// Block frame count.
    pub const fn frames(&self) -> usize {
        self.frames
    }

    /// Current monitor mode.
    pub const fn mode(&self) -> MonitorMode {
        self.mode
    }

    /// Set the monitor mode.
    pub fn set_mode(&mut self, mode: MonitorMode) {
        self.mode = mode;
    }

    /// True when input levels stay visible while monitoring is off.
    pub const fn always_show_levels(&self) -> bool {
        self.always_show_levels
    }

    /// Keep input levels visible while monitoring is off.
    pub fn set_always_show_levels(&mut self, show: bool) {
        self.always_show_levels = show;
    }

    /// True when the monitor path is delay compensated.
    pub const fn compensate_latency(&self) -> bool {
        self.compensate_latency
    }

    /// Enable or bypass monitor delay compensation.
    pub fn set_compensate_latency(&mut self, compensate: bool) {
        self.compensate_latency = compensate;
    }

    /// True when direct monitoring bypasses the software monitor bus.
    pub const fn direct_monitoring(&self) -> bool {
        self.direct_monitoring
    }

    /// Use direct monitoring. The bus then stays silent, but the meters run.
    pub fn set_direct_monitoring(&mut self, direct: bool) {
        self.direct_monitoring = direct;
    }

    /// Monitor delay in samples.
    pub const fn latency(&self) -> usize {
        self.latency
    }

    /// Set the monitor delay in samples.
    pub fn set_latency(&mut self, latency: usize) -> Result<(), RecordError> {
        let samples = self
            .channels
            .checked_mul(latency)
            .ok_or(RecordError::InvalidLatency(latency))?;
        self.latency = latency;
        self.delay = vec![0.0; samples];
        self.position = 0;
        Ok(())
    }

    /// Add an input. A second input for the same track is refused.
    pub fn add_input(&mut self, input: MonitorInput) -> Result<(), RecordError> {
        if self.inputs.iter().any(|item| item.track == input.track) {
            return Err(RecordError::NotArmed(input.track));
        }
        let track = input.track;
        self.inputs.push(input);
        self.levels.push((track, 0.0));
        Ok(())
    }

    /// All inputs.
    pub fn inputs(&self) -> &[MonitorInput] {
        &self.inputs
    }

    /// One input by track id.
    pub fn input_mut(&mut self, track: u32) -> Option<&mut MonitorInput> {
        self.inputs.iter_mut().find(|input| input.track == track)
    }

    /// Last block peak level for one track, in 0..=1 after a full-scale input.
    pub fn level(&self, track: u32) -> Option<f32> {
        self.levels
            .iter()
            .find(|(id, _)| *id == track)
            .map(|(_, level)| *level)
    }

    /// All input levels in input order.
    pub fn levels(&self) -> &[(u32, f32)] {
        &self.levels
    }

    /// Mix the external inputs for one block.
    ///
    /// Every source must have the bus block shape. A source that has no input
    /// record is ignored. Levels are measured for every enabled source; the
    /// mix is silent unless the mode monitors and direct monitoring is off.
    pub fn process(
        &mut self,
        armed: &[u32],
        transport_running: bool,
        sources: &[(u32, &AudioBlock)],
    ) -> Result<AudioBlock, RecordError> {
        let mut output = AudioBlock::new(self.channels, self.frames)?;
        for (_, level) in &mut self.levels {
            *level = 0.0;
        }
        let mut mix = AudioBlock::new(self.channels, self.frames)?;
        let mut has_input = false;
        let monitoring =
            self.mode.monitors(!armed.is_empty(), transport_running) && !self.direct_monitoring;

        for (track, block) in sources {
            let Some(input) = self.inputs.iter().find(|item| item.track == *track) else {
                continue;
            };
            if !input.enabled {
                continue;
            }
            input.shape(block, self.channels, self.frames)?;
            let level = peak(block);
            if let Some((_, slot)) = self.levels.iter_mut().find(|(id, _)| *id == input.track) {
                *slot = level;
            }
            if !monitoring || self.direct_monitoring {
                continue;
            }
            has_input = true;
            let mut contribution = AudioBlock::new(self.channels, self.frames)?;
            for channel in 0..self.channels {
                let source = block.channel(channel);
                let target = contribution.channel_mut(channel);
                for (dst, sample) in target.iter_mut().zip(source) {
                    *dst = *sample * input.gain;
                }
            }
            if self.channels == 2 && input.separation != 1.0 {
                separate(&mut contribution, input.separation);
            }
            mix.add_from(&contribution)?;
        }

        if has_input {
            if self.compensate_latency && self.latency > 0 {
                self.delay_block(&mut mix, &mut output);
            } else {
                output.copy_from(&mix)?;
            }
        }
        if !self.always_show_levels && !self.direct_monitoring && !monitoring {
            for (_, level) in &mut self.levels {
                *level = 0.0;
            }
        }
        Ok(output)
    }

    fn delay_block(&mut self, input: &mut AudioBlock, output: &mut AudioBlock) {
        for frame in 0..self.frames {
            for channel in 0..self.channels {
                let index = channel * self.latency + self.position;
                let old = self.delay[index];
                self.delay[index] = input.channel(channel)[frame];
                output.channel_mut(channel)[frame] = old;
            }
            self.position = (self.position + 1) % self.latency;
        }
    }
}

fn peak(block: &AudioBlock) -> f32 {
    block
        .data()
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
}

fn separate(block: &mut AudioBlock, separation: f32) {
    let frames = block.frames();
    let (left, right) = block.data_mut().split_at_mut(frames);
    for (left, right) in left.iter_mut().zip(right.iter_mut()) {
        let mid = (*left + *right) * 0.5;
        let side = (*left - *right) * 0.5 * separation;
        *left = mid + side;
        *right = mid - side;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_gate_monitoring() {
        assert!(!MonitorMode::Off.monitors(true, true));
        assert!(MonitorMode::Auto.monitors(true, true));
        assert!(!MonitorMode::Auto.monitors(true, false));
        assert!(!MonitorMode::Auto.monitors(false, true));
        assert!(MonitorMode::On.monitors(false, false));
        assert!(MonitorMode::WhenArmed.monitors(true, false));
        assert!(!MonitorMode::WhenArmed.monitors(false, true));
    }

    #[test]
    fn on_mode_applies_gain_and_separation() {
        let mut bus = MonitorBus::new(2, 2, 0).unwrap();
        bus.set_mode(MonitorMode::On);
        let mut input = MonitorInput::new(3);
        input.set_gain(0.5).unwrap();
        input.set_separation(0.0).unwrap();
        bus.add_input(input).unwrap();
        let block = AudioBlock::filled(2, 2, 1.0).unwrap();
        let out = bus.process(&[], false, &[(3, &block)]).unwrap();
        assert_eq!(out.channel(0), &[0.5, 0.5]);
        assert_eq!(out.channel(1), &[0.5, 0.5]);
        assert_eq!(bus.level(3), Some(1.0));
    }

    #[test]
    fn levels_run_when_monitoring_is_off() {
        let mut bus = MonitorBus::new(1, 2, 0).unwrap();
        bus.add_input(MonitorInput::new(4)).unwrap();
        let block = AudioBlock::filled(1, 2, -0.5).unwrap();
        let out = bus.process(&[], false, &[(4, &block)]).unwrap();
        assert_eq!(out.data(), &[0.0, 0.0]);
        assert_eq!(bus.level(4), Some(0.0));

        bus.set_always_show_levels(true);
        let out = bus.process(&[], false, &[(4, &block)]).unwrap();
        assert_eq!(out.data(), &[0.0, 0.0]);
        assert_eq!(bus.level(4), Some(0.5));
    }

    #[test]
    fn separation_is_applied_per_input() {
        let mut bus = MonitorBus::new(2, 1, 0).unwrap();
        bus.set_mode(MonitorMode::On);
        let mut wide = MonitorInput::new(1);
        wide.set_separation(2.0).unwrap();
        bus.add_input(wide).unwrap();
        let mut mono = MonitorInput::new(2);
        mono.set_separation(0.0).unwrap();
        bus.add_input(mono).unwrap();
        let mut first = AudioBlock::new(2, 1).unwrap();
        first.channel_mut(0)[0] = 1.0;
        first.channel_mut(1)[0] = -1.0;
        let second = AudioBlock::filled(2, 1, 0.5).unwrap();
        let out = bus
            .process(&[], false, &[(1, &first), (2, &second)])
            .unwrap();
        assert_eq!(out.channel(0), &[2.5]);
        assert_eq!(out.channel(1), &[-1.5]);
    }

    #[test]
    fn latency_compensation_delays_the_monitor_mix() {
        let mut bus = MonitorBus::new(1, 2, 2).unwrap();
        bus.set_mode(MonitorMode::On);
        bus.add_input(MonitorInput::new(1)).unwrap();
        let mut block = AudioBlock::new(1, 2).unwrap();
        block.channel_mut(0)[0] = 1.0;
        let first = bus.process(&[], false, &[(1, &block)]).unwrap();
        let second = bus.process(&[], false, &[(1, &block)]).unwrap();
        assert_eq!(first.data(), &[0.0, 0.0]);
        assert_eq!(second.data(), &[1.0, 0.0]);
        bus.set_compensate_latency(false);
        let direct = bus.process(&[], false, &[(1, &block)]).unwrap();
        assert_eq!(direct.data(), &[1.0, 0.0]);
    }

    #[test]
    fn direct_monitoring_is_silent_but_meters() {
        let mut bus = MonitorBus::new(1, 2, 0).unwrap();
        bus.set_mode(MonitorMode::On);
        bus.set_direct_monitoring(true);
        bus.add_input(MonitorInput::new(2)).unwrap();
        let block = AudioBlock::filled(1, 2, 0.25).unwrap();
        let out = bus.process(&[], false, &[(2, &block)]).unwrap();
        assert_eq!(out.data(), &[0.0, 0.0]);
        assert_eq!(bus.level(2), Some(0.25));
    }

    #[test]
    fn bad_gain_and_separation_are_rejected() {
        let mut input = MonitorInput::new(1);
        assert_eq!(input.set_gain(-0.1), Err(RecordError::InvalidGain(-0.1)));
        assert!(matches!(
            input.set_gain(f32::NAN),
            Err(RecordError::InvalidGain(_))
        ));
        assert_eq!(
            input.set_separation(2.5),
            Err(RecordError::InvalidSeparation(2.5))
        );
        assert_eq!(
            MonitorBus::new(0, 4, 0),
            Err(RecordError::InvalidChannels(0))
        );
    }

    #[test]
    fn when_armed_needs_an_armed_track() {
        let mut bus = MonitorBus::new(1, 1, 0).unwrap();
        bus.set_mode(MonitorMode::WhenArmed);
        bus.add_input(MonitorInput::new(5)).unwrap();
        let block = AudioBlock::filled(1, 1, 1.0).unwrap();
        let silent = bus.process(&[], false, &[(5, &block)]).unwrap();
        assert_eq!(silent.data(), &[0.0]);
        let heard = bus.process(&[5], false, &[(5, &block)]).unwrap();
        assert_eq!(heard.data(), &[1.0]);
    }
}
