//! Metronome click grid and click voice.
//!
//! The reference strings in the preserved PE triage do not name a metronome
//! class. The transport button unit is `MyTransBtn`, and the clock units hold
//! the tempo map; the click itself is not in the recovered string categories.
//! The model therefore follows the tempo and time-signature maps: one click per
//! beat, an accent on the first beat of every bar, and a signature change
//! starts a new bar. That rule is a model, not a recovered field layout.
//!
//! `ClickVoice` is a short decaying sine burst. The accent is higher and
//! louder. Both the grid and the voice keep fixed storage, so a render call
//! does not allocate.
//!
//! See `docs/re-notes/11-transport-project.md` section 3.

use rustdaw_engine::{AudioBlock, EngineError};
use rustdaw_playlist::TimeSigMap;
use rustdaw_sequencer::Tick;

use crate::ProjectError;

/// Default click level in dB.
pub const DEFAULT_LEVEL_DB: f32 = -6.0;

/// Default accent level in dB.
pub const DEFAULT_ACCENT_DB: f32 = -3.0;

/// Click length in milliseconds.
pub const CLICK_MS: f32 = 35.0;

/// One click on the beat grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Click {
    /// Tick of the click.
    pub tick: Tick,
    /// True on the first beat of a bar.
    pub accent: bool,
}

/// Metronome settings and the beat grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metronome {
    enabled: bool,
    level_db: f32,
    accent_level_db: f32,
    count_in_bars: u32,
}

impl Default for Metronome {
    fn default() -> Self {
        Self {
            enabled: false,
            level_db: DEFAULT_LEVEL_DB,
            accent_level_db: DEFAULT_ACCENT_DB,
            count_in_bars: 0,
        }
    }
}

impl Metronome {
    /// Build a disabled metronome with the default levels.
    pub fn new() -> Self {
        Self::default()
    }

    /// True when the click is audible.
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Turn the click on or off.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
    }

    /// Normal click level in dB.
    pub const fn level_db(&self) -> f32 {
        self.level_db
    }

    /// Accent click level in dB.
    pub const fn accent_level_db(&self) -> f32 {
        self.accent_level_db
    }

    /// Set the two levels. Both must be finite and in `-60.0..=0.0`.
    pub fn set_levels(&mut self, level_db: f32, accent_db: f32) -> Result<(), ProjectError> {
        for value in [level_db, accent_db] {
            if !value.is_finite() || !(-60.0..=0.0).contains(&value) {
                return Err(ProjectError::Transport(format!(
                    "metronome level {value} is outside -60..=0 dB"
                )));
            }
        }
        self.level_db = level_db;
        self.accent_level_db = accent_db;
        Ok(())
    }

    /// Bars played before recording starts.
    pub const fn count_in_bars(&self) -> u32 {
        self.count_in_bars
    }

    /// Set the count-in length. The limit is 8 bars.
    pub fn set_count_in_bars(&mut self, bars: u32) -> Result<(), ProjectError> {
        if bars > 8 {
            return Err(ProjectError::Transport(format!(
                "count-in {bars} is above 8 bars"
            )));
        }
        self.count_in_bars = bars;
        Ok(())
    }

    /// Linear gain for a normal or accent click.
    pub fn gain(&self, accent: bool) -> f32 {
        let db = if accent {
            self.accent_level_db
        } else {
            self.level_db
        };
        10.0_f32.powf(db / 20.0)
    }

    /// Clicks in `from..to`. A signature change starts a new bar.
    ///
    /// The range is inclusive at `from` and exclusive at `to`. A disabled
    /// metronome returns an empty list.
    pub fn clicks(&self, time_sig: &TimeSigMap, from: Tick, to: Tick) -> Vec<Click> {
        let mut clicks = Vec::new();
        self.for_each_click(time_sig, from, to, |click| clicks.push(click));
        clicks
    }

    /// Visit the clicks in `from..to` without allocating.
    ///
    /// The audio callback uses this path. The changes are already sorted by
    /// tick, so the visits are in tick order.
    pub fn for_each_click(
        &self,
        time_sig: &TimeSigMap,
        from: Tick,
        to: Tick,
        mut visit: impl FnMut(Click),
    ) {
        if !self.enabled || to <= from {
            return;
        }
        let changes = time_sig.changes();
        for (index, change) in changes.iter().enumerate() {
            let signature = change.signature;
            let step = signature.ticks_per_beat();
            if step <= 0 {
                continue;
            }
            let segment_end = changes
                .get(index + 1)
                .map(|next| next.tick)
                .unwrap_or(to)
                .min(to);
            if segment_end <= change.tick {
                continue;
            }
            let start = change.tick.max(from);
            if start >= segment_end {
                continue;
            }
            let beats = ((start - change.tick) + step - 1) / step;
            let mut beat = beats;
            let mut tick = change.tick + beat * step;
            while tick < segment_end && tick < to {
                if tick >= from {
                    visit(Click {
                        tick,
                        accent: beat.rem_euclid(i64::from(signature.numerator())) == 0,
                    });
                }
                beat += 1;
                tick += step;
            }
        }
    }

    /// Count-in clicks that lead into `start_tick`. They lie before
    /// `start_tick` and follow the signature in force there.
    pub fn count_in(&self, time_sig: &TimeSigMap, start_tick: Tick) -> Vec<Click> {
        if self.count_in_bars == 0 || start_tick <= 0 {
            return Vec::new();
        }
        let length = time_sig.length_for_bars(start_tick, self.count_in_bars);
        let from = (start_tick - length).max(0);
        self.clicks(time_sig, from, start_tick)
            .into_iter()
            .filter(|click| click.tick < start_tick)
            .collect()
    }
}

