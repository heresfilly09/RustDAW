//! The tempo map.
//!
//! `TTempoMap` is 104 B with 15 slots in unit `LiveRecDefines`. Its insert
//! body at `0xEC6100` keeps 44-byte records: start tick at `+0`, tempo in
//! beats per minute at `+4`, milliseconds per tick at `+0x0C` as
//! `60000 / (bpm * 96)`, seconds accumulated at `+0x1C`, and a second
//! accumulator at `+0x24`. The PPQ value 96 is read through the global pointer
//! at `0x11D7B40`.
//!
//! See `08-sequencer.md` section 1.

use crate::{SequencerError, Tick, PPQ};

const MS_PER_MINUTE: f64 = 60_000.0;

/// One tempo change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TempoPoint {
    /// Start tick.
    pub tick: Tick,
    /// Tempo in beats per minute.
    pub bpm: f64,
}

/// A sorted tempo map. The first point gives the tempo before it too.
#[derive(Clone, Debug, PartialEq)]
pub struct TempoMap {
    points: Vec<TempoPoint>,
}

impl TempoMap {
    /// Start a map with one point at tick zero.
    pub fn new(bpm: f64) -> Result<Self, SequencerError> {
        check_tempo(bpm)?;
        Ok(Self {
            points: vec![TempoPoint { tick: 0, bpm }],
        })
    }

    /// All points in tick order.
    pub fn points(&self) -> &[TempoPoint] {
        &self.points
    }

    /// Add a tempo change. A second change at the same tick replaces the
    /// first.
    pub fn add(&mut self, tick: Tick, bpm: f64) -> Result<(), SequencerError> {
        if tick < 0 {
            return Err(SequencerError::InvalidTick(tick));
        }
        check_tempo(bpm)?;
        match self.points.binary_search_by_key(&tick, |point| point.tick) {
            Ok(index) => self.points[index].bpm = bpm,
            Err(index) => self.points.insert(index, TempoPoint { tick, bpm }),
        }
        Ok(())
    }

    /// Tempo at a tick. Before the first point the first tempo holds.
    pub fn bpm_at(&self, tick: Tick) -> f64 {
        let index = self.points.partition_point(|point| point.tick <= tick);
        if index == 0 {
            self.points[0].bpm
        } else {
            self.points[index - 1].bpm
        }
    }

    /// Milliseconds for one tick at a given tempo.
    pub fn ms_per_tick_at(&self, tick: Tick) -> f64 {
        ms_per_tick(self.bpm_at(tick))
    }

    /// Tick position for a time in milliseconds. The inverse of
    /// `ticks_to_ms`; a time before zero maps to tick zero.
    pub fn tick_at_ms(&self, ms: f64) -> f64 {
        if !ms.is_finite() || ms <= 0.0 {
            return 0.0;
        }
        let mut cursor: Tick = 0;
        let mut elapsed = 0.0;
        let mut bpm = self.points[0].bpm;
        for point in &self.points {
            if point.tick > cursor {
                let segment = (point.tick - cursor) as f64 * ms_per_tick(bpm);
                if elapsed + segment >= ms {
                    return cursor as f64 + (ms - elapsed) / ms_per_tick(bpm);
                }
                elapsed += segment;
                cursor = point.tick;
            }
            bpm = point.bpm;
        }
        cursor as f64 + (ms - elapsed) / ms_per_tick(bpm)
    }

    /// Whole tick at a time in milliseconds, rounded down.
    pub fn tick_at_ms_floor(&self, ms: f64) -> Tick {
        self.tick_at_ms(ms).floor() as Tick
    }

    /// Milliseconds from tick zero to a tick.
    pub fn ticks_to_ms(&self, tick: Tick) -> f64 {
        if tick <= 0 {
            return 0.0;
        }
        let mut total = 0.0;
        let mut cursor: Tick = 0;
        let mut bpm = self.points[0].bpm;
        for point in &self.points {
            if point.tick > tick {
                break;
            }
            if point.tick > cursor {
                total += (point.tick - cursor) as f64 * ms_per_tick(bpm);
                cursor = point.tick;
            }
            bpm = point.bpm;
        }
        if tick > cursor {
            total += (tick - cursor) as f64 * ms_per_tick(bpm);
        }
        total
    }
}

