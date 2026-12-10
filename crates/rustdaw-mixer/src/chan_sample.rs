//! `TChanWAVSample`, the object at voice `+0x0C`.
//!
//! `0x9248AB` sets `voice+0x0C = [[voice+0x260]+0x330]`. The channel init
//! `0xBE4570` creates the `+0x330` object through `0x5CE5C0` with class ref
//! `0x5CE550`. That object owns five `0xA0`-byte send records at `+0x170`;
//! Hybrid slot 0 copies each record into the voice through `0x5CE230`.
//!
//! Source: `docs/re-notes/05-mixer-voices.md` section 4.5.2.

use crate::records::{SendRecord, SendSource, SEND_RECORD_COUNT};

/// Class ref of `TChanWAVSample`.
pub const CHAN_WAV_SAMPLE_CLASS_REF: u32 = 0x5CE550;
/// Global qword that holds the `TChanWAVSample` class ref.
pub const CHAN_WAV_SAMPLE_CLASS_SLOT: u32 = 0x5CE488;
/// Exact `TChanWAVSample` instance size.
pub const CHAN_WAV_SAMPLE_SIZE: usize = 0x498;
/// Constructor of the object at channel `+0x330`.
pub const CHAN_WAV_SAMPLE_CONSTRUCTOR: u32 = 0x5CE5C0;
/// Parent class ref of `TChanWAVSample`: `TWAVSample`.
pub const CHAN_WAV_SAMPLE_PARENT_CLASS_REF: u32 = 0x28FED8;
/// Byte offset of the sample pointer inside the channel object.
pub const CHANNEL_SAMPLE_FIELD: usize = 0x330;
/// First send-source record inside `TChanWAVSample`.
pub const CHAN_SEND_BASE: usize = 0x170;
/// Stride of one send-source record.
pub const CHAN_SEND_STRIDE: usize = 0xA0;
/// Number of send-source records.
pub const CHAN_SEND_COUNT: usize = SEND_RECORD_COUNT;
/// First byte after the five records.
pub const CHAN_SEND_END: usize = CHAN_SEND_BASE + CHAN_SEND_COUNT * CHAN_SEND_STRIDE;

/// Class identity of the object at voice `+0x0C`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChanWavSampleClass {
    /// Class reference RVA.
    pub class_ref: u32,
    /// Global qword slot that holds `class_ref`.
    pub class_slot: u32,
    /// Exact instance size in bytes.
    pub instance_size: usize,
    /// Constructor RVA.
    pub constructor: u32,
    /// Parent class reference RVA.
    pub parent_class_ref: u32,
    /// Declaring unit.
    pub unit: &'static str,
    /// Parent class name.
    pub parent: &'static str,
    /// Virtual slots in slot order.
    pub virtual_slots: [u32; 3],
}

/// `TChanWAVSample`, the channel's WAV sample/source object.
pub const CHAN_WAV_SAMPLE_CLASS: ChanWavSampleClass = ChanWavSampleClass {
    class_ref: CHAN_WAV_SAMPLE_CLASS_REF,
    class_slot: CHAN_WAV_SAMPLE_CLASS_SLOT,
    instance_size: CHAN_WAV_SAMPLE_SIZE,
    constructor: CHAN_WAV_SAMPLE_CONSTRUCTOR,
    parent_class_ref: CHAN_WAV_SAMPLE_PARENT_CLASS_REF,
    unit: "Instruments",
    parent: "TWAVSample",
    virtual_slots: [0x290400, 0x291550, 0x5CE860],
};

const _: () = {
    assert!(CHAN_SEND_END <= CHAN_WAV_SAMPLE_SIZE);
    assert!(CHAN_WAV_SAMPLE_SIZE - CHAN_SEND_END == 8);
};

/// Read-only view of the five send-source records.
pub struct SampleSends<'a> {
    bytes: &'a [u8],
}

