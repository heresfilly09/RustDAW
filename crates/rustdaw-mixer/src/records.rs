//! Records owned by a mixer voice.
//!
//! `SendRecord` is the 0x24-byte record filled by `0x5CE230`. The five records
//! start at voice `+0xA8`. `RouteRecord` is the 0x30-byte record at `+0x2B0`
//! initialised by `0x5774F0`.

use crate::MixerError;

/// Number of send records in a voice.
pub const SEND_RECORD_COUNT: usize = 5;
/// Size of one send record.
pub const SEND_RECORD_SIZE: usize = 0x24;
/// First send record in the voice object.
pub const SEND_RECORD_BASE: usize = 0xA8;
/// Size of the route record at `+0x2B0`.
pub const ROUTE_RECORD_SIZE: usize = 0x30;

/// Input fields read by `0x5CE230` from the channel/source object.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendSource {
    /// Byte at source `+0x00`; bit 2 is tested.
    pub flags: u8,
    /// Source `+0x04`.
    pub gate: i32,
    /// Source `+0x0C`; compared with 100.
    pub selector: i32,
    /// Source `+0x58`.
    pub active: i32,
    /// Source `+0x5C`; selects state 2 or 3 when the gain is one.
    pub mode: i32,
    /// Source `+0x60`; copied to record `+0x08`.
    pub position: u32,
}

impl SendSource {
    /// Read the six fields that `0x5CE230` uses from one `0xA0` record.
    ///
    /// The records live at `TChanWAVSample + 0x170 + i*0xA0`; the base and
    /// stride are in `crate::chan_sample`. Missing bytes return `None`.
    pub fn from_record(record: &[u8]) -> Option<Self> {
        let word = |offset: usize| -> Option<u32> {
            Some(u32::from_le_bytes(
                record.get(offset..offset + 4)?.try_into().ok()?,
            ))
        };
        Some(Self {
            flags: *record.first()?,
            gate: word(0x04)? as i32,
            selector: word(0x0C)? as i32,
            active: word(0x58)? as i32,
            mode: word(0x5C)? as i32,
            position: word(0x60)?,
        })
    }

    /// A source that produces a zero-gain state-1 record.
    pub const fn silent() -> Self {
        Self {
            flags: 0,
            gate: 0,
            selector: 0,
            active: 0,
            mode: 0,
            position: 0,
        }
    }
}

/// One 0x24-byte send record.
///
/// Field order is the observable order from `0x5CE230`. All fields are
/// 32-bit; the structure has no padding.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SendRecord {
    /// `+0x00`; always zero in the observed body.
    pub zero_00: u32,
    /// `+0x04`; always zero in the observed body.
    pub zero_04: u32,
    /// `+0x08`; copy of source `+0x60`.
    pub source_position: u32,
    /// `+0x0C`; state 0, 1, 2 or 3.
    pub state: u32,
    /// `+0x10`; 0.0 or 1.0.
    pub gain: f32,
    /// `+0x14`; copy of `gain`.
    pub gain_copy: f32,
    /// `+0x18`; zero.
    pub reserved_18: u32,
    /// `+0x1C`; zero.
    pub reserved_1c: u32,
    /// `+0x20`; zero.
    pub reserved_20: u32,
}

// The record has nine 32-bit fields and no tail padding.
const _: [(); SEND_RECORD_SIZE] = [(); core::mem::size_of::<SendRecord>()];

impl SendRecord {
    /// Reproduce the branches in `0x5CE230`.
    ///
    /// The early branch runs when the source is active and the gate is
    /// non-zero. It writes state 0 and gain 0. The normal branch starts at
    /// state 1, writes gain 1 only for the two observed conditions, and
    /// selects state 2 or 3 from the source mode.
    pub fn from_source(source: &SendSource) -> Self {
        let mut record = Self {
            zero_00: 0,
            zero_04: 0,
            source_position: source.position,
            state: 0,
            gain: 0.0,
            gain_copy: 0.0,
            reserved_18: 0,
            reserved_1c: 0,
            reserved_20: 0,
        };

        if source.active > 0 && source.gate != 0 {
            // +0x0C and +0x10 were zeroed before the jump to the tail.
            return record;
        }

        record.state = 1;
        let gain_one = (source.flags & 0x04 != 0 && source.gate == 0)
            || (source.gate != 0 && source.selector == 100);

        if gain_one {
            record.gain = 1.0;
            record.state = if source.mode > 0 { 2 } else { 3 };
        }

        record.gain_copy = record.gain;
        record
    }

