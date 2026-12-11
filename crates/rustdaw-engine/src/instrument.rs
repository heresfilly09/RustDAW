//! A simple sine-wave instrument for the engine note path.
//!
//! `Engine` sends scheduled note events to its `Instrument` and renders the
//! instrument after the lanes. `SineInstrument` keeps one oscillator per
//! active note. The oscillator starts at phase zero on note-on and stops at
//! note-off. It has a straight gate, no envelope, and it adds the same mono
//! signal to every output channel.
//!
//! Storage is fixed, so the note and render calls do not allocate. The voice
//! and pending-event limits drop extra events; a dense block can lose a note.
//! The mixed signal is clamped to `-1.0..=1.0`.
//!
//! This is a model for the note-to-audio boundary, not a reference class.
//! See `06-core-engine.md` section 3.

use std::f64::consts::TAU;

use crate::buffer::AudioBlock;
use crate::notes::{NoteEvent, NoteEventKind};
use crate::EngineError;

/// Default gain for a sine voice.
pub const DEFAULT_GAIN: f32 = 0.2;

/// Maximum voices that can sound at once.
pub const MAX_VOICES: usize = 32;

/// Maximum note events that one block can hold.
pub const MAX_PENDING: usize = 128;

/// A simple sine instrument that renders into the engine block.
pub struct SineInstrument {
    sample_rate: f64,
    gain: f64,
    voices: [Option<Voice>; MAX_VOICES],
    pending: [Option<(usize, NoteEvent)>; MAX_PENDING],
    pending_len: usize,
}

#[derive(Clone, Copy)]
struct Voice {
    key: u8,
    note_id: u64,
    phase: f64,
    step: f64,
    amplitude: f64,
}

impl SineInstrument {
    /// Build an instrument for a sample rate. The rate range matches the
    /// device range.
    pub fn new(sample_rate: u32) -> Result<Self, EngineError> {
        if !(8_000..=384_000).contains(&sample_rate) {
            return Err(EngineError::InvalidDeviceConfig(format!(
                "sample rate {sample_rate} is outside 8000..=384000"
            )));
        }
        Ok(Self::at_rate(sample_rate))
    }

    /// Build at a rate that the device config already validated.
    pub(crate) fn at_rate(sample_rate: u32) -> Self {
        Self {
            sample_rate: f64::from(sample_rate),
            gain: f64::from(DEFAULT_GAIN),
            voices: [None; MAX_VOICES],
            pending: [None; MAX_PENDING],
            pending_len: 0,
        }
    }

    /// Output gain, clamped to `0.0..=1.0`. A non-finite value is ignored.
    pub fn set_gain(&mut self, gain: f32) {
        if gain.is_finite() {
            self.gain = f64::from(gain.clamp(0.0, 1.0));
        }
    }

    /// Current output gain.
    pub fn gain(&self) -> f32 {
        self.gain as f32
    }

    fn apply(&mut self, event: &NoteEvent) {
        match event.kind {
            NoteEventKind::On => {
                if event.key >= 128 || event.velocity == 0 {
                    return;
                }
                let Some(slot) = self.voices.iter_mut().find(|slot| slot.is_none()) else {
                    return;
                };
                let frequency = 440.0 * 2.0_f64.powf((f64::from(event.key) - 69.0) / 12.0);
                *slot = Some(Voice {
                    key: event.key,
                    note_id: event.note_id,
                    phase: 0.0,
                    step: TAU * frequency / self.sample_rate,
                    amplitude: f64::from(event.velocity.min(127)) / 127.0,
                });
            }
            NoteEventKind::Off => {
                for slot in &mut self.voices {
                    let matches = slot.as_ref().is_some_and(|voice| {
                        if event.note_id != 0 {
                            voice.note_id == event.note_id
                        } else {
                            voice.key == event.key
                        }
                    });
                    if matches {
                        *slot = None;
                    }
                }
            }
        }
    }
}

impl Instrument for SineInstrument {
    fn reset(&mut self) {
        self.voices = [None; MAX_VOICES];
        self.pending = [None; MAX_PENDING];
        self.pending_len = 0;
    }

    fn note(&mut self, event: &NoteEvent, offset: usize) {
        if self.pending_len == MAX_PENDING {
            return;
        }
        self.pending[self.pending_len] = Some((offset, *event));
        self.pending_len += 1;
    }

