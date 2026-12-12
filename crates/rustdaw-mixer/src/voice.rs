//! Raw voice state and the documented constructors.
//!
//! The voice object is a fixed-size byte image. Every access goes through a
//! checked offset in safe Rust; the reference pointer fields are stored as
//! opaque `u64` handles. A handle of `u64::MAX` means the reference's `-1`.
//!
//! Source: `docs/re-notes/05-mixer-voices.md` sections 3, 4, 5 and 6.

pub mod live;

use crate::buffer::Buffer;
use crate::layout::{Slot, VoiceKind};
use crate::records::{
    RouteRecord, SendRecord, ROUTE_RECORD_SIZE, SEND_RECORD_COUNT, SEND_RECORD_SIZE,
};
use crate::MixerError;

/// The reference's `-1` value for an unset qword handle.
pub const NO_HANDLE: u64 = u64::MAX;
/// The candidate voice-kind field value for GenPlug.
pub const VOICE_KIND_GENPLUG: i32 = 1;
/// The candidate voice-kind field value for AutomationClip.
pub const VOICE_KIND_AUTOMATION_CLIP: i32 = -1;
/// Maximum value written by the AutomationClip constructor at `+0x370`.
pub const AUTOMATION_MAX: i32 = 0x7FFF_FFFF;

/// Documented voice field offsets.
pub mod field {
    /// `TChanWAVSample` pointer at `+0x0C`.
    ///
    /// `0x9248AB` sets it to `[[self+0x260]+0x330]`. The channel init
    /// `0xBE4570` creates that object with class ref `0x5CE550`.
    pub const SAMPLE: usize = 0x0C;
    /// Bind handle.
    pub const BIND_HANDLE: usize = 0x14;
    /// Hybrid clears this dword.
    pub const D28: usize = 0x28;
    /// Hybrid clears this dword.
    pub const D2C: usize = 0x2C;
    /// Bind record pointer when `+0x237` is non-zero.
    pub const BIND_RECORD: usize = 0x64;
    /// Converted bind value.
    pub const BIND_INT: usize = 0x6C;
    /// Slot 8 clears this dword.
    pub const D8C: usize = 0x8C;
    /// Five 0x24-byte send records.
    pub const SENDS: usize = crate::records::SEND_RECORD_BASE;
    /// Hybrid tests this value against 1.
    pub const D8: usize = 0xD8;
    /// Signed byte-table value.
    pub const TABLE_VALUE: usize = 0x15C;
    /// Slot 8 sets -1.
    pub const C8: usize = 0x1C8;
    /// Slot 8 clears this dword.
    pub const CC: usize = 0x1CC;
    /// Slot 8 clears this qword.
    pub const Q208: usize = 0x208;
    /// Hybrid sets 1.
    pub const D228: usize = 0x228;
    /// Voice-kind candidate.
    pub const KIND: usize = 0x22C;
    /// Hybrid sets 1 or 2.
    pub const D230: usize = 0x230;
    /// Derived from `+0x15C > 0`.
    pub const B234: usize = 0x234;
    /// Unsigned byte-table value.
    pub const B235: usize = 0x235;
    /// Slot 8 clears this byte.
    pub const B236: usize = 0x236;
    /// Bind-record selector.
    pub const B237: usize = 0x237;
    /// Slot 8 clears this byte.
    pub const B238: usize = 0x238;
    /// Slot 8 clears this dword.
    pub const D23C: usize = 0x23C;
    /// Slot 8 sets 1.
    pub const B240: usize = 0x240;
    /// Slot 8 clears this dword.
    pub const D25C: usize = 0x25C;
    /// Channel pointer at `+0x260` (TChannel family).
    pub const OWNER: usize = 0x260;
    /// Unused branch value.
    pub const D274: usize = 0x274;
    /// Bind record fallback.
    pub const BIND_FALLBACK: usize = 0x278;
    /// Saved and restored bind float.
    pub const F280: usize = 0x280;
    /// Selected entry handle.
    pub const SELECTED_ENTRY: usize = 0x2A8;
    /// 0x30-byte route record.
    pub const ROUTE: usize = 0x2B0;
    /// Hybrid/AudioClip clear this dword.
    pub const D2E0: usize = 0x2E0;
    /// Hybrid/AudioClip clear this dword.
    pub const D2E4: usize = 0x2E4;
    /// `TResampler` handle created by slot 15 (class ref 0x278980).
    pub const BUFFER: usize = 0x2E8;
    /// AutomationClip maximum.
    pub const D370: usize = 0x370;
    /// AutomationClip clears this qword.
    pub const Q374: usize = 0x374;
    /// AutomationClip vtable result.
    pub const F37C: usize = 0x37C;
    /// AutomationClip qword copy.
    pub const Q384: usize = 0x384;
    /// AudioClip sets this double to 1.0.
    pub const F39C: usize = 0x39C;
    /// AudioClip render bridge writes `[buffer+8]` here.
    pub const Q3B0: usize = 0x3B0;
}

