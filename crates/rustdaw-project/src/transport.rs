//! Play, stop, record and the musical clock.
//!
//! The reference transport buttons live in unit `MyTransBtn` (`TCustomQuickBtn`,
//! `TQuickCheckBox`, `TSysBtn`). The tempo map is `TTempoMap` (104 B, 15 slots,
//! unit `LiveRecDefines`); it stores milliseconds per tick at 96 PPQ. The
//! playlist owns the time-signature changes.
//!
//! This module keeps a fractional tick position, because one audio block rarely
//! covers a whole tick. `advance` converts the frame count with the tempo at
//! the current tick. The position is still a musical tick, so a tempo change
//! keeps the musical place and changes the playback speed.
//!
//! Stop returns to the tick where play or record started. The reference button
//! wiring is not recovered byte for byte, so this is the documented transport
//! rule; `rewind` goes to zero.
//!
//! See `docs/re-notes/11-transport-project.md` sections 1 and 2.

use rustdaw_playlist::{TimeSigMap, TimeSignature};
use rustdaw_sequencer::tempo::TempoMap;
use rustdaw_sequencer::{Tick, PPQ};

use crate::loop_points::LoopPoints;
use crate::metronome::Metronome;
use crate::ProjectError;

/// Lowest accepted sample rate.
pub const MIN_SAMPLE_RATE: u32 = 8_000;

/// Highest accepted sample rate.
pub const MAX_SAMPLE_RATE: u32 = 384_000;

/// What the transport is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransportState {
    /// The clock does not move.
    Stopped,
    /// The clock moves and the note scheduler runs.
    Playing,
    /// The clock moves and armed tracks record.
    Recording,
}

/// One loop crossing inside a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoopWrap {
    /// Frame offset where the loop end is reached.
    pub frame_offset: u64,
    /// Tick that the transport jumps to.
    pub tick: Tick,
}

/// One rendered block of transport time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TransportBlock {
    /// Musical position at the start of the block.
    pub start_tick: f64,
    /// Musical position at the end of the block.
    pub end_tick: f64,
    /// The loop crossing in this block, if any.
    pub loop_wrap: Option<LoopWrap>,
}

impl TransportBlock {
    /// True when the block does not move.
    pub fn is_still(&self) -> bool {
        self.start_tick == self.end_tick
    }
}

/// The musical clock and its play, stop and record state.
#[derive(Clone, Debug, PartialEq)]
pub struct Transport {
    sample_rate: u32,
    state: TransportState,
    position: f64,
    launch_tick: Tick,
    tempo: TempoMap,
    time_sig: TimeSigMap,
    loop_points: LoopPoints,
    metronome: Metronome,
}

