//! Live playback session: engine, transport, loop re-arm and metronome.
//!
//! The session owns the engine and renders from the CPAL callback. A
//! `SessionHandle` sends play and stop with atomics, so the audio thread never
//! locks. The session schedules one loop pass ahead. When the transport wraps,
//! the next pass is already in the engine queue, so its notes restart at the
//! loop boundary without a gap.
//!
//! The click is mixed after the engine block and delayed by the engine
//! latency, so it stays with the instrument output. Play/stop gates the
//! engine: a stopped session clears the block, and a new play seeks back to
//! the launch tick and rebuilds the note schedule.
//!
//! See `docs/re-notes/11-transport-project.md` sections 1, 3 and 4.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;

use rustdaw_engine::{AudioBlock, Engine, NoteEvent, NoteEventKind};
use rustdaw_playlist::TimeSigMap;
use rustdaw_sequencer::pattern::{Arrangement, PatternBank};
use rustdaw_sequencer::playback::PlaybackScheduler;
use rustdaw_sequencer::tempo::TempoMap;
use rustdaw_sequencer::{Tick, BAR_TICKS};

use crate::metronome::ClickVoice;
use crate::transport::{Transport, TransportBlock};
use crate::ProjectError;

const STATE_STOPPED: u8 = 0;
const STATE_PLAYING: u8 = 1;

/// Lock-free control for a session that runs on the audio thread.
#[derive(Clone, Debug)]
pub struct SessionHandle {
    state: Arc<AtomicU8>,
}

impl SessionHandle {
    /// Ask the session to play.
    pub fn play(&self) {
        self.state.store(STATE_PLAYING, Ordering::Relaxed);
    }

    /// Ask the session to stop at its launch tick.
    pub fn stop(&self) {
        self.state.store(STATE_STOPPED, Ordering::Relaxed);
    }

    /// True when the last request was play.
    pub fn is_playing(&self) -> bool {
        self.state.load(Ordering::Relaxed) == STATE_PLAYING
    }
}

/// One engine, transport and metronome for live playback.
pub struct PlaybackSession {
    engine: Engine,
    scheduler: PlaybackScheduler,
    transport: Transport,
    click: ClickVoice,
    bank: PatternBank,
    arrangement: Arrangement,
    state: Arc<AtomicU8>,
    running: bool,
    pass: u64,
    next_note_id: u64,
    end_tick: Tick,
    latency: u64,
}

impl PlaybackSession {
    /// Build a stopped session. Routing starts before the device opens.
    pub fn new(
        mut engine: Engine,
        bank: PatternBank,
        arrangement: Arrangement,
        tempo: TempoMap,
    ) -> Result<Self, ProjectError> {
        let config = engine.config();
        let bpm = tempo
            .points()
            .first()
            .map(|point| point.bpm)
            .unwrap_or(120.0);
        let mut transport = Transport::new(config.sample_rate, bpm)?;
        transport.set_tempo_map(tempo.clone());
        transport.set_time_signature_map(TimeSigMap::default());
        let scheduler = PlaybackScheduler::new(config.sample_rate, tempo)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        engine
            .start_routing()
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        let latency = u64::from(engine.latency());
        let end_tick = arrangement
            .clips()
            .iter()
            .map(|clip| clip.end())
            .max()
            .unwrap_or(4 * BAR_TICKS)
            .max(1);
        let click = ClickVoice::new(config.sample_rate)?;
        Ok(Self {
            engine,
            scheduler,
            transport,
            click,
            bank,
            arrangement,
            state: Arc::new(AtomicU8::new(STATE_STOPPED)),
            running: false,
            pass: 0,
            next_note_id: 1,
            end_tick,
            latency,
        })
    }

    /// A handle that another thread can use to play or stop.
    pub fn handle(&self) -> SessionHandle {
        SessionHandle {
            state: Arc::clone(&self.state),
        }
    }

    /// The transport, for position and state.
    pub const fn transport(&self) -> &Transport {
        &self.transport
    }

    /// Metronome settings, for live level or enable changes.
    pub fn metronome_mut(&mut self) -> &mut crate::Metronome {
        self.transport.metronome_mut()
    }

    /// Set and enable the loop. Stop before changing it.
    pub fn set_loop(&mut self, start: Tick, end: Tick) -> Result<(), ProjectError> {
        if self.running {
            return Err(ProjectError::Transport(
                "stop before changing the loop".to_string(),
            ));
        }
        self.transport.set_loop(start, end)
    }