/// Decoded state of one voice at its documented fields.
#[derive(Debug, Clone, PartialEq)]
pub struct VoiceState {
    /// Channel pointer at `+0x260`.
    pub owner: u64,
    /// Bind handle at `+0x14`.
    pub bind_handle: Option<u64>,
    /// `TChanWAVSample` handle at `+0x0C`.
    pub sample: u64,
    /// `TResampler` handle at `+0x2E8`.
    pub buffer_handle: Option<u64>,
    /// Candidate voice-kind value at `+0x22C`.
    pub kind: i32,
    /// Mode value at `+0x230`.
    pub mode: u32,
    /// Signed table value at `+0x15C`.
    pub table_value: i8,
    /// Auxiliary table byte at `+0x235`.
    pub table_aux: u8,
    /// Bind branch byte at `+0x237`.
    pub bind_branch: bool,
    /// Five copied send-envelope states.
    pub sends: [SendRecord; SEND_RECORD_COUNT],
    /// Route record at `+0x2B0`.
    pub route: Option<RouteRecord>,
}

/// Initial state for `TMixVoiceGenPlug` slot 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GenPlugInit {
    /// Owner pointer, stored at `+0x260`.
    pub owner: u64,
    /// Return value of the bind helper; `None` writes `-1`.
    pub bind_handle: Option<u64>,
}

/// Initial state for the documented part of `TMixVoiceHybrid` slot 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HybridInit {
    /// Channel pointer at `+0x260`.
    pub owner: u64,
    /// `TChanWAVSample` pointer at `+0x0C`.
    pub sample: u64,
    /// Bind result at `+0x14`; `None` writes `-1`.
    pub bind_handle: Option<u64>,
    /// Selected entry at `+0x2A8`.
    pub selected_entry: u64,
    /// `TResampler` object at `+0x2E8`.
    pub buffer_handle: u64,
    /// `owner+0x2D7` selector.
    pub selector: u8,
    /// `[entry+0x38]`, used only when selector >= 2.
    pub entry_value: u32,
    /// `+0xD8`.
    pub d8: u32,
    /// Signed byte-table value for `+0x15C`.
    pub table_value: i8,
    /// Unsigned byte-table value for `+0x235`.
    pub table_aux: u8,
    /// `+0x237` branch selector.
    pub bind_branch: bool,
    /// Five send records.
    pub sends: [SendRecord; SEND_RECORD_COUNT],
}

impl Default for HybridInit {
    fn default() -> Self {
        Self {
            owner: 0,
            sample: 0,
            bind_handle: None,
            selected_entry: 0,
            buffer_handle: 0,
            selector: 0,
            entry_value: 0,
            d8: 0,
            table_value: 0,
            table_aux: 0,
            bind_branch: false,
            sends: [SendRecord::default(); SEND_RECORD_COUNT],
        }
    }
}

impl HybridInit {
    /// Value written to `[[self+0x2E8]+0x100]` by the constructor.
    ///
    /// This is not a voice field. It is kept with the initializer so a caller
    /// can apply it to the buffer object it supplied as `buffer_handle`.
    pub const fn buffer_entry_value(&self) -> u32 {
        if self.selector >= 2 {
            self.entry_value
        } else {
            0
        }
    }