impl Transport {
    /// Build a stopped transport at tick zero with 4/4.
    pub fn new(sample_rate: u32, bpm: f64) -> Result<Self, ProjectError> {
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&sample_rate) {
            return Err(ProjectError::InvalidSampleRate(sample_rate));
        }
        let tempo =
            TempoMap::new(bpm).map_err(|error| ProjectError::Transport(error.to_string()))?;
        Ok(Self {
            sample_rate,
            state: TransportState::Stopped,
            position: 0.0,
            launch_tick: 0,
            tempo,
            time_sig: TimeSigMap::default(),
            loop_points: LoopPoints::default(),
            metronome: Metronome::new(),
        })
    }

    /// Sample rate in Hz.
    pub const fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// What the transport is doing.
    pub const fn state(&self) -> TransportState {
        self.state
    }

    /// True when the clock moves.
    pub const fn is_running(&self) -> bool {
        !matches!(self.state, TransportState::Stopped)
    }

    /// True when the transport is recording.
    pub const fn is_recording(&self) -> bool {
        matches!(self.state, TransportState::Recording)
    }

    /// Position in ticks, rounded down.
    pub fn position_tick(&self) -> Tick {
        self.position.floor() as Tick
    }

    /// Position in ticks with the fractional part.
    pub const fn position_ticks(&self) -> f64 {
        self.position
    }

    /// The tick that stop returns to.
    pub const fn launch_tick(&self) -> Tick {
        self.launch_tick
    }

    /// True when the clock is exactly on a whole tick.
    pub fn is_on_tick(&self) -> bool {
        self.position.fract() == 0.0
    }

    /// Move to a tick. A negative tick is refused.
    pub fn set_position(&mut self, tick: Tick) -> Result<(), ProjectError> {
        if tick < 0 {
            return Err(ProjectError::Transport(format!(
                "position {tick} is negative"
            )));
        }
        self.position = tick as f64;
        Ok(())
    }

    /// Move to tick zero.
    pub fn rewind(&mut self) {
        self.position = 0.0;
        self.launch_tick = 0;
    }

    /// Start playback from the current position.
    pub fn play(&mut self) {
        if self.state == TransportState::Stopped {
            self.launch_tick = self.position_tick();
        }
        self.state = TransportState::Playing;
    }

    /// Start recording from the current position. Recording while playing
    /// keeps the launch tick from the play start.
    pub fn record(&mut self) {
        if self.state == TransportState::Stopped {
            self.launch_tick = self.position_tick();
        }
        self.state = TransportState::Recording;
    }

    /// Stop and return to the launch tick.
    pub fn stop(&mut self) {
        self.state = TransportState::Stopped;
        self.position = self.launch_tick as f64;
    }

    /// Stop without moving the playhead. A later play starts from here.
    pub fn pause(&mut self) {
        self.state = TransportState::Stopped;
    }

    /// Stop if running, otherwise play.
    pub fn toggle_play(&mut self) {
        if self.is_running() {
            self.stop();
        } else {
            self.play();
        }
    }

    /// Advance the clock by one block. A stopped transport does not move.
    pub fn advance(&mut self, frames: usize) -> TransportBlock {
        let start_tick = self.position;
        if !self.is_running() || frames == 0 {
            return TransportBlock {
                start_tick,
                end_tick: start_tick,
                loop_wrap: None,
            };
        }
        let seconds_per_tick = self.seconds_per_tick_at(self.position);
        if seconds_per_tick <= 0.0 || !seconds_per_tick.is_finite() {
            return TransportBlock {
                start_tick,
                end_tick: start_tick,
                loop_wrap: None,
            };
        }
        let ticks_per_frame = 1.0 / (f64::from(self.sample_rate) * seconds_per_tick);
        let mut next = self.position + frames as f64 * ticks_per_frame;
        let mut loop_wrap = None;
        if self.loop_points.is_enabled() && next >= self.loop_points.end() as f64 {
            let frames_to_end = ((self.loop_points.end() as f64 - self.position) / ticks_per_frame)
                .floor()
                .max(0.0);
            let frame_offset = frames_to_end as u64;
            if frame_offset <= frames as u64 {
                let remaining = frames as f64 - frame_offset as f64;
                let start = self.loop_points.start() as f64;
                let overshoot = remaining * ticks_per_frame;
                next = self.loop_points.wrap(start as Tick) as f64
                    + overshoot.rem_euclid(self.loop_points.length() as f64);
                loop_wrap = Some(LoopWrap {
                    frame_offset,
                    tick: self.loop_points.start(),
                });
            }
        }
        self.position = next;
        TransportBlock {
            start_tick,
            end_tick: next,
            loop_wrap,
        }
    }

    /// Seconds for one tick at a position, from the tempo map.
    pub fn seconds_per_tick_at(&self, tick: f64) -> f64 {
        self.tempo.ms_per_tick_at(tick.floor() as Tick) / 1_000.0
    }

    /// Milliseconds from tick zero to a tick.
    pub fn ms_at_tick(&self, tick: Tick) -> f64 {
        self.tempo.ticks_to_ms(tick)
    }

    /// Sample position of a tick at the current sample rate.
    pub fn sample_at_tick(&self, tick: Tick) -> u64 {
        if tick <= 0 {
            return 0;
        }
        (self.tempo.ticks_to_ms(tick) * f64::from(self.sample_rate) / 1_000.0).round() as u64
    }

    /// Fractional tick at a sample position.
    pub fn tick_at_sample(&self, sample: u64) -> f64 {
        let ms = sample as f64 * 1_000.0 / f64::from(self.sample_rate);
        self.tempo.tick_at_ms(ms)
    }

    /// Whole tick at a sample position, rounded down.
    pub fn tick_at_sample_floor(&self, sample: u64) -> Tick {
        self.tick_at_sample(sample).floor() as Tick
    }

    /// The tempo map.
    pub const fn tempo(&self) -> &TempoMap {
        &self.tempo
    }

    /// Replace the tempo map.
    pub fn set_tempo_map(&mut self, tempo: TempoMap) {
        self.tempo = tempo;
    }

    /// Set the tempo at tick zero.
    pub fn set_tempo(&mut self, bpm: f64) -> Result<(), ProjectError> {
        self.tempo
            .add(0, bpm)
            .map_err(|error| ProjectError::Transport(error.to_string()))
    }

    /// Add or replace a tempo change.
    pub fn set_tempo_at(&mut self, tick: Tick, bpm: f64) -> Result<(), ProjectError> {
        self.tempo
            .add(tick, bpm)
            .map_err(|error| ProjectError::Transport(error.to_string()))
    }

    /// The metronome settings.
    pub const fn metronome(&self) -> &Metronome {
        &self.metronome
    }

    /// The metronome settings, for editing.
    pub fn metronome_mut(&mut self) -> &mut Metronome {
        &mut self.metronome
    }

    /// Replace the metronome settings.
    pub fn set_metronome(&mut self, metronome: Metronome) {
        self.metronome = metronome;
    }

    /// The loop range.
    pub const fn loop_points(&self) -> &LoopPoints {
        &self.loop_points
    }

    /// The loop range, for editing. Enable it with `set_loop_enabled`.
    pub fn loop_points_mut(&mut self) -> &mut LoopPoints {
        &mut self.loop_points
    }

    /// Turn the song loop on or off.
    pub fn set_loop_enabled(&mut self, enabled: bool) -> Result<(), ProjectError> {
        self.loop_points.set_enabled(enabled)
    }

    /// Set the loop range and enable it.
    pub fn set_loop(&mut self, start: Tick, end: Tick) -> Result<(), ProjectError> {
        self.loop_points.set(start, end)?;
        self.loop_points.set_enabled(true)
    }

    /// The time-signature map.
    pub const fn time_signature(&self) -> &TimeSigMap {
        &self.time_sig
    }

    /// Replace the time-signature map.
    pub fn set_time_signature_map(&mut self, time_sig: TimeSigMap) {
        self.time_sig = time_sig;
    }

    /// Add or replace a time signature at a tick.
    pub fn set_time_signature(
        &mut self,
        tick: Tick,
        numerator: u8,
        denominator: u8,
    ) -> Result<(), ProjectError> {
        let signature = TimeSignature::new(numerator, denominator)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        self.time_sig
            .set(tick, signature)
            .map_err(|error| ProjectError::Transport(error.to_string()))
    }

    /// Zero-based bar and beat at the current position.
    pub fn bar_beat(&self) -> Result<(u64, u8), ProjectError> {
        self.time_sig
            .bar_beat(self.position_tick())
            .map_err(|error| ProjectError::Transport(error.to_string()))
    }

    /// One bar in ticks at a tick.
    pub fn bar_ticks_at(&self, tick: Tick) -> Tick {
        self.time_sig.bar_ticks_at(tick)
    }

    /// PPQ used by this model.
    pub const fn ppq(&self) -> u16 {
        PPQ as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    fn transport() -> Transport {
        Transport::new(RATE, 120.0).unwrap()
    }

    #[test]
    fn a_new_transport_is_stopped_at_zero() {
        let mut transport = transport();
        assert_eq!(transport.state(), TransportState::Stopped);
        assert!(!transport.is_running());
        assert!(!transport.is_recording());
        assert_eq!(transport.position_tick(), 0);
        assert_eq!(transport.launch_tick(), 0);
        let block = transport.advance(4_800);
        assert!(block.is_still());
    }

    #[test]
    fn play_advances_by_the_tempo() {
        let mut transport = transport();
        transport.play();
        assert_eq!(transport.state(), TransportState::Playing);
        let block = transport.advance(24_000);
        assert_eq!(block.start_tick, 0.0);
        assert!((block.end_tick - 96.0).abs() < 1e-9);
        assert_eq!(transport.position_tick(), 96);
        assert!(!transport.is_on_tick() || transport.position_ticks() == 96.0);
    }

    #[test]
    fn stop_returns_to_the_launch_tick() {
        let mut transport = transport();
        transport.set_position(384).unwrap();
        transport.play();
        transport.advance(12_000);
        assert!(transport.position_tick() > 384);
        transport.stop();
        assert_eq!(transport.state(), TransportState::Stopped);
        assert_eq!(transport.position_tick(), 384);
        let block = transport.advance(4_800);
        assert!(block.is_still());
    }

    #[test]
    fn record_uses_the_same_clock_and_launch_rule() {
        let mut transport = transport();
        transport.set_position(96).unwrap();
        transport.record();
        assert!(transport.is_recording());
        assert!(transport.is_running());
        transport.advance(24_000);
        assert_eq!(transport.position_tick(), 192);
        transport.stop();
        assert_eq!(transport.state(), TransportState::Stopped);
        assert_eq!(transport.position_tick(), 96);
    }

    #[test]
    fn play_ends_recording_without_moving_the_launch() {
        let mut transport = transport();
        transport.record();
        transport.advance(4_800);
        transport.play();
        assert_eq!(transport.state(), TransportState::Playing);
        assert!(!transport.is_recording());
        transport.stop();
        assert_eq!(transport.position_tick(), 0);
    }

    #[test]
    fn toggle_and_rewind_follow_the_state() {
        let mut transport = transport();
        transport.toggle_play();
        assert_eq!(transport.state(), TransportState::Playing);
        transport.toggle_play();
        assert_eq!(transport.state(), TransportState::Stopped);
        transport.set_position(700).unwrap();
        transport.rewind();
        assert_eq!(transport.position_tick(), 0);
        assert_eq!(transport.launch_tick(), 0);
    }

    #[test]
    fn bad_rates_and_positions_are_refused() {
        assert_eq!(
            Transport::new(0, 120.0),
            Err(ProjectError::InvalidSampleRate(0))
        );
        assert_eq!(
            Transport::new(400_000, 120.0),
            Err(ProjectError::InvalidSampleRate(400_000))
        );
        let mut transport = transport();
        assert!(transport.set_position(-1).is_err());
        assert!(transport.set_tempo(0.0).is_err());
    }

    #[test]
    fn ticks_milliseconds_and_samples_map_both_ways() {
        let transport = transport();
        assert_eq!(transport.sample_at_tick(0), 0);
        assert_eq!(transport.sample_at_tick(96), 24_000);
        assert_eq!(transport.sample_at_tick(48), 12_000);
        assert!((transport.tick_at_sample(24_000) - 96.0).abs() < 1e-9);
        assert_eq!(transport.tick_at_sample_floor(24_100), 96);
        assert_eq!(transport.ms_at_tick(96), 500.0);
    }

    #[test]
    fn a_time_signature_change_reaches_the_transport() {
        let mut transport = transport();
        transport.set_time_signature(384, 3, 4).unwrap();
        assert_eq!(transport.bar_ticks_at(0), 384);
        assert_eq!(transport.bar_ticks_at(384), 288);
        transport.set_position(384).unwrap();
        assert_eq!(transport.bar_beat().unwrap(), (1, 0));
        transport.set_position(480).unwrap();
        assert_eq!(transport.bar_beat().unwrap(), (1, 1));
        assert!(transport.set_time_signature(0, 5, 3).is_err());
        assert!(transport.set_time_signature(-1, 4, 4).is_err());
    }

    #[test]
    fn a_loop_wraps_at_the_end_and_keeps_the_overshoot() {
        let mut transport = transport();
        transport.set_loop(48, 144).unwrap();
        assert!(transport.loop_points().is_enabled());
        transport.play();
        let first = transport.advance(12_000);
        assert_eq!(first.loop_wrap, None);
        assert_eq!(transport.position_tick(), 48);

        let second = transport.advance(24_000);
        assert_eq!(
            second.loop_wrap,
            Some(LoopWrap {
                frame_offset: 24_000,
                tick: 48
            })
        );
        assert_eq!(transport.position_tick(), 48);

        let third = transport.advance(36_000);
        assert_eq!(
            third.loop_wrap,
            Some(LoopWrap {
                frame_offset: 24_000,
                tick: 48
            })
        );
        assert_eq!(transport.position_tick(), 96);
    }

    #[test]
    fn a_position_past_the_loop_end_wraps_at_frame_zero() {
        let mut transport = transport();
        transport.set_loop(48, 144).unwrap();
        transport.set_position(200).unwrap();
        transport.play();
        let block = transport.advance(4_800);
        assert_eq!(
            block.loop_wrap,
            Some(LoopWrap {
                frame_offset: 0,
                tick: 48
            })
        );
        assert_eq!(transport.position_tick(), 67);
    }

    #[test]
    fn a_disabled_loop_plays_through_its_end() {
        let mut transport = transport();
        transport.loop_points_mut().set(48, 144).unwrap();
        transport.play();
        let block = transport.advance(48_000);
        assert_eq!(block.loop_wrap, None);
        assert_eq!(transport.position_tick(), 192);
        assert!(transport.set_loop(0, 0).is_err());
        transport.set_loop_enabled(true).unwrap();
        assert!(transport.loop_points().is_enabled());
        transport.set_loop_enabled(false).unwrap();
    }

    #[test]
    fn a_tempo_change_keeps_the_musical_position() {
        let mut transport = transport();
        transport.play();
        transport.advance(24_000);
        assert_eq!(transport.position_tick(), 96);
        transport.set_tempo_at(96, 60.0).unwrap();
        transport.advance(24_000);
        assert_eq!(transport.position_tick(), 144);
    }
}