    /// Enable or disable the loop. Stop before changing it.
    pub fn set_loop_enabled(&mut self, enabled: bool) -> Result<(), ProjectError> {
        if self.running {
            return Err(ProjectError::Transport(
                "stop before changing the loop".to_string(),
            ));
        }
        self.transport.set_loop_enabled(enabled)
    }

    /// Render one device block. The callback calls this on the audio thread.
    pub fn render(&mut self, output: &mut AudioBlock) -> Result<(), ProjectError> {
        output.clear();
        let wanted = self.state.load(Ordering::Relaxed) == STATE_PLAYING;
        if !wanted {
            if self.running {
                self.running = false;
                self.transport.stop();
                self.reset_engine();
            }
            return Ok(());
        }
        if !self.running {
            self.start()?;
        }
        let block = self.transport.advance(output.frames());
        self.engine
            .render_next(output)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        self.mix_clicks(output, &block)?;
        if block.loop_wrap.is_some() {
            self.pass = self.pass.saturating_add(1);
            self.schedule_pass(self.pass + 1)?;
        }
        Ok(())
    }

    fn start(&mut self) -> Result<(), ProjectError> {
        self.running = true;
        if self.transport.loop_points().is_enabled()
            && self.transport.position_tick() >= self.transport.loop_points().end()
        {
            self.transport
                .set_position(self.transport.loop_points().start())?;
        }
        self.transport.play();
        self.reset_engine();
        self.pass = 0;
        if self.transport.loop_points().is_enabled() {
            let loop_end = self.transport.loop_points().end();
            let start = self.transport.position_tick();
            self.schedule_range(start, loop_end, 0)?;
            self.schedule_pass(1)?;
        } else {
            let start = self.transport.position_tick();
            self.schedule_range(start, self.end_tick.max(start + 1), 0)?;
        }
        Ok(())
    }

    fn reset_engine(&mut self) {
        let sample = self
            .transport
            .sample_at_tick(self.transport.position_tick());
        self.engine.seek_playback(sample);
        self.click.reset();
        self.next_note_id = 1;
        self.pass = 0;
    }

    /// Put one loop pass in the engine queue. Pass zero is the first, partial
    /// pass from the play position. A later pass is offset by a whole loop.
    fn schedule_pass(&mut self, pass: u64) -> Result<(), ProjectError> {
        if !self.transport.loop_points().is_enabled() {
            return Ok(());
        }
        let start = self.transport.loop_points().start();
        let end = self.transport.loop_points().end();
        let offset = i64::try_from(pass)
            .ok()
            .and_then(|pass| pass.checked_mul(self.transport.loop_points().length()))
            .ok_or_else(|| ProjectError::Transport("loop pass is too long".to_string()))?;
        self.schedule_range(start, end, offset)
    }

    fn schedule_range(&mut self, start: Tick, end: Tick, offset: Tick) -> Result<(), ProjectError> {
        if end <= start {
            return Ok(());
        }
        let events = self
            .arrangement
            .events(&self.bank, start, end)
            .map_err(|error| ProjectError::Transport(error.to_string()))?;
        for event in events {
            let content_end = event.tick.saturating_add(event.length).min(end);
            let on_tick = event.tick.saturating_add(offset);
            let off_tick = content_end.saturating_add(offset);
            let on_sample = self.scheduler.sample_at(on_tick);
            let off_sample = self.scheduler.sample_at(off_tick).max(on_sample + 1);
            let note = NoteEvent {
                kind: NoteEventKind::On,
                tick: on_tick,
                track: event.track,
                pattern: event.pattern,
                key: event.key,
                velocity: event.velocity,
                pan: event.pan,
                pitch: event.pitch,
                slide: event.slide,
                porta: event.porta,
                note_id: self.next_note_id,
            };
            self.next_note_id = self.next_note_id.saturating_add(1);
            self.engine
                .schedule_note(on_sample, note)
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
            self.engine
                .schedule_note(
                    off_sample,
                    NoteEvent {
                        kind: NoteEventKind::Off,
                        velocity: 0,
                        ..note
                    },
                )
                .map_err(|error| ProjectError::Transport(error.to_string()))?;
        }
        Ok(())
    }

    fn mix_clicks(
        &mut self,
        output: &mut AudioBlock,
        block: &TransportBlock,
    ) -> Result<(), ProjectError> {
        if !self.transport.metronome().is_enabled() {
            return Ok(());
        }
        let pre_end = if block.loop_wrap.is_some() {
            self.transport.loop_points().end() as f64
        } else {
            block.end_tick
        };
        self.queue_clicks(block.start_tick, pre_end, 0);
        if let Some(wrap) = block.loop_wrap {
            self.queue_clicks(wrap.tick as f64, block.end_tick, wrap.frame_offset);
        }
        self.click
            .render(output)
            .map_err(|error| ProjectError::Transport(error.to_string()))
    }