    /// Apply the constructor's write to `[[self+0x2E8]+0x100]`.
    pub fn apply_buffer_entry(&self, buffer: &mut Buffer) {
        buffer.set_entry_100(self.buffer_entry_value());
    }

    /// Fill the five sends from the `TChanWAVSample` at `+0x0C`.
    ///
    /// Hybrid slot 0 reads the sample pointer at `0x928925` and copies
    /// `sample+0x170+i*0xA0` into `self.sends[i]` through `0x5CE230`.
    pub fn set_sends_from_sample(&mut self, sample: &[u8]) -> Result<(), MixerError> {
        let sends =
            crate::chan_sample::SampleSends::new(sample).ok_or(MixerError::BufferTooShort {
                needed: crate::chan_sample::CHAN_SEND_END,
                available: sample.len(),
            })?;
        self.sends = sends.records();
        Ok(())
    }
}

/// Initial state for the documented part of `TMixVoiceAudioClip` slot 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct AudioClipInit {
    /// Channel pointer at `+0x260`.
    pub owner: u64,
    /// `TChanWAVSample` pointer at `+0x0C`.
    pub sample: u64,
    /// Bind result at `+0x14`; `None` writes `-1`.
    pub bind_handle: Option<u64>,
    /// Selected entry at `+0x2A8`.
    pub selected_entry: u64,
    /// `TResampler` object at `+0x2E8`.
    pub buffer_handle: u64,
    /// `owner+0x2D7` selector.
    pub selector: u8,
    /// `[entry+0x38]`.
    pub entry_value: u32,
}

impl AudioClipInit {
    /// Value written to `[[self+0x2E8]+0x100]` by the constructor.
    pub const fn buffer_entry_value(&self) -> u32 {
        if self.selector >= 2 {
            self.entry_value
        } else {
            0
        }
    }

    /// Apply the constructor's write to `[[self+0x2E8]+0x100]`.
    pub fn apply_buffer_entry(&self, buffer: &mut Buffer) {
        buffer.set_entry_100(self.buffer_entry_value());
    }
}

/// Initial state for `TMixVoiceAutomationClip` slot 0.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutomationClipInit {
    /// Owner pointer at `+0x260`.
    pub owner: u64,
    /// Bind result at `+0x14`; `None` writes `-1`.
    pub bind_handle: Option<u64>,
    /// Selected entry at `+0x2A8`.
    pub selected_entry: u64,
    /// Return value stored at `+0x37C`.
    pub vtable_value: f64,
    /// Qword copied at `+0x384`.
    pub qword_384: u64,
}

impl Default for AutomationClipInit {
    fn default() -> Self {
        Self {
            owner: 0,
            bind_handle: None,
            selected_entry: 0,
            vtable_value: 0.0,
            qword_384: 0,
        }
    }
}

/// One voice instance with exact reference size and offsets.
#[derive(Debug, Clone, PartialEq)]
pub struct MixVoice {
    kind: VoiceKind,
    bytes: Vec<u8>,
}

impl MixVoice {
    /// Allocate a zeroed instance. `0xFB40` zeroes the reference storage.
    pub fn new(kind: VoiceKind) -> Self {
        Self {
            kind,
            bytes: vec![0; kind.size()],
        }
    }

    /// Build a voice from an exact-size byte image.
    pub fn from_bytes(kind: VoiceKind, bytes: Vec<u8>) -> Result<Self, MixerError> {
        if bytes.len() != kind.size() {
            return Err(MixerError::BufferTooShort {
                needed: kind.size(),
                available: bytes.len(),
            });
        }
        Ok(Self { kind, bytes })
    }

    /// Class of this instance.
    pub fn kind(&self) -> VoiceKind {
        self.kind
    }

    /// Exact object bytes.
    pub fn raw(&self) -> &[u8] {
        &self.bytes
    }

    /// Mutable exact object bytes.
    pub fn raw_mut(&mut self) -> &mut [u8] {
        &mut self.bytes
    }