    /// Serialize to the exact 0x24-byte layout.
    pub fn to_bytes(self) -> [u8; SEND_RECORD_SIZE] {
        let mut bytes = [0u8; SEND_RECORD_SIZE];
        let fields = [
            self.zero_00,
            self.zero_04,
            self.source_position,
            self.state,
            self.gain.to_bits(),
            self.gain_copy.to_bits(),
            self.reserved_18,
            self.reserved_1c,
            self.reserved_20,
        ];
        for (index, value) in fields.iter().enumerate() {
            bytes[index * 4..index * 4 + 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes
    }

    /// Write the record into a destination slice.
    pub fn write_to(self, destination: &mut [u8]) -> Result<(), MixerError> {
        if destination.len() < SEND_RECORD_SIZE {
            return Err(MixerError::BufferTooShort {
                needed: SEND_RECORD_SIZE,
                available: destination.len(),
            });
        }
        destination[..SEND_RECORD_SIZE].copy_from_slice(&self.to_bytes());
        Ok(())
    }

    /// Read a record from an exact-size slice prefix.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, MixerError> {
        if bytes.len() < SEND_RECORD_SIZE {
            return Err(MixerError::BufferTooShort {
                needed: SEND_RECORD_SIZE,
                available: bytes.len(),
            });
        }
        let word = |offset: usize| {
            let mut raw = [0u8; 4];
            raw.copy_from_slice(&bytes[offset..offset + 4]);
            u32::from_le_bytes(raw)
        };
        Ok(Self {
            zero_00: word(0x00),
            zero_04: word(0x04),
            source_position: word(0x08),
            state: word(0x0C),
            gain: f32::from_bits(word(0x10)),
            gain_copy: f32::from_bits(word(0x14)),
            reserved_18: word(0x18),
            reserved_1c: word(0x1C),
            reserved_20: word(0x20),
        })
    }
}

/// The 0x30-byte route record at voice `+0x2B0`.
///
/// A byte array keeps the unobserved padding exact. The methods expose only
/// the seven fields that `0x5774F0` writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteRecord {
    bytes: [u8; ROUTE_RECORD_SIZE],
}

impl Default for RouteRecord {
    fn default() -> Self {
        Self::new()
    }
}