impl<'a> SampleSends<'a> {
    /// Borrow a sample image that contains all five records.
    pub fn new(bytes: &'a [u8]) -> Option<Self> {
        if bytes.len() < CHAN_SEND_END {
            return None;
        }
        Some(Self { bytes })
    }

    /// Read the source fields of record `index`.
    pub fn source(&self, index: usize) -> Option<SendSource> {
        if index >= CHAN_SEND_COUNT {
            return None;
        }
        let start = CHAN_SEND_BASE + index * CHAN_SEND_STRIDE;
        SendSource::from_record(self.bytes.get(start..start + CHAN_SEND_STRIDE)?)
    }

    /// Build the five voice records with the `0x5CE230` branches.
    pub fn records(&self) -> [SendRecord; SEND_RECORD_COUNT] {
        core::array::from_fn(|index| {
            let source = self.source(index).expect("record index is below five");
            SendRecord::from_source(&source)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_i32(bytes: &mut [u8], offset: usize, value: i32) {
        bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    #[test]
    fn class_is_the_plus_0c_object() {
        assert_eq!(CHAN_WAV_SAMPLE_CLASS.class_ref, 0x5CE550);
        assert_eq!(CHAN_WAV_SAMPLE_CLASS.class_slot, 0x5CE488);
        assert_eq!(CHANNEL_SAMPLE_FIELD, 0x330);
        assert_eq!(CHAN_WAV_SAMPLE_CLASS.instance_size, 0x498);
        assert_eq!(CHAN_WAV_SAMPLE_CLASS.constructor, 0x5CE5C0);
        assert_eq!(CHAN_WAV_SAMPLE_CLASS.parent_class_ref, 0x28FED8);
        assert_eq!(CHAN_WAV_SAMPLE_CLASS.unit, "Instruments");
        assert_eq!(CHAN_WAV_SAMPLE_CLASS.parent, "TWAVSample");
        assert_eq!(
            CHAN_WAV_SAMPLE_CLASS.virtual_slots,
            [0x290400, 0x291550, 0x5CE860]
        );
    }

    #[test]
    fn five_sends_end_eight_bytes_before_the_instance_end() {
        assert_eq!(CHAN_SEND_BASE, 0x170);
        assert_eq!(CHAN_SEND_STRIDE, 0xA0);
        assert_eq!(CHAN_SEND_COUNT, 5);
        assert_eq!(CHAN_SEND_END, 0x490);
        assert_eq!(CHAN_WAV_SAMPLE_SIZE, 0x498);
    }

    #[test]
    fn sources_are_read_at_the_documented_stride() {
        let mut sample = vec![0u8; CHAN_WAV_SAMPLE_SIZE];
        sample[CHAN_SEND_BASE] = 0x04;
        put_i32(&mut sample, CHAN_SEND_BASE + 0x5C, 1);
        put_i32(&mut sample, CHAN_SEND_BASE + 0x60, 0x1122_3344);
        let last = CHAN_SEND_BASE + 4 * CHAN_SEND_STRIDE;
        put_i32(&mut sample, last + 0x04, 7);
        put_i32(&mut sample, last + 0x0C, 100);

        let sends = SampleSends::new(&sample).unwrap();
        let first = sends.source(0).unwrap();
        assert_eq!(first.flags, 0x04);
        assert_eq!(first.mode, 1);
        assert_eq!(first.position, 0x1122_3344);
        let last = sends.source(4).unwrap();
        assert_eq!(last.gate, 7);
        assert_eq!(last.selector, 100);
        assert_eq!(sends.source(5), None);

        let records = sends.records();
        assert_eq!(records[0].state, 2);
        assert_eq!(records[0].gain, 1.0);
        assert_eq!(records[4].state, 3);
        assert_eq!(records[4].gain, 1.0);
        assert!(SampleSends::new(&sample[..CHAN_SEND_END - 1]).is_none());
    }
}