    /// Base slot 8: clear the 13 documented fields in body order.
    pub fn reset(&mut self) {
        self.put_u64(field::OWNER, 0);
        self.put_u64(field::BIND_HANDLE, NO_HANDLE);
        self.put_u64(field::SAMPLE, 0);
        self.put_u32(field::D23C, 0);
        self.put_u64(field::Q208, 0);
        self.put_u8(field::B236, 0);
        self.put_u8(field::B240, 1);
        self.put_u32(field::D8C, 0);
        self.put_u8(field::B238, 0);
        self.put_u32(field::KIND, 0);
        self.put_u32(field::CC, 0);
        self.put_u32(field::C8, u32::MAX);
        self.put_u32(field::D25C, 0);
    }

    /// Bind handle; `None` is the reference `-1`.
    pub fn bind_handle(&self) -> Option<u64> {
        match self.get_u64(field::BIND_HANDLE) {
            NO_HANDLE => None,
            value => Some(value),
        }
    }

    /// Set the bind handle, or `-1`.
    pub fn set_bind_handle(&mut self, handle: Option<u64>) {
        self.put_u64(field::BIND_HANDLE, handle.unwrap_or(NO_HANDLE));
    }

    /// Channel pointer at `+0x260`.
    pub fn owner(&self) -> u64 {
        self.get_u64(field::OWNER)
    }

    /// `TChanWAVSample` pointer at `+0x0C`.
    pub fn sample(&self) -> u64 {
        self.get_u64(field::SAMPLE)
    }

    /// `TResampler` handle at `+0x2E8`.
    ///
    /// `None` for the base and GenPlug classes, whose 688-byte storage ends
    /// before this field.
    pub fn buffer_handle(&self) -> Option<u64> {
        if field::BUFFER + 8 <= self.bytes.len() {
            Some(self.get_u64(field::BUFFER))
        } else {
            None
        }
    }

    /// Selected entry handle at `+0x2A8`.
    pub fn selected_entry(&self) -> u64 {
        self.get_u64(field::SELECTED_ENTRY)
    }

    /// Candidate kind field at `+0x22C`.
    pub fn kind_field(&self) -> i32 {
        self.get_i32(field::KIND)
    }

    /// Slot 10: owner kind 3 wins; otherwise the global byte selects 1 or 2.
    pub fn slot10_mode(&self, owner_kind_160: i32, global_byte: bool) -> u8 {
        if owner_kind_160 == 3 {
            1
        } else if global_byte {
            2
        } else {
            1
        }
    }

    /// Decode every documented state field in one value.
    pub fn state(&self) -> VoiceState {
        let mut sends = [SendRecord::default(); SEND_RECORD_COUNT];
        for (index, send) in sends.iter_mut().enumerate() {
            *send = self.send(index).unwrap_or_default();
        }
        VoiceState {
            owner: self.owner(),
            bind_handle: self.bind_handle(),
            sample: self.sample(),
            buffer_handle: self.buffer_handle(),
            kind: self.kind_field(),
            mode: self.get_u32(field::D230),
            table_value: self.get_i32(field::TABLE_VALUE) as i8,
            table_aux: self.raw()[field::B235],
            bind_branch: self.raw()[field::B237] != 0,
            sends,
            route: self.route(),
        }
    }

    /// Read one of the five send records.
    pub fn send(&self, index: usize) -> Option<SendRecord> {
        if index >= SEND_RECORD_COUNT {
            return None;
        }
        let offset = field::SENDS + index * SEND_RECORD_SIZE;
        SendRecord::from_bytes(&self.bytes[offset..offset + SEND_RECORD_SIZE]).ok()
    }

    /// Replace one of the five send records.
    pub fn set_send(&mut self, index: usize, record: SendRecord) -> bool {
        if index >= SEND_RECORD_COUNT {
            return false;
        }
        let offset = field::SENDS + index * SEND_RECORD_SIZE;
        self.bytes[offset..offset + SEND_RECORD_SIZE].copy_from_slice(&record.to_bytes());
        true
    }

    /// Read the whole route record at `+0x2B0`, padding included.
    ///
    /// `None` when the class storage ends before the record.
    pub fn route(&self) -> Option<RouteRecord> {
        let bytes = self
            .bytes
            .get(field::ROUTE..field::ROUTE + ROUTE_RECORD_SIZE)?;
        RouteRecord::from_bytes(bytes).ok()
    }

