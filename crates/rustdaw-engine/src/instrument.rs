//! A simple sine-wave instrument for the engine note path.
//!
//! `Engine` sends scheduled note events to its `Instrument` and renders the
//! instrument after the lanes. `SineInstrument` keeps one oscillator per
//! active note. The oscillator starts at phase zero on note-on and stops at
//! note-off. It has a straight gate, no envelope, and it adds the same mono
//! signal to every output channel.
//!
//! This is a model for the note-to-audio boundary, not a reference class.
//! See `06-core-engine.md` section 3.

use std::f64::consts::TAU;

use crate::buffer::AudioBlock;
use crate::notes::{NoteEvent, NoteEventKind};
use crate::EngineError;

/// Default gain for a sine voice.
pub const DEFAULT_GAIN: f32 = 0.2;

/// A note sink that renders sine waves into the engine block.
pub struct SineInstrument {
    sample_rate: f64,
    gain: f64,
    voices: Vec<Voice>,
    pending: Vec<(usize, NoteEvent)>,
}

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
        Ok(Self {
            sample_rate: f64::from(sample_rate),
            gain: f64::from(DEFAULT_GAIN),
            voices: Vec::with_capacity(16),
            pending: Vec::with_capacity(16),
        })
    }

    /// Output gain, clamped to `0.0..=1.0`.
    pub fn set_gain(&mut self, gain: f32) {
        self.gain = f64::from(gain.clamp(0.0, 1.0));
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
                let frequency = 440.0 * 2.0_f64.powf((f64::from(event.key) - 69.0) / 12.0);
                self.voices.push(Voice {
                    key: event.key,
                    note_id: event.note_id,
                    phase: 0.0,
                    step: TAU * frequency / self.sample_rate,
                    amplitude: f64::from(event.velocity.min(127)) / 127.0,
                });
            }
            NoteEventKind::Off => {
                if event.note_id != 0 {
                    self.voices.retain(|voice| voice.note_id != event.note_id);
                } else {
                    self.voices.retain(|voice| voice.key != event.key);
                }
            }
        }
    }
}

impl Instrument for SineInstrument {
    fn note(&mut self, event: &NoteEvent, offset: usize) {
        self.pending.push((offset, *event));
    }

    fn render(&mut self, output: &mut AudioBlock) -> Result<(), EngineError> {
        let frames = output.frames();
        let channels = output.channels();
        let mut index = 0;
        for frame in 0..frames {
            while index < self.pending.len() && self.pending[index].0 == frame {
                let event = self.pending[index].1;
                self.apply(&event);
                index += 1;
            }
            if self.voices.is_empty() {
                continue;
            }
            let mut sample = 0.0;
            for voice in &mut self.voices {
                sample += voice.phase.sin() * voice.amplitude;
                voice.phase += voice.step;
                if voice.phase >= TAU {
                    voice.phase -= TAU;
                }
            }
            let sample = (sample * self.gain) as f32;
            for channel in 0..channels {
                output.channel_mut(channel)[frame] += sample;
            }
        }
        self.pending.clear();
        Ok(())
    }
}

/// An instrument that the engine drives with scheduled notes.
///
/// `note` runs on the render thread before the lanes render. `render` runs
/// after the lanes and adds the instrument output to the block.
pub trait Instrument: Send {
    /// Receive one note event at a block offset.
    fn note(&mut self, event: &NoteEvent, offset: usize);
    /// Add this block's audio to the output.
    fn render(&mut self, output: &mut AudioBlock) -> Result<(), EngineError>;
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
}