/// One short click voice with fixed storage.
pub struct ClickVoice {
    sample_rate: u32,
    pending: Option<(usize, Click, f32)>,
    phase: f32,
    step: f32,
    remaining: usize,
    total: usize,
    gain: f32,
}

impl ClickVoice {
    /// Build a silent voice at a sample rate.
    pub fn new(sample_rate: u32) -> Result<Self, ProjectError> {
        if !(8_000..=384_000).contains(&sample_rate) {
            return Err(ProjectError::InvalidSampleRate(sample_rate));
        }
        let total = ((sample_rate as f32 * CLICK_MS / 1_000.0).round() as usize).max(1);
        Ok(Self {
            sample_rate,
            pending: None,
            phase: 0.0,
            step: 0.0,
            remaining: 0,
            total,
            gain: 0.0,
        })
    }

    /// Queue one click at a frame offset. A later click in the same block
    /// replaces an earlier one, because clicks do not overlap at sane tempos.
    pub fn queue(&mut self, click: Click, offset: usize, gain: f32) {
        self.pending = Some((offset, click, gain.clamp(0.0, 1.0)));
    }

    /// True when a click can still sound.
    pub fn is_active(&self) -> bool {
        self.remaining > 0
    }

    /// Drop the queued click and stop the current click.
    pub fn reset(&mut self) {
        self.pending = None;
        self.remaining = 0;
    }