impl RouteRecord {
    /// The default record written by `0x5774F0`.
    pub fn new() -> Self {
        let mut bytes = [0u8; ROUTE_RECORD_SIZE];
        bytes[0..4].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0x7F]); // +0x00 = 0x7FFFFFFF
        bytes[4..8].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]); // +0x04 = -1
        bytes[0x2C..0x30].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]); // +0x2C = -1
        Self { bytes }
    }

    /// Read a record from a 0x30-byte slice.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, MixerError> {
        let source = bytes
            .get(..ROUTE_RECORD_SIZE)
            .ok_or(MixerError::BufferTooShort {
                needed: ROUTE_RECORD_SIZE,
                available: bytes.len(),
            })?;
        let mut exact = [0u8; ROUTE_RECORD_SIZE];
        exact.copy_from_slice(source);
        Ok(Self { bytes: exact })
    }

    /// Read an unsigned 32-bit field, or `None` when the offset is outside.
    pub fn u32_at(&self, offset: usize) -> Option<u32> {
        let raw = self.bytes.get(offset..offset + 4)?;
        Some(u32::from_le_bytes(raw.try_into().ok()?))
    }

    /// Write an unsigned 32-bit field. Returns `false` when out of range.
    pub fn set_u32(&mut self, offset: usize, value: u32) -> bool {
        let Some(raw) = self.bytes.get_mut(offset..offset + 4) else {
            return false;
        };
        raw.copy_from_slice(&value.to_le_bytes());
        true
    }

    /// Read a signed 32-bit field.
    pub fn i32_at(&self, offset: usize) -> Option<i32> {
        self.u32_at(offset).map(|value| value as i32)
    }

    /// The default field values in offset order.
    pub fn defaults(&self) -> [i32; 7] {
        [
            self.i32_at(0x00).unwrap_or(0),
            self.i32_at(0x04).unwrap_or(0),
            self.i32_at(0x0C).unwrap_or(0),
            self.i32_at(0x10).unwrap_or(0),
            self.i32_at(0x14).unwrap_or(0),
            self.i32_at(0x18).unwrap_or(0),
            self.i32_at(0x2C).unwrap_or(0),
        ]
    }

    /// Exact bytes, for storing the record in a voice.
    pub fn as_bytes(&self) -> &[u8; ROUTE_RECORD_SIZE] {
        &self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn send_record_is_36_bytes() {
        assert_eq!(core::mem::size_of::<SendRecord>(), 0x24);
        assert_eq!(SendRecord::default().to_bytes().len(), 0x24);
    }

    #[test]
    fn active_gate_writes_state_zero() {
        let source = SendSource {
            flags: 0,
            gate: 1,
            selector: 100,
            active: 1,
            mode: 3,
            position: 77,
        };
        let record = SendRecord::from_source(&source);
        assert_eq!(record.state, 0);
        assert_eq!(record.gain, 0.0);
        assert_eq!(record.source_position, 77);
        assert_eq!(record.zero_04, 0);
        assert_eq!(record.gain_copy, 0.0);
    }

    #[test]
    fn bit_two_with_closed_gate_writes_gain_one_and_mode_state() {
        let source = SendSource {
            flags: 0x04,
            gate: 0,
            selector: 0,
            active: 0,
            mode: 0,
            position: 12,
        };
        let record = SendRecord::from_source(&source);
        assert_eq!(record.state, 3);
        assert_eq!(record.gain, 1.0);
        assert_eq!(record.gain_copy, 1.0);

        let mut positive_mode = source;
        positive_mode.mode = 1;
        assert_eq!(SendRecord::from_source(&positive_mode).state, 2);
    }

    #[test]
    fn selector_100_selects_state_two_or_three() {
        let base = SendSource {
            flags: 0,
            gate: 1,
            selector: 100,
            active: 0,
            mode: 1,
            position: 0,
        };
        assert_eq!(SendRecord::from_source(&base).state, 2);
        let mut closed = base;
        closed.mode = 0;
        assert_eq!(SendRecord::from_source(&closed).state, 3);
    }

    #[test]
    fn non_matching_source_keeps_state_one_gain_zero() {
        let source = SendSource {
            flags: 0,
            gate: 1,
            selector: 99,
            active: 0,
            mode: 1,
            position: 0,
        };
        let record = SendRecord::from_source(&source);
        assert_eq!(record.state, 1);
        assert_eq!(record.gain, 0.0);
    }

    #[test]
    fn bytes_round_trip() {
        let source = SendSource {
            flags: 0x04,
            gate: 0,
            selector: 0,
            active: 0,
            mode: 0,
            position: 0x1234_5678,
        };
        let record = SendRecord::from_source(&source);
        let bytes = record.to_bytes();
        assert_eq!(SendRecord::from_bytes(&bytes), Ok(record));
    }

    #[test]
    fn short_buffer_is_rejected() {
        let error = SendRecord::default().write_to(&mut [0u8; 3]).unwrap_err();
        assert_eq!(
            error,
            MixerError::BufferTooShort {
                needed: SEND_RECORD_SIZE,
                available: 3
            }
        );
    }

    #[test]
    fn route_record_defaults_match_5774f0() {
        let record = RouteRecord::new();
        assert_eq!(record.defaults(), [0x7FFF_FFFF, -1, 0, 0, 0, 0, -1]);
        assert_eq!(record.as_bytes().len(), 0x30);
        assert_eq!(record.i32_at(0x2C), Some(-1));
    }

    #[test]
    fn route_bytes_round_trip() {
        let mut record = RouteRecord::new();
        assert!(record.set_u32(0x08, 0x1122_3344));
        assert!(record.set_u32(0x1C, 0x5566_7788));
        let bytes = record.as_bytes();
        assert_eq!(RouteRecord::from_bytes(bytes), Ok(record));
        assert_eq!(
            RouteRecord::from_bytes(&[0u8; 3]),
            Err(MixerError::BufferTooShort {
                needed: ROUTE_RECORD_SIZE,
                available: 3
            })
        );
    }

    #[test]
    fn route_field_writes_are_bounded() {
        let mut record = RouteRecord::new();
        assert!(record.set_u32(0x18, 42));
        assert_eq!(record.u32_at(0x18), Some(42));
        assert!(!record.set_u32(0x2E, 1));
        assert_eq!(record.u32_at(0x2E), None);
    }
}