    /// Write a route record at `+0x2B0`. Returns `false` when it does not fit.
    pub fn set_route(&mut self, record: RouteRecord) -> bool {
        let Some(destination) = self
            .bytes
            .get_mut(field::ROUTE..field::ROUTE + ROUTE_RECORD_SIZE)
        else {
            return false;
        };
        destination.copy_from_slice(record.as_bytes());
        true
    }

    /// GenPlug slot 0: set kind 1, then apply the bind result.
    pub fn initialize_genplug(&mut self, init: GenPlugInit) -> Result<(), MixerError> {
        self.require(VoiceKind::GenPlug)?;
        self.bytes.fill(0);
        self.put_u64(field::OWNER, init.owner);
        self.put_u32(field::KIND, VOICE_KIND_GENPLUG as u32);
        self.set_bind_handle(init.bind_handle);
        Ok(())
    }

    /// Hybrid slot 0, limited to the fields documented in section 4.2.
    pub fn initialize_hybrid(&mut self, init: HybridInit) -> Result<(), MixerError> {
        self.require(VoiceKind::Hybrid)?;
        self.bytes.fill(0);
        self.put_u64(field::OWNER, init.owner);
        self.put_u64(field::SAMPLE, init.sample);
        self.put_u64(field::SELECTED_ENTRY, init.selected_entry);
        self.put_u64(field::BUFFER, init.buffer_handle);
        self.put_u32(field::D2E0, 0);
        self.put_u32(field::D2E4, 0);
        self.put_u32(field::D228, 1);
        self.put_u32(field::D28, 0);
        self.put_u32(field::D2C, 0);
        self.put_u32(field::D8, init.d8);
        self.put_u32(field::D230, 1 + u32::from(init.d8 > 1));
        self.put_u32(field::TABLE_VALUE, init.table_value as i32 as u32);
        self.put_u8(field::B235, init.table_aux);
        self.put_u8(field::B234, u8::from(init.table_value > 0));
        self.put_u8(field::B237, u8::from(init.bind_branch));
        for (index, send) in init.sends.iter().enumerate() {
            let _ = self.set_send(index, *send);
        }
        let _ = self.set_route(RouteRecord::new());
        self.set_bind_handle(init.bind_handle);
        Ok(())
    }

    /// AudioClip slot 0, limited to the fields documented in section 4.3.
    pub fn initialize_audio_clip(&mut self, init: AudioClipInit) -> Result<(), MixerError> {
        self.require(VoiceKind::AudioClip)?;
        self.bytes.fill(0);
        self.put_u64(field::OWNER, init.owner);
        self.put_u64(field::SAMPLE, init.sample);
        self.put_u64(field::SELECTED_ENTRY, init.selected_entry);
        self.put_u64(field::BUFFER, init.buffer_handle);
        self.put_u32(field::D2E0, 0);
        self.put_u32(field::D2E4, 0);
        self.put_f64(field::F39C, 1.0);
        let _ = self.set_route(RouteRecord::new());
        self.set_bind_handle(init.bind_handle);
        Ok(())
    }

    /// AutomationClip slot 0, limited to the fields documented in section 4.4.
    pub fn initialize_automation_clip(
        &mut self,
        init: AutomationClipInit,
    ) -> Result<(), MixerError> {
        self.require(VoiceKind::AutomationClip)?;
        self.bytes.fill(0);
        self.put_u64(field::OWNER, init.owner);
        self.put_u64(field::SELECTED_ENTRY, init.selected_entry);
        self.put_u32(field::KIND, VOICE_KIND_AUTOMATION_CLIP as u32);
        self.put_u64(field::Q374, 0);
        self.put_f64(field::F37C, init.vtable_value);
        self.put_u64(field::Q384, init.qword_384);
        self.put_u32(field::D370, AUTOMATION_MAX as u32);
        self.set_bind_handle(init.bind_handle);
        Ok(())
    }

    /// True when the class's slot table contains this slot.
    pub fn has_slot(&self, slot: Slot) -> bool {
        slot.index() < self.kind.slots().len()
    }