    /// Add the click audio to `output`.
    pub fn render(&mut self, output: &mut AudioBlock) -> Result<(), EngineError> {
        let frames = output.frames();
        let channels = output.channels();
        for frame in 0..frames {
            if let Some((offset, click, gain)) = self.pending.take() {
                if offset <= frame {
                    self.phase = 0.0;
                    self.step = std::f32::consts::TAU * if click.accent { 1_760.0 } else { 880.0 }
                        / self.sample_rate as f32;
                    self.remaining = self.total;
                    self.gain = gain;
                } else {
                    self.pending = Some((offset, click, gain));
                }
            }
            if self.remaining == 0 {
                continue;
            }
            let envelope = self.remaining as f32 / self.total as f32;
            let sample = self.phase.sin() * self.gain * envelope;
            for channel in 0..channels {
                output.channel_mut(channel)[frame] += sample;
            }
            self.phase += self.step;
            if self.phase >= std::f32::consts::TAU {
                self.phase -= std::f32::consts::TAU;
            }
            self.remaining -= 1;
        }
        if let Some((offset, click, gain)) = self.pending {
            self.pending = Some((offset.saturating_sub(frames), click, gain));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustdaw_playlist::TimeSignature;
    use rustdaw_sequencer::BAR_TICKS;

    fn common() -> Metronome {
        let mut metronome = Metronome::new();
        metronome.set_enabled(true);
        metronome
    }

    #[test]
    fn four_four_clicks_once_per_beat_and_accents_the_bar() {
        let map = TimeSigMap::default();
        let clicks = common().clicks(&map, 0, BAR_TICKS);
        assert_eq!(
            clicks,
            [
                Click {
                    tick: 0,
                    accent: true
                },
                Click {
                    tick: 96,
                    accent: false
                },
                Click {
                    tick: 192,
                    accent: false
                },
                Click {
                    tick: 288,
                    accent: false
                },
            ]
        );
    }

    #[test]
    fn a_signature_change_starts_a_new_accent() {
        let mut map = TimeSigMap::default();
        map.set(384, TimeSignature::new(3, 4).unwrap()).unwrap();
        let clicks = common().clicks(&map, 0, 384 + 3 * 96);
        let ticks: Vec<Tick> = clicks.iter().map(|click| click.tick).collect();
        assert_eq!(ticks, [0, 96, 192, 288, 384, 480, 576]);
        assert!(clicks[0].accent);
        assert!(!clicks[1].accent);
        assert!(clicks[4].accent);
        assert!(!clicks[5].accent);
    }

    #[test]
    fn a_range_is_clipped_and_a_disabled_click_is_silent() {
        let map = TimeSigMap::default();
        let clicks = common().clicks(&map, 100, 400);
        assert_eq!(
            clicks.iter().map(|click| click.tick).collect::<Vec<_>>(),
            [192, 288, 384]
        );
        assert!(!clicks[0].accent);
        assert!(clicks[2].accent);
        let mut metronome = common();
        metronome.set_enabled(false);
        assert!(metronome.clicks(&map, 0, BAR_TICKS).is_empty());
        assert!(common().clicks(&map, 96, 96).is_empty());
    }

    #[test]
    fn count_in_uses_whole_bars() {
        let mut metronome = common();
        metronome.set_count_in_bars(1).unwrap();
        let map = TimeSigMap::default();
        let clicks = metronome.count_in(&map, 384);
        assert_eq!(
            clicks.iter().map(|click| click.tick).collect::<Vec<_>>(),
            [0, 96, 192, 288]
        );
        assert!(clicks[0].accent);
        metronome.set_count_in_bars(0).unwrap();
        assert!(metronome.count_in(&map, 384).is_empty());
        assert!(metronome.set_count_in_bars(9).is_err());
    }

    #[test]
    fn levels_and_validation() {
        let mut metronome = Metronome::new();
        assert!(!metronome.is_enabled());
        assert!(metronome.set_levels(-6.0, -3.0).is_ok());
        assert!(metronome.set_levels(1.0, -3.0).is_err());
        assert!(metronome.set_levels(f32::NAN, -3.0).is_err());
        assert!(metronome.gain(true) > metronome.gain(false));
    }

    #[test]
    fn the_voice_starts_at_its_offset_and_decays() {
        let mut voice = ClickVoice::new(48_000).unwrap();
        let metronome = common();
        voice.queue(
            Click {
                tick: 0,
                accent: true,
            },
            4,
            metronome.gain(true),
        );
        let mut block = AudioBlock::new(1, 512).unwrap();
        voice.render(&mut block).unwrap();
        assert!(block.channel(0)[..4].iter().all(|sample| *sample == 0.0));
        assert!(block.channel(0)[4..]
            .iter()
            .any(|sample| sample.abs() > 0.0));
        let peak = |samples: &[f32]| {
            samples
                .iter()
                .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
        };
        assert!(peak(&block.channel(0)[480..]) < peak(&block.channel(0)[4..36]));
        assert!(voice.is_active());
    }

    #[test]
    fn a_click_beyond_the_block_is_carried_to_the_next_block() {
        let mut voice = ClickVoice::new(48_000).unwrap();
        voice.queue(
            Click {
                tick: 0,
                accent: false,
            },
            600,
            0.5,
        );
        let mut first = AudioBlock::new(1, 512).unwrap();
        voice.render(&mut first).unwrap();
        assert!(first.channel(0).iter().all(|sample| *sample == 0.0));
        let mut second = AudioBlock::new(1, 512).unwrap();
        voice.render(&mut second).unwrap();
        assert!(second.channel(0)[88..]
            .iter()
            .any(|sample| sample.abs() > 0.0));
    }

    #[test]
    fn the_accent_voice_is_louder_and_higher() {
        let mut voice = ClickVoice::new(48_000).unwrap();
        let metronome = common();
        let mut normal = AudioBlock::new(1, 32).unwrap();
        voice.queue(
            Click {
                tick: 0,
                accent: false,
            },
            0,
            metronome.gain(false),
        );
        voice.render(&mut normal).unwrap();
        let mut accent = AudioBlock::new(1, 32).unwrap();
        voice.queue(
            Click {
                tick: 0,
                accent: true,
            },
            0,
            metronome.gain(true),
        );
        voice.render(&mut accent).unwrap();
        let peak = |block: &AudioBlock| {
            block
                .channel(0)
                .iter()
                .fold(0.0_f32, |peak, sample| peak.max(sample.abs()))
        };
        assert!(peak(&accent) > peak(&normal));
        assert!(peak(&normal) > 0.0);
        assert!(ClickVoice::new(0).is_err());
    }
}
