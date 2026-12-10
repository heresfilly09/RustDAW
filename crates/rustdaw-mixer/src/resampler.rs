//! The `TResampler` class of the voice render object at `+0x2E8`.
//!
//! `TMixVoiceHybrid` and `TMixVoiceAudioClip` slot 15 load the class ref from
//! the global qword `0x2788B8` and call constructor `0x27D070`. RTTI reads the
//! object as `TResampler` (unit `DSP_Resample`, 352 bytes). AudioClip slot 13
//! then passes it to `0x27EB90` as the render source.
//!
//! Source: `docs/re-notes/05-mixer-voices.md` section 4.5.1.

use crate::buffer::{Buffer, BUFFER_MIN_BYTES, OUTPUT_TABLE_CURSOR};

/// Global qword in `.text` that holds the `TResampler` class ref.
pub const RESAMPLER_CLASS_SLOT: u32 = 0x2788B8;
/// Class ref of the object at voice `+0x2E8`: `TResampler`.
pub const RESAMPLER_CLASS_REF: u32 = 0x278980;
/// Exact `TResampler` instance size.
pub const RESAMPLER_INSTANCE_SIZE: usize = 0x160;
/// Constructor of the object at voice `+0x2E8`.
pub const RESAMPLER_CONSTRUCTOR: u32 = 0x27D070;
/// Sole user virtual slot of `TResampler`.
pub const RESAMPLER_VIRTUAL_SLOT: u32 = 0x27D580;
/// Parent class ref of `TResampler`.
pub const RESAMPLER_PARENT_CLASS_REF: u32 = 0x277B38;
/// Constructor writes `1.0` at this offset.
pub const INIT_18: usize = 0x18;
/// Constructor writes `-1.0` at this offset.
pub const INIT_20: usize = 0x20;
/// Constructor writes `-1.0` at this offset.
pub const INIT_28: usize = 0x28;
/// Constructor writes `0.5` at this offset.
pub const INIT_30: usize = 0x30;
/// Constructor sets this byte to 1.
pub const READY_E0: usize = 0xE0;

/// Class identity of the object at voice `+0x2E8`.
///
/// The values come from RTTI and from the six callers of `0x27D070`; every
/// caller loads `class_slot` into `rcx`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResamplerClass {
    /// Class reference RVA.
    pub class_ref: u32,
    /// Global qword slot that holds `class_ref`.
    pub class_slot: u32,
    /// Exact instance size in bytes.
    pub instance_size: usize,
    /// Constructor RVA.
    pub constructor: u32,
    /// Sole user virtual slot RVA.
    pub virtual_slot: u32,
    /// Declaring unit.
    pub unit: &'static str,
    /// Parent class reference RVA.
    pub parent_class_ref: u32,
    /// Parent class name.
    pub parent_name: &'static str,
}

/// `TResampler`, the class of the voice render object.
pub const RESAMPLER_CLASS: ResamplerClass = ResamplerClass {
    class_ref: RESAMPLER_CLASS_REF,
    class_slot: RESAMPLER_CLASS_SLOT,
    instance_size: RESAMPLER_INSTANCE_SIZE,
    constructor: RESAMPLER_CONSTRUCTOR,
    virtual_slot: RESAMPLER_VIRTUAL_SLOT,
    unit: "DSP_Resample",
    parent_class_ref: RESAMPLER_PARENT_CLASS_REF,
    parent_name: "TElastiqueResampleSourceInputProvider",
};

const _: () = {
    assert!(BUFFER_MIN_BYTES <= RESAMPLER_INSTANCE_SIZE);
    assert!(OUTPUT_TABLE_CURSOR + 8 == BUFFER_MIN_BYTES);
};

/// Apply the fixed writes of the `0x27D070` constructor.
///
/// The constructor writes 1.0 at `+0x18`, -1.0 at `+0x20` and `+0x28`,
/// 0.5 at `+0x30`, sets byte `+0xE0` and clears dword `+0x100`. It also
/// points `+0xB0` at `obj + 0xA2`; an absolute self pointer does not fit the
/// buffer prefix, so the caller owns that handle.
pub fn apply_resampler_defaults(buffer: &mut Buffer) {
    let bytes = buffer.raw_mut();
    bytes[INIT_18..INIT_18 + 8].copy_from_slice(&1.0f64.to_le_bytes());
    bytes[INIT_20..INIT_20 + 8].copy_from_slice(&(-1.0f64).to_le_bytes());
    bytes[INIT_28..INIT_28 + 8].copy_from_slice(&(-1.0f64).to_le_bytes());
    bytes[INIT_30..INIT_30 + 8].copy_from_slice(&0.5f64.to_le_bytes());
    bytes[READY_E0] = 1;
    buffer.set_entry_100(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_is_the_plus_2e8_object() {
        assert_eq!(RESAMPLER_CLASS.class_ref, 0x278980);
        assert_eq!(RESAMPLER_CLASS.class_slot, 0x2788B8);
        assert_eq!(RESAMPLER_CLASS.instance_size, 0x160);
        assert_eq!(RESAMPLER_CLASS.constructor, 0x27D070);
        assert_eq!(RESAMPLER_CLASS.virtual_slot, 0x27D580);
        assert_eq!(RESAMPLER_CLASS.unit, "DSP_Resample");
        assert_eq!(
            RESAMPLER_CLASS.parent_name,
            "TElastiqueResampleSourceInputProvider"
        );
    }

    #[test]
    fn constructor_writes_the_fixed_defaults() {
        let mut buffer = Buffer::new();
        buffer.set_entry_100(0xAAAA_AAAA);
        apply_resampler_defaults(&mut buffer);
        assert_eq!(buffer.raw()[READY_E0], 1);
        assert_eq!(buffer.entry_100(), 0);
        let read = |offset: usize| {
            let raw: [u8; 8] = buffer.raw()[offset..offset + 8].try_into().unwrap();
            f64::from_le_bytes(raw)
        };
        assert_eq!(read(INIT_18), 1.0);
        assert_eq!(read(INIT_20), -1.0);
        assert_eq!(read(INIT_28), -1.0);
        assert_eq!(read(INIT_30), 0.5);
    }
}