    /// The AudioClip double at `+0x39C` (1.0 after its constructor).
    pub fn audio_clip_gain(&self) -> Option<f64> {
        if field::F39C + 8 <= self.bytes.len() {
            Some(self.get_f64(field::F39C))
        } else {
            None
        }
    }

    fn require(&self, expected: VoiceKind) -> Result<(), MixerError> {
        if self.kind != expected {
            return Err(MixerError::WrongVoiceKind {
                actual: self.kind,
                expected,
            });
        }
        Ok(())
    }

    fn put_u8(&mut self, offset: usize, value: u8) {
        self.bytes[offset] = value;
    }

    fn get_u32(&self, offset: usize) -> u32 {
        let raw = &self.bytes[offset..offset + 4];
        u32::from_le_bytes(raw.try_into().expect("four bytes"))
    }

    fn put_u32(&mut self, offset: usize, value: u32) {
        self.bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn get_i32(&self, offset: usize) -> i32 {
        self.get_u32(offset) as i32
    }

    fn get_u64(&self, offset: usize) -> u64 {
        let raw = &self.bytes[offset..offset + 8];
        u64::from_le_bytes(raw.try_into().expect("eight bytes"))
    }

    fn put_u64(&mut self, offset: usize, value: u64) {
        self.bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn get_f64(&self, offset: usize) -> f64 {
        let raw = &self.bytes[offset..offset + 8];
        f64::from_le_bytes(raw.try_into().expect("eight bytes"))
    }

    fn put_f64(&mut self, offset: usize, value: f64) {
        self.bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn voice(kind: VoiceKind) -> MixVoice {
        MixVoice::new(kind)
    }

    #[test]
    fn allocation_has_the_reference_size() {
        for kind in VoiceKind::ALL {
            assert_eq!(voice(kind).raw().len(), kind.size());
        }
    }

    #[test]
    fn exact_size_is_required() {
        let error = MixVoice::from_bytes(VoiceKind::Base, vec![0; 3]).unwrap_err();
        assert_eq!(
            error,
            MixerError::BufferTooShort {
                needed: 688,
                available: 3
            }
        );
    }

    #[test]
    fn slot_8_reset_writes_all_thirteen_fields() {
        let mut voice = voice(VoiceKind::AudioClip);
        voice.raw_mut().fill(0xAA);
        voice.reset();
        assert_eq!(voice.owner(), 0);
        assert_eq!(voice.bind_handle(), None);
        assert_eq!(voice.sample(), 0);
        assert_eq!(voice.get_u32(field::D23C), 0);
        assert_eq!(voice.get_u64(field::Q208), 0);
        assert_eq!(voice.raw()[field::B236], 0);
        assert_eq!(voice.raw()[field::B240], 1);
        assert_eq!(voice.get_u32(field::D8C), 0);
        assert_eq!(voice.raw()[field::B238], 0);
        assert_eq!(voice.kind_field(), 0);
        assert_eq!(voice.get_u32(field::CC), 0);
        assert_eq!(voice.get_u32(field::C8), u32::MAX);
        assert_eq!(voice.get_u32(field::D25C), 0);
        assert_eq!(voice.buffer_handle(), Some(0xAAAA_AAAA_AAAA_AAAA));
    }

    #[test]
    fn genplug_sets_kind_one_and_bind_result() {
        let mut voice = voice(VoiceKind::GenPlug);
        voice.raw_mut().fill(0xAA);
        voice
            .initialize_genplug(GenPlugInit {
                owner: 0x1234,
                bind_handle: Some(0x55),
            })
            .unwrap();
        assert_eq!(voice.kind_field(), 1);
        assert_eq!(voice.owner(), 0x1234);
        assert_eq!(voice.bind_handle(), Some(0x55));
        assert_eq!(voice.raw()[field::B240], 0);
        assert_eq!(voice.raw()[field::C8], 0);
        voice
            .initialize_genplug(GenPlugInit {
                owner: 0,
                bind_handle: None,
            })
            .unwrap();
        assert_eq!(voice.bind_handle(), None);
    }

    #[test]
    fn hybrid_initializer_sets_documented_fields() {
        let mut voice = voice(VoiceKind::Hybrid);
        let sends = [SendRecord::from_source(&crate::records::SendSource {
            flags: 4,
            gate: 0,
            selector: 0,
            active: 0,
            mode: 0,
            position: 3,
        }); 5];
        let init = HybridInit {
            owner: 0x10,
            sample: 0x20,
            bind_handle: Some(0x30),
            selected_entry: 0x40,
            buffer_handle: 0x50,
            selector: 2,
            entry_value: 0x60,
            d8: 2,
            table_value: -3,
            table_aux: 9,
            bind_branch: true,
            sends,
        };
        voice.initialize_hybrid(init).unwrap();
        assert_eq!(voice.owner(), 0x10);
        assert_eq!(voice.sample(), 0x20);
        assert_eq!(voice.bind_handle(), Some(0x30));
        assert_eq!(voice.selected_entry(), 0x40);
        assert_eq!(voice.buffer_handle(), Some(0x50));
        assert_eq!(voice.get_u32(field::D230), 2);
        assert_eq!(voice.get_i32(field::TABLE_VALUE), -3);
        assert_eq!(voice.raw()[field::B234], 0);
        assert_eq!(voice.raw()[field::B235], 9);
        assert_eq!(voice.raw()[field::B237], 1);
        assert_eq!(voice.get_u32(field::D228), 1);
        assert_eq!(voice.send(0), Some(sends[0]));
        assert_eq!(voice.send(4), Some(sends[4]));
        assert!(voice.send(5).is_none());
        assert_eq!(
            voice.route().expect("hybrid route").defaults(),
            [0x7FFF_FFFF, -1, 0, 0, 0, 0, -1]
        );
        assert_eq!(init.buffer_entry_value(), 0x60);
        let mut buffer = Buffer::new();
        init.apply_buffer_entry(&mut buffer);
        assert_eq!(buffer.entry_100(), 0x60);
        assert_eq!(&buffer.raw()[0x100..0x104], &0x60u32.to_le_bytes());
    }

    #[test]
    fn voice_state_decodes_every_documented_field() {
        let mut init = HybridInit {
            owner: 7,
            sample: 8,
            bind_handle: Some(9),
            buffer_handle: 10,
            d8: 2,
            table_value: -4,
            table_aux: 3,
            bind_branch: true,
            ..HybridInit::default()
        };
        init.sends[1] = SendRecord::from_source(&crate::records::SendSource {
            flags: 4,
            gate: 0,
            selector: 0,
            active: 0,
            mode: 0,
            position: 2,
        });
        let mut voice = voice(VoiceKind::Hybrid);
        voice.initialize_hybrid(init).unwrap();
        let state = voice.state();
        assert_eq!(state.owner, 7);
        assert_eq!(state.sample, 8);
        assert_eq!(state.bind_handle, Some(9));
        assert_eq!(state.buffer_handle, Some(10));
        assert_eq!(state.kind, 0);
        assert_eq!(state.mode, 2);
        assert_eq!(state.table_value, -4);
        assert_eq!(state.table_aux, 3);
        assert!(state.bind_branch);
        assert_eq!(state.sends[1].state, 3);
        assert_eq!(state.sends[1].gain, 1.0);
        assert_eq!(state.route.expect("route").defaults()[0], 0x7FFF_FFFF);
    }

    #[test]
    fn reset_offsets_are_literal() {
        let mut voice = voice(VoiceKind::AudioClip);
        voice.reset();
        assert_eq!(&voice.raw()[0x14..0x1C], &u64::MAX.to_le_bytes());
        assert_eq!(&voice.raw()[0x1C8..0x1CC], &u32::MAX.to_le_bytes());
        assert_eq!(voice.raw()[0x240], 1);
        assert_eq!(&voice.raw()[0x1CC..0x1D0], &0u32.to_le_bytes());
    }

    #[test]
    fn hybrid_uses_one_for_d8_at_or_below_one() {
        let mut voice = voice(VoiceKind::Hybrid);
        voice
            .initialize_hybrid(HybridInit {
                d8: 1,
                ..HybridInit::default()
            })
            .unwrap();
        assert_eq!(voice.get_u32(field::D230), 1);
    }

    #[test]
    fn audio_clip_sets_one_float_and_leaves_kind_zero() {
        let mut voice = voice(VoiceKind::AudioClip);
        voice
            .initialize_audio_clip(AudioClipInit {
                owner: 1,
                buffer_handle: 2,
                ..AudioClipInit::default()
            })
            .unwrap();
        assert_eq!(voice.audio_clip_gain(), Some(1.0));
        assert_eq!(voice.buffer_handle(), Some(2));
        assert_eq!(voice.kind_field(), 0);
    }

    #[test]
    fn automation_clip_sets_its_four_values() {
        let mut voice = voice(VoiceKind::AutomationClip);
        voice
            .initialize_automation_clip(AutomationClipInit {
                owner: 1,
                selected_entry: 2,
                vtable_value: 0.25,
                qword_384: 0x99,
                ..AutomationClipInit::default()
            })
            .unwrap();
        assert_eq!(voice.kind_field(), -1);
        assert_eq!(voice.get_i32(field::D370), 0x7FFF_FFFF);
        assert_eq!(voice.get_u64(field::Q374), 0);
        assert_eq!(voice.get_f64(field::F37C), 0.25);
        assert_eq!(voice.get_u64(field::Q384), 0x99);
    }

    #[test]
    fn wrong_class_is_rejected() {
        let mut voice = voice(VoiceKind::Base);
        let error = voice
            .initialize_genplug(GenPlugInit::default())
            .unwrap_err();
        assert_eq!(
            error,
            MixerError::WrongVoiceKind {
                actual: VoiceKind::Base,
                expected: VoiceKind::GenPlug
            }
        );
    }

    #[test]
    fn slot_10_mode_precedence_is_exact() {
        let voice = voice(VoiceKind::Base);
        assert_eq!(voice.slot10_mode(3, true), 1);
        assert_eq!(voice.slot10_mode(0, true), 2);
        assert_eq!(voice.slot10_mode(0, false), 1);
    }

    #[test]
    fn every_voice_has_seventeen_slots() {
        for kind in VoiceKind::ALL {
            let voice = voice(kind);
            for index in 0..17 {
                assert!(voice.has_slot(Slot::new(index).unwrap()));
            }
            assert!(Slot::new(17).is_none());
        }
    }

    #[test]
    fn route_record_keeps_every_stored_byte() {
        let mut voice = voice(VoiceKind::Hybrid);
        let mut record = RouteRecord::new();
        assert!(record.set_u32(0x08, 0x1122_3344));
        assert!(record.set_u32(0x1C, 0x5566_7788));
        assert!(voice.set_route(record));
        assert_eq!(voice.route(), Some(record));
        assert_eq!(
            voice.raw()[field::ROUTE + 0x08..][..4],
            0x1122_3344u32.to_le_bytes()
        );
        assert_eq!(
            voice.route().expect("route").u32_at(0x1C),
            Some(0x5566_7788)
        );
    }

    #[test]
    fn send_record_setter_rejects_slot_five() {
        let mut voice = voice(VoiceKind::Hybrid);
        assert!(!voice.set_send(5, SendRecord::default()));
        assert!(voice.set_send(0, SendRecord::default()));
    }

    #[test]
    fn hybrid_sends_copy_the_sample_records() {
        let mut sample = vec![0u8; crate::chan_sample::CHAN_WAV_SAMPLE_SIZE];
        let base = crate::chan_sample::CHAN_SEND_BASE;
        sample[base] = 0x04;
        sample[base + 0x5C..base + 0x60].copy_from_slice(&1i32.to_le_bytes());

        let mut init = HybridInit::default();
        init.set_sends_from_sample(&sample).unwrap();
        assert_eq!(init.sends[0].state, 2);
        assert_eq!(init.sends[0].gain, 1.0);
        assert_eq!(init.sends[1].state, 1);
        assert_eq!(init.sends[1].gain, 0.0);

        let short = vec![0u8; crate::chan_sample::CHAN_SEND_END - 1];
        assert_eq!(
            init.set_sends_from_sample(&short),
            Err(MixerError::BufferTooShort {
                needed: crate::chan_sample::CHAN_SEND_END,
                available: crate::chan_sample::CHAN_SEND_END - 1,
            })
        );
    }
}