    fn render(&mut self, output: &mut AudioBlock) -> Result<(), EngineError> {
        let frames = output.frames();
        let channels = output.channels();
        let mut index = 0;
        for frame in 0..frames {
            while index < self.pending_len {
                let Some((offset, event)) = self.pending[index] else {
                    break;
                };
                if offset != frame {
                    break;
                }
                self.apply(&event);
                index += 1;
            }
            let mut sample = 0.0;
            for voice in self.voices.iter_mut().flatten() {
                sample += voice.phase.sin() * voice.amplitude;
                voice.phase += voice.step;
                if voice.phase >= TAU {
                    voice.phase -= TAU;
                }
            }
            if sample == 0.0 {
                continue;
            }
            let sample = (sample * self.gain).clamp(-1.0, 1.0) as f32;
            for channel in 0..channels {
                output.channel_mut(channel)[frame] += sample;
            }
        }
        self.pending = [None; MAX_PENDING];
        self.pending_len = 0;
        Ok(())
    }
}

impl Instrument for Box<dyn Instrument> {
    fn note(&mut self, event: &NoteEvent, offset: usize) {
        self.as_mut().note(event, offset);
    }

    fn render(&mut self, output: &mut AudioBlock) -> Result<(), EngineError> {
        self.as_mut().render(output)
    }

    fn latency(&self) -> u32 {
        self.as_ref().latency()
    }

    fn reset(&mut self) {
        self.as_mut().reset();
    }
}

/// An instrument that the engine drives with scheduled notes.
///
/// `note` runs on the render thread before the lanes render. `render` runs
/// into a block that the engine owns and then aligns with the lanes. Both
/// calls must not allocate.
pub trait Instrument: Send {
    /// Receive one note event at a block offset.
    fn note(&mut self, event: &NoteEvent, offset: usize);
    /// Render this block's audio into a cleared output block.
    fn render(&mut self, output: &mut AudioBlock) -> Result<(), EngineError>;
    /// Delay this instrument adds before its audio reaches the output.
    ///
    /// The engine delays every other input by the difference, so an insert
    /// chain stays aligned with the lanes. Plain instruments return zero.
    fn latency(&self) -> u32 {
        0
    }

    /// Stop every voice and drop queued events. A stop or seek calls this on
    /// the audio thread, so it must not allocate.
    fn reset(&mut self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(kind: NoteEventKind, key: u8, note_id: u64) -> NoteEvent {
        NoteEvent {
            kind,
            tick: 0,
            track: 0,
            pattern: 1,
            key,
            velocity: 127,
            pan: 0,
            pitch: 0.0,
            slide: false,
            porta: false,
            note_id,
        }
    }

    #[test]
    fn sine_starts_and_stops_at_block_offsets() {
        let mut instrument = SineInstrument::new(48_000).unwrap();
        instrument.set_gain(0.5);
        instrument.note(&note(NoteEventKind::On, 69, 1), 2);
        let mut block = AudioBlock::new(1, 8).unwrap();
        instrument.render(&mut block).unwrap();

        assert_eq!(&block.channel(0)[..2], &[0.0, 0.0]);
        let step = TAU * 440.0 / 48_000.0;
        for (index, sample) in block.channel(0)[2..].iter().enumerate() {
            let expected = (index as f64 * step).sin() as f32 * 0.5;
            assert!((sample - expected).abs() < 1e-5);
        }

        instrument.note(&note(NoteEventKind::Off, 69, 1), 3);
        let mut next = AudioBlock::new(1, 8).unwrap();
        instrument.render(&mut next).unwrap();
        assert!(next.channel(0)[0] != 0.0);
        assert_eq!(&next.channel(0)[3..], &[0.0; 5]);
    }

    #[test]
    fn sine_mixes_into_every_channel() {
        let mut instrument = SineInstrument::new(48_000).unwrap();
        instrument.set_gain(0.5);
        instrument.note(&note(NoteEventKind::On, 69, 1), 0);
        let mut block = AudioBlock::filled(2, 8, 0.25).unwrap();
        instrument.render(&mut block).unwrap();

        assert_eq!(block.channel(0)[0], 0.25);
        assert_ne!(block.channel(0)[1], 0.25);
        assert_eq!(block.channel(0), block.channel(1));
    }

    #[test]
    fn sine_clips_and_ignores_a_bad_gain() {
        let mut instrument = SineInstrument::new(48_000).unwrap();
        instrument.set_gain(0.4);
        instrument.set_gain(f32::NAN);
        assert_eq!(instrument.gain(), 0.4);
        instrument.set_gain(1.0);
        for id in 0..MAX_VOICES as u64 {
            instrument.note(&note(NoteEventKind::On, 69, id), 0);
        }
        let mut block = AudioBlock::new(1, 64).unwrap();
        instrument.render(&mut block).unwrap();
        assert!(block.channel(0).iter().all(|sample| sample.abs() <= 1.0));
        assert!(block.channel(0).contains(&1.0));
    }
}