fn check_tempo(bpm: f64) -> Result<(), SequencerError> {
    if !bpm.is_finite() || bpm <= 0.0 {
        return Err(SequencerError::InvalidTempo(bpm));
    }
    Ok(())
}

fn ms_per_tick(bpm: f64) -> f64 {
    MS_PER_MINUTE / (bpm * PPQ as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_tempo_maps_120_bpm() {
        let map = TempoMap::new(120.0).unwrap();
        assert_eq!(map.points().len(), 1);
        assert!((map.ms_per_tick_at(0) - 5.208_333).abs() < 1e-5);
        assert!((map.ticks_to_ms(96) - 500.0).abs() < 1e-9);
        assert_eq!(map.ticks_to_ms(0), 0.0);
        assert_eq!(map.ticks_to_ms(-1), 0.0);
        assert_eq!(map.bpm_at(999), 120.0);
    }

    #[test]
    fn tempo_change_splits_the_timeline() {
        let mut map = TempoMap::new(120.0).unwrap();
        map.add(96, 60.0).unwrap();
        assert_eq!(map.points().len(), 2);
        assert_eq!(map.bpm_at(95), 120.0);
        assert_eq!(map.bpm_at(96), 60.0);
        assert!((map.ticks_to_ms(96) - 500.0).abs() < 1e-9);
        assert!((map.ticks_to_ms(192) - 1500.0).abs() < 1e-9);
    }

    #[test]
    fn a_point_before_zero_is_refused_and_duplicates_replace() {
        let mut map = TempoMap::new(90.0).unwrap();
        assert_eq!(map.add(-1, 100.0), Err(SequencerError::InvalidTick(-1)));
        map.add(0, 120.0).unwrap();
        assert_eq!(map.points().len(), 1);
        assert_eq!(map.bpm_at(0), 120.0);
        map.add(48, 60.0).unwrap();
        map.add(48, 240.0).unwrap();
        assert_eq!(map.points().len(), 2);
        assert_eq!(map.bpm_at(48), 240.0);
    }

    #[test]
    fn a_bad_tempo_is_refused() {
        assert_eq!(TempoMap::new(0.0), Err(SequencerError::InvalidTempo(0.0)));
        assert!(TempoMap::new(f64::NAN).is_err());
        let mut map = TempoMap::new(120.0).unwrap();
        assert!(map.add(0, -1.0).is_err());
    }

    #[test]
    fn milliseconds_map_back_to_ticks() {
        let map = TempoMap::new(120.0).unwrap();
        assert_eq!(map.tick_at_ms(0.0), 0.0);
        assert_eq!(map.tick_at_ms(-10.0), 0.0);
        assert!((map.tick_at_ms(500.0) - 96.0).abs() < 1e-9);
        assert!((map.tick_at_ms(250.0) - 48.0).abs() < 1e-9);
        assert_eq!(map.tick_at_ms_floor(260.0), 49);
    }

    #[test]
    fn the_inverse_follows_tempo_changes() {
        let mut map = TempoMap::new(120.0).unwrap();
        map.add(96, 60.0).unwrap();
        assert!((map.tick_at_ms(500.0) - 96.0).abs() < 1e-9);
        assert!((map.tick_at_ms(1_500.0) - 192.0).abs() < 1e-9);
        assert!((map.tick_at_ms(1_000.0) - 144.0).abs() < 1e-9);
        assert!((map.tick_at_ms(map.ticks_to_ms(240)) - 240.0).abs() < 1e-9);
    }

    #[test]
    fn a_late_first_point_holds_backwards() {
        let mut map = TempoMap::new(120.0).unwrap();
        map.points.clear();
        map.points.push(TempoPoint {
            tick: 48,
            bpm: 60.0,
        });
        assert_eq!(map.bpm_at(0), 60.0);
        assert!((map.ticks_to_ms(48) - 500.0).abs() < 1e-9);
    }
}