    fn queue_clicks(&mut self, from: f64, to: f64, base: u64) {
        if to <= from {
            return;
        }
        let from_tick = from.floor() as Tick;
        let to_tick = to.ceil() as Tick;
        let seconds_per_tick = self.transport.seconds_per_tick_at(from);
        let clicks =
            self.transport
                .metronome()
                .clicks(self.transport.time_signature(), from_tick, to_tick);
        for click in clicks {
            let offset = base as i64
                + ((click.tick as f64 - from)
                    * seconds_per_tick
                    * f64::from(self.transport.sample_rate()))
                .round() as i64
                + self.latency as i64;
            if offset < 0 {
                continue;
            }
            let gain = self.transport.metronome().gain(click.accent);
            self.click.queue(click, offset as usize, gain);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustdaw_engine::graph::Constant;
    use rustdaw_engine::{DeviceConfig, Lane, LaneSet, SineInstrument};
    use rustdaw_sequencer::note::Note;
    use rustdaw_sequencer::pattern::Clip;

    const RATE: u32 = 48_000;
    const FRAMES: usize = 512;

    fn config() -> DeviceConfig {
        DeviceConfig::new(RATE, 1, FRAMES).unwrap()
    }

    fn make_session(with_note: bool) -> PlaybackSession {
        let mut lanes = LaneSet::new(1, FRAMES).unwrap();
        let mut lane = Lane::new("silent", 1, FRAMES).unwrap();
        lane.add(Constant::new(0.0)).unwrap();
        lanes.add(lane).unwrap();
        let mut engine = Engine::new(config(), lanes, 1).unwrap();
        engine
            .set_channel_instrument(0, SineInstrument::new(RATE).unwrap())
            .unwrap();
        let mut bank = PatternBank::new();
        let mut arrangement = Arrangement::new(1).unwrap();
        if with_note {
            let id = bank.create("loop", 1).unwrap();
            bank.get_mut(id)
                .unwrap()
                .notes
                .add(Note::new(60, 0, 24).unwrap())
                .unwrap();
            arrangement
                .add_clip(Clip::new(id, 0, 0, 48, 0).unwrap())
                .unwrap();
        }
        PlaybackSession::new(engine, bank, arrangement, TempoMap::new(120.0).unwrap()).unwrap()
    }

    fn peak(block: &AudioBlock) -> f32 {
        block
            .channel(0)
            .iter()
            .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
    }

    #[test]
    fn stopped_is_silent_and_play_and_stop_gate_the_engine() {
        let mut session = make_session(true);
        let handle = session.handle();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        assert_eq!(peak(&block), 0.0);

        handle.play();
        let mut heard = 0.0_f32;
        for _ in 0..4 {
            session.render(&mut block).unwrap();
            heard = heard.max(peak(&block));
        }
        assert!(heard > 0.01);

        handle.stop();
        session.render(&mut block).unwrap();
        assert_eq!(peak(&block), 0.0);
        assert!(!session.transport().is_running());
        assert_eq!(session.transport().position_tick(), 0);

        handle.play();
        session.render(&mut block).unwrap();
        assert!(peak(&block) > 0.01);
    }

    #[test]
    fn the_metronome_mixes_a_click_after_the_engine_block() {
        let mut session = make_session(false);
        let handle = session.handle();
        session.metronome_mut().set_enabled(true);
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        assert!(peak(&block) > 0.1);

        let mut quiet = make_session(false);
        quiet.metronome_mut().set_enabled(false);
        let quiet_handle = quiet.handle();
        quiet_handle.play();
        quiet.render(&mut block).unwrap();
        assert_eq!(peak(&block), 0.0);
    }

    #[test]
    fn notes_rearm_after_a_loop_wrap() {
        let mut session = make_session(true);
        session.set_loop(0, 48).unwrap();
        let handle = session.handle();
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        let mut late = 0.0_f32;
        for index in 0..30 {
            session.render(&mut block).unwrap();
            if index >= 24 {
                late = late.max(peak(&block));
            }
        }
        assert!(late > 0.01, "the second loop pass was silent");
        assert!(session.pass >= 1);
    }

    #[test]
    fn a_loop_change_is_refused_while_running() {
        let mut session = make_session(false);
        assert!(session.set_loop(0, 96).is_ok());
        let handle = session.handle();
        handle.play();
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        session.render(&mut block).unwrap();
        assert!(session.set_loop(0, 48).is_err());
        assert!(session.set_loop_enabled(false).is_err());
    }
}
