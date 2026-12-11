//! Mixer buffer geometry, loop window and sample-copy selection.
//!
//! The buffer object at voice `+0x2E8` is a `TResampler` instance (unit
//! `DSP_Resample`, class ref `0x278980`, 352 bytes). Both voice slot-15
//! bodies load that class ref from `0x2788B8` and call constructor `0x27D070`.
//! Only the documented prefix is modelled; `BUFFER_MIN_BYTES` is the last field
//! used by this note. The class record and constructor defaults live in
//! `crate::resampler`.
//!
//! `+0x60`/`+0x68` are the loop window, not the play position: `0x27DDA0`
//! stores them as qwords from the source loop points, and the copy bodies read
//! their low dwords. The "catch-up" loops inside the copy bodies are loop
//! wraps. The two copy passes fill one contiguous `2 * mode` staging block
//! around the requested frame.
//!
//! Source: `docs/re-notes/05-mixer-voices.md` sections 4.6 through 4.9.

use crate::MixerError;

/// Byte offset of the source base.
pub const SOURCE: usize = 0x40;
/// Byte offset of the frame-size shift.
pub const FRAME_SHIFT: usize = 0x48;
/// Byte offset of the low range bound.
pub const RANGE_START: usize = 0x50;
/// Byte offset of the high range bound.
pub const RANGE_END: usize = 0x58;
/// Byte offset of the loop start, stored as a qword by `0x27DDA0`.
pub const LOOP_START: usize = 0x60;
/// Byte offset of the loop end, stored as a qword by `0x27DDA0`.
pub const LOOP_END: usize = 0x68;
/// Byte offset of the loop-wrap counter.
pub const LOOP_WRAPS: usize = 0x70;
/// Byte offset of the loop flag.
pub const LOOP: usize = 0x74;
/// Byte offset of the silence flag.
pub const SILENCE: usize = 0x76;
/// Byte offset of the tail/empty pad flag.
pub const PAD_TAIL: usize = 0x77;
/// Byte offset of the allocator context passed to `0x261860`.
pub const ALLOCATOR: usize = 0xB0;
/// Byte offset of the cached source range start (`0x27D200`).
pub const CACHE_START: usize = 0xC0;
/// Byte offset of the cached source range end (`0x27D200`).
pub const CACHE_END: usize = 0xC8;
/// Byte offset of the cache check start, `+0xC0 + 3`.
pub const CACHE_SAFE_START: usize = 0xD0;
/// Byte offset of the cache check end, `+0xC8 - 3`.
pub const CACHE_SAFE_END: usize = 0xD8;
/// Byte offset of the initializer entry value.
pub const ENTRY_100: usize = 0x100;
/// Byte offset of the mode/frame count.
pub const MODE: usize = 0xE4;
/// Byte offset of the allocation base.
pub const ALLOCATION: usize = 0x108;
/// Byte offset of the pivot between the two copy passes.
pub const WRITE_CEILING: usize = 0x110;
/// Byte offset of the allocation size.
pub const ALLOCATION_SIZE: usize = 0x118;
/// Byte offset of the `+0x140` table block.
///
/// The block holds the fraction, pointer and scratch regions described in
/// `crate::callback_tables`.
pub const OUTPUT_TABLE: usize = 0x140;
/// Byte offset of the pointer region inside the table block.
pub const OUTPUT_TABLE_END: usize = 0x148;
/// Byte offset of the scratch region inside the table block.
pub const OUTPUT_TABLE_CURSOR: usize = 0x150;
/// Byte offset of the source channel count.
pub const SOURCE_CHANNELS: usize = 0x4C;
/// Byte offset of the source format code.
pub const SOURCE_FORMAT: usize = 0x4D;
/// Byte offset of the callback pointer.
pub const CALLBACK_F0: usize = 0xF0;
/// Byte offset of the stretch settings/source handle.
pub const STRETCH_78: usize = 0x78;
/// Highest allocation mode written by the callback selection.
pub const MAX_ALLOCATION_MODE: i32 = 0x200;
/// Byte offset of the auxiliary object.
pub const AUXILIARY_F8: usize = 0xF8;

/// Loop threshold written when the first pass has spent its budget.
///
/// The reference uses `0x80000001`, not `i32::MIN`, at `0x27DFFB`,
/// `0x27E20B` and `0x27E40B`.
pub const LOOP_DISABLED: i32 = 0x8000_0001u32 as i32;

/// Smallest storage image that contains every field in this note.
pub const BUFFER_MIN_BYTES: usize = 0x158;

/// Format table at RVA `0xFE881B`, first three entries.
pub const FORMAT_TABLE: [u8; 8] = [1, 2, 3, 0, 0, 1, 5, 2];

/// Copy body selected by the frame shift.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyBody {
    /// `[buffer+0x48] == 1`; 16-bit elements.
    Word,
    /// `[buffer+0x48] == 2`; 32-bit elements.
    Dword,
    /// Any other shift; 64-bit elements. `3` is a loaded 2-channel format-1
    /// source; runtime-proven in `05-mixer-voices.md` 4.8.2.
    Qword,
}

impl CopyBody {
    /// Select the body with the exact `0x27F880` comparisons.
    pub const fn from_shift(shift: i32) -> Self {
        if shift == 1 {
            Self::Word
        } else if shift == 2 {
            Self::Dword
        } else {
            Self::Qword
        }
    }

    /// Element width in bytes.
    pub const fn width(self) -> usize {
        match self {
            Self::Word => 2,
            Self::Dword => 4,
            Self::Qword => 8,
        }
    }

    /// Reference RVA of the copy body.
    pub const fn address(self) -> u32 {
        match self {
            Self::Word => 0x27DFE0,
            Self::Dword => 0x27E1F0,
            Self::Qword => 0x27E3F0,
        }
    }

    /// RVA of the first source read in the body.
    pub const fn first_read(self) -> u32 {
        match self {
            Self::Word => 0x27E07A,
            Self::Dword => 0x27E288,
            Self::Qword => 0x27E48C,
        }
    }

    /// RVA of the first source-data write in the body.
    pub const fn first_write(self) -> u32 {
        match self {
            Self::Word => 0x27E07F,
            Self::Dword => 0x27E28C,
            Self::Qword => 0x27E490,
        }
    }

    /// RVA of the first silence write in the body.
    pub const fn silence_write(self) -> u32 {
        match self {
            Self::Word => 0x27E05B,
            Self::Dword => 0x27E2AF,
            Self::Qword => 0x27E46B,
        }
    }
}

/// Mode bucket chosen by `0x27D360`, with the mode passed to allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CallbackBucket {
    /// One for mode < 3, two for mode == 3, three above.
    pub bucket: u8,
    /// Value passed to `0x27D270`: 1, 3, or the mode capped at 0x200.
    pub mode: i32,
}

/// Select the `+0xF0` bucket with the `0x27D360` branches.
pub const fn callback_bucket(mode: i32) -> CallbackBucket {
    match mode {
        ..=2 => CallbackBucket { bucket: 1, mode: 1 },
        3 => CallbackBucket { bucket: 2, mode: 3 },
        _ => CallbackBucket {
            bucket: 3,
            mode: if mode > MAX_ALLOCATION_MODE {
                MAX_ALLOCATION_MODE
            } else {
                mode
            },
        },
    }
}

/// Qword index into a `+0xF0` table: `bucket * 4 + channels * 2 + plane`.
///
/// `channels` is the count stored at `+0xA0` (1 or 2), not a zero-based index.
pub const fn callback_index(bucket: u8, channels: u8, plane: u8) -> usize {
    bucket as usize * 4 + channels as usize * 2 + plane as usize
}

/// Source metadata at `source+0x4C` and `source+0x4D`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleSource {
    /// Channel count.
    pub channels: u8,
    /// Format code, 0..=2.
    pub format: u8,
}

impl SampleSource {
    /// The empty/default source from `0x291EC0`: two channels, format 0.
    pub const EMPTY: Self = Self {
        channels: 2,
        format: 0,
    };

    /// The loaded stereo source: two channels, format 1. Runtime-proven by
    /// the command-line render trace in `05-mixer-voices.md` 4.8.2.
    pub const LOADED_STEREO: Self = Self {
        channels: 2,
        format: 1,
    };

    /// Read the metadata from a sample-object byte image: channels at
    /// `+0x4C`, format at `+0x4D`. The AudioClip voice holds this object at
    /// `+0x0C`; `0x2903C0` writes the bytes and `0x27DDA0` reads them.
    pub fn from_object_bytes(bytes: &[u8]) -> Option<Self> {
        let channels = *bytes.get(SOURCE_CHANNELS)?;
        let format = *bytes.get(SOURCE_FORMAT)?;
        Self::new(channels, format).ok()
    }

    /// Build a source and reject zero channels or an unknown format.
    pub const fn new(channels: u8, format: u8) -> Result<Self, MixerError> {
        if channels == 0 {
            return Err(MixerError::InvalidChannels(channels));
        }
        if format >= FORMAT_TABLE.len() as u8 {
            return Err(MixerError::InvalidFormat(format));
        }
        Ok(Self { channels, format })
    }

    /// The `+0x48` value: `table[format] + channels - 1`.
    pub const fn frame_shift(self) -> i32 {
        FORMAT_TABLE[self.format as usize] as i32 + self.channels as i32 - 1
    }

    /// Number of format codes represented by the dumped table.
    pub const fn format_count() -> usize {
        FORMAT_TABLE.len()
    }

    /// The copy body selected by this source.
    pub const fn copy_body(self) -> CopyBody {
        CopyBody::from_shift(self.frame_shift())
    }
}

/// The documented buffer state. The storage is a byte image to keep padding
/// and unobserved fields intact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Buffer {
    bytes: [u8; BUFFER_MIN_BYTES],
}

impl Default for Buffer {
    fn default() -> Self {
        Self::new()
    }
}

impl Buffer {
    /// A zeroed buffer prefix.
    pub const fn new() -> Self {
        Self {
            bytes: [0u8; BUFFER_MIN_BYTES],
        }
    }

    /// Raw object prefix.
    pub const fn raw(&self) -> &[u8; BUFFER_MIN_BYTES] {
        &self.bytes
    }

    /// Mutable raw object prefix.
    pub fn raw_mut(&mut self) -> &mut [u8; BUFFER_MIN_BYTES] {
        &mut self.bytes
    }

    /// Source base handle at `+0x40`.
    pub fn source(&self) -> u64 {
        self.get_u64(SOURCE)
    }

    /// Set source base handle.
    pub fn set_source(&mut self, handle: u64) {
        self.put_u64(SOURCE, handle);
    }

    /// Frame shift at `+0x48`.
    pub fn frame_shift(&self) -> i32 {
        self.get_i32(FRAME_SHIFT)
    }

    /// Set the frame shift from a source object.
    pub fn apply_source(&mut self, source: SampleSource) {
        self.put_i32(FRAME_SHIFT, source.frame_shift());
    }

    /// Set any frame shift directly.
    pub fn set_frame_shift(&mut self, shift: i32) {
        self.put_i32(FRAME_SHIFT, shift);
    }

    /// Low valid-range bound.
    pub fn range_start(&self) -> i64 {
        self.get_i64(RANGE_START)
    }

    /// High valid-range bound.
    pub fn range_end(&self) -> i64 {
        self.get_i64(RANGE_END)
    }

    /// Set both valid-range bounds.
    pub fn set_range(&mut self, start: i64, end: i64) {
        self.put_i64(RANGE_START, start);
        self.put_i64(RANGE_END, end);
    }

    /// Loop start at `+0x60`.
    pub fn loop_start(&self) -> i64 {
        self.get_i64(LOOP_START)
    }

    /// Loop end at `+0x68`, exclusive.
    pub fn loop_end(&self) -> i64 {
        self.get_i64(LOOP_END)
    }

    /// Set both loop bounds.
    pub fn set_loop(&mut self, start: i64, end: i64) {
        self.put_i64(LOOP_START, start);
        self.put_i64(LOOP_END, end);
    }

    /// Loop length used by both copy passes: `+0x68 - +0x60`.
    pub fn loop_length(&self) -> i64 {
        self.loop_end().saturating_sub(self.loop_start())
    }

    /// Loop-wrap counter at `+0x70`.
    ///
    /// `0x27DDA0` clears it. `0x27F466` adds one per time wrap and calls
    /// `0x27D200` when it becomes 1. The first copy pass spends it as a wrap
    /// budget and never writes it back.
    pub fn loop_wraps(&self) -> i32 {
        self.get_i32(LOOP_WRAPS)
    }

    /// Set the loop-wrap counter.
    pub fn set_loop_wraps(&mut self, value: i32) {
        self.put_i32(LOOP_WRAPS, value);
    }

    /// Loop flag at `+0x74`.
    pub fn looping(&self) -> bool {
        self.bytes[LOOP] != 0
    }

    /// Set the loop flag.
    pub fn set_looping(&mut self, value: bool) {
        self.bytes[LOOP] = u8::from(value);
    }

    /// Silence flag at `+0x76`.
    pub fn silence(&self) -> bool {
        self.bytes[SILENCE] != 0
    }

    /// Set the silence flag.
    pub fn set_silence(&mut self, value: bool) {
        self.bytes[SILENCE] = u8::from(value);
    }

    /// Tail/empty pad flag at `+0x77`.
    ///
    /// It has two observed uses. The empty-range branch calls the clear helper
    /// when it is set (0x27EBDC). The non-looping tail branch stages the rest
    /// of the block and clamps the result instead of stopping (0x27F4A9).
    pub fn pad_tail(&self) -> bool {
        self.bytes[PAD_TAIL] != 0
    }

    /// Set the tail/empty pad flag.
    pub fn set_pad_tail(&mut self, value: bool) {
        self.bytes[PAD_TAIL] = u8::from(value);
    }

    /// Allocator context at `+0xB0`.
    pub fn allocator(&self) -> u64 {
        self.get_u64(ALLOCATOR)
    }

    /// Set the allocator context.
    pub fn set_allocator(&mut self, handle: u64) {
        self.put_u64(ALLOCATOR, handle);
    }

    /// Initializer entry value at `+0x100`.
    pub fn entry_100(&self) -> u32 {
        self.get_u32(ENTRY_100)
    }

    /// Set the initializer entry value at `+0x100`.
    pub fn set_entry_100(&mut self, value: u32) {
        self.put_u32(ENTRY_100, value);
    }

    /// Mode/frame count at `+0xE4`.
    pub fn mode(&self) -> i32 {
        self.get_i32(MODE)
    }

    /// Set mode/frame count.
    pub fn set_mode(&mut self, value: i32) {
        self.put_i32(MODE, value);
    }

    /// Allocation handle at `+0x108`.
    pub fn allocation(&self) -> u64 {
        self.get_u64(ALLOCATION)
    }

    /// Pivot between the two copy passes at `+0x110`.
    pub fn write_ceiling(&self) -> u64 {
        self.get_u64(WRITE_CEILING)
    }

    /// Allocation size at `+0x118`.
    pub fn allocation_size(&self) -> u32 {
        self.get_u32(ALLOCATION_SIZE)
    }

    /// Apply the documented allocation fields from `0x27D270`.
    ///
    /// The mode must be at least 1. The byte size is
    /// `2 * mode << shift`, rounded up to 32 bytes. The pivot is
    /// `base + ((mode - 1) << shift)`. `0x27D281` also writes `+0xE4`.
    pub fn set_allocation(&mut self, base: u64, mode: i32) -> Result<(), MixerError> {
        if mode < 1 {
            return Err(MixerError::InvalidMode(mode));
        }
        let shift = self.frame_shift();
        if !(0..=31).contains(&shift) {
            return Err(MixerError::InvalidFrameShift(shift));
        }
        let raw_size = (2i64 * mode as i64)
            .checked_shl(shift as u32)
            .ok_or(MixerError::InvalidMode(mode))?;
        let rounded = raw_size
            .checked_add(31)
            .ok_or(MixerError::InvalidMode(mode))?;
        let size = u32::try_from(rounded & !31).map_err(|_| MixerError::InvalidMode(mode))?;
        let ceiling = base
            .checked_add(((mode - 1) as u64) << shift)
            .ok_or(MixerError::InvalidMode(mode))?;
        self.put_u64(ALLOCATION, base);
        self.put_u64(WRITE_CEILING, ceiling);
        self.put_u32(ALLOCATION_SIZE, size);
        self.set_mode(mode);
        Ok(())
    }

    /// Element index of the `+0x110` pivot, `mode - 1`.
    pub fn staging_pivot(&self) -> usize {
        let mode = self.mode();
        if mode < 1 {
            0
        } else {
            (mode - 1) as usize
        }
    }

    /// Element count of the staging block, `2 * mode`.
    pub fn staging_len(&self) -> usize {
        (self.mode().max(0) as usize).saturating_mul(2)
    }

    /// Resolve the allocation, staging and cached-range fields together.
    pub fn geometry(&self) -> BufferGeometry {
        BufferGeometry {
            allocation: self.allocation(),
            write_ceiling: self.write_ceiling(),
            allocation_bytes: self.allocation_size(),
            mode: self.mode(),
            frame_shift: self.frame_shift(),
            staging_elements: self.staging_len(),
            cached_start: self.cached_start(),
            cached_end: self.cached_end(),
        }
    }

    /// Selected copy body.
    pub fn copy_body(&self) -> CopyBody {
        CopyBody::from_shift(self.frame_shift())
    }

    /// Copy one frame with this buffer's body, silence flag and range.
    pub fn copy_frame(
        &self,
        source: &[u8],
        position: i64,
        output: &mut [u8],
        output_index: usize,
    ) -> Result<(), MixerError> {
        FrameCopy::new(self.copy_body(), self.silence()).copy_frame(
            source,
            position,
            self.range_start(),
            self.range_end(),
            output,
            output_index,
        )
    }

    /// Fill the whole staging allocation around one source frame.
    ///
    /// Working label. The copy bodies fill two halves of
    /// `[+0x108, +0x108 + 2 * mode)`. The first pass copies `mode` frames at
    /// and before `position` downwards from the `+0x110` pivot. The second
    /// copies `mode` frames after it upwards from the pivot. The frame at
    /// `position` lands at element `mode - 1`, so the block holds the frames
    /// `position - mode + 1 ..= position + mode` in ascending order.
    ///
    /// The per-frame loop wrap runs before each frame, as in the reference.
    /// The copy path works in 32-bit frame positions, so `position` is
    /// truncated to `i32` like the body's `edx`. `source` and `output` are
    /// staging data, not the final mix.
    pub fn stage_block(
        &self,
        source: &[u8],
        position: i64,
        output: &mut [u8],
    ) -> Result<(), MixerError> {
        let mode = self.mode();
        if mode < 1 {
            return Err(MixerError::InvalidMode(mode));
        }
        let mode = mode as usize;
        let width = self.copy_body().width();
        let needed = mode.saturating_mul(2).saturating_mul(width);
        if output.len() < needed {
            return Err(MixerError::StagingTooShort {
                needed,
                available: output.len(),
            });
        }
        let pivot = mode - 1;
        let mut budget = self.loop_wraps();
        let mut pos = position as i32;
        for k in 0..mode {
            let (wrapped, remaining) = self.wrap_before_loop(pos, budget);
            budget = remaining;
            self.copy_frame(source, wrapped as i64, output, pivot - k)?;
            pos = wrapped.wrapping_sub(1);
        }
        let mut pos = (position as i32).wrapping_add(1);
        for k in 1..=mode {
            let wrapped = self.wrap_at_loop_end(pos);
            self.copy_frame(source, wrapped as i64, output, pivot + k)?;
            pos = wrapped.wrapping_add(1);
        }
        Ok(())
    }

    /// The first-pass wrap: add the loop length while the position is before
    /// the loop start (`0x27DFFB`/`0x27E20B`/`0x27E40B`).
    ///
    /// A spent budget stops the wrap the way the `LOOP_DISABLED` sentinel does
    /// in the reference.
    ///
    /// The reference spends at most `budget` (`+0x70`) steps, then sets its
    /// threshold to `0x80000001` to stop. It returns the moved position and
    /// the remaining budget. A non-positive loop length stops the wrap: the
    /// reference would spend the budget instead, and `0x27DDA0` is expected to
    /// store an end above the start.
    pub fn wrap_before_loop(&self, position: i32, budget: i32) -> (i32, i32) {
        let length = self.loop_length() as i32;
        if length <= 0 || budget <= 0 {
            return (position, budget);
        }
        let threshold = self.loop_start() as i32;
        if position >= threshold {
            return (position, budget);
        }
        // Same result as repeated wrapping adds, with the budget as the cap.
        let span = (threshold as i64 - position as i64 + length as i64 - 1) / length as i64;
        let steps = span.min(budget as i64) as i32;
        (
            position.wrapping_add(length.wrapping_mul(steps)),
            budget - steps,
        )
    }

    /// The second-pass wrap: subtract the loop length while the position is at
    /// or after the loop end (`0x27E303`..`0x27E344`).
    ///
    /// The reference only wraps when `+0x74` is set; with the flag clear it
    /// uses `0x7FFFFFFF` as the threshold, which no reachable position meets.
    pub fn wrap_at_loop_end(&self, position: i32) -> i32 {
        if !self.looping() {
            return position;
        }
        let length = self.loop_length() as i32;
        if length <= 0 {
            return position;
        }
        let end = self.loop_end() as i32;
        if position < end {
            return position;
        }
        // Same result as repeated wrapping subtractions.
        let steps = (position as i64 - end as i64) / length as i64 + 1;
        position.wrapping_sub((length as i64 * steps) as i32)
    }

    /// Cached source range start at `+0xC0`.
    pub fn cached_start(&self) -> i64 {
        self.get_i64(CACHE_START)
    }

    /// Cached source range end at `+0xC8`.
    pub fn cached_end(&self) -> i64 {
        self.get_i64(CACHE_END)
    }

    /// Cache check start at `+0xD0`.
    pub fn cache_safe_start(&self) -> i64 {
        self.get_i64(CACHE_SAFE_START)
    }

    /// Cache check end at `+0xD8`.
    pub fn cache_safe_end(&self) -> i64 {
        self.get_i64(CACHE_SAFE_END)
    }

    /// True when the cached range cannot serve a block that starts at `first`
    /// and ends at `last` (`0x27F167`/`0x27F1AC`).
    ///
    /// The reference compares the block start and end time against `+0xD0`
    /// and `+0xD8`, which are the cached range shrunk by three frames.
    pub fn needs_restage(&self, first: i64, last: i64) -> bool {
        first >= self.cache_safe_start() || last >= self.cache_safe_end()
    }

    /// Set the cached source range with the exact `0x27D200` arithmetic.
    ///
    /// The anchor is the loop start once `+0x70` is non-zero, otherwise the
    /// range start. Both bounds shift by `mode - 1` and `-mode`. The check
    /// bounds are the same range shrunk by three frames at each end.
    pub fn set_cached_range(&mut self) {
        let mode = self.mode() as i64;
        let anchor = if self.loop_wraps() > 0 {
            self.loop_start()
        } else {
            self.range_start()
        };
        let start = anchor + mode - 1;
        let end = self.loop_end() - mode;
        self.put_i64(CACHE_START, start);
        self.put_i64(CACHE_END, end);
        self.put_i64(CACHE_SAFE_START, start + 3);
        self.put_i64(CACHE_SAFE_END, end - 3);
    }

    /// Output table pointer at `+0x140`.
    pub fn output_table(&self) -> u64 {
        self.get_u64(OUTPUT_TABLE)
    }

    /// Output table end at `+0x148`.
    pub fn output_table_end(&self) -> u64 {
        self.get_u64(OUTPUT_TABLE_END)
    }

    /// Output table cursor at `+0x150`.
    pub fn output_table_cursor(&self) -> u64 {
        self.get_u64(OUTPUT_TABLE_CURSOR)
    }

    /// Set the three output-table handles.
    pub fn set_output_table(&mut self, start: u64, end: u64, cursor: u64) {
        self.put_u64(OUTPUT_TABLE, start);
        self.put_u64(OUTPUT_TABLE_END, end);
        self.put_u64(OUTPUT_TABLE_CURSOR, cursor);
    }

    /// Classify one output frame against the non-looping tail branch
    /// (0x27F3F6-0x27F4D3).
    ///
    /// The caller keeps its first `StageAndCut` and treats later frames as
    /// `Continue`; the block result is clamped to that frame (0x27F743).
    pub fn tail_action(&self, position: i32) -> TailAction {
        if self.looping() || position < self.loop_end() as i32 {
            TailAction::Continue
        } else if self.pad_tail() {
            TailAction::StageAndCut
        } else {
            TailAction::Stop
        }
    }

    /// Callback pointer at `+0xF0`.
    pub fn callback(&self) -> u64 {
        self.get_u64(CALLBACK_F0)
    }

    /// True when `+0x78` is non-zero, the gate for the `+0xF8` stretch object.
    pub fn has_stretch(&self) -> bool {
        self.get_u64(STRETCH_78) != 0
    }

    /// Auxiliary object at `+0xF8`.
    pub fn auxiliary(&self) -> u64 {
        self.get_u64(AUXILIARY_F8)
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

    fn put_i32(&mut self, offset: usize, value: i32) {
        self.put_u32(offset, value as u32);
    }

    fn get_u64(&self, offset: usize) -> u64 {
        let raw = &self.bytes[offset..offset + 8];
        u64::from_le_bytes(raw.try_into().expect("eight bytes"))
    }

    fn put_u64(&mut self, offset: usize, value: u64) {
        self.bytes[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
    }

    fn get_i64(&self, offset: usize) -> i64 {
        self.get_u64(offset) as i64
    }

    fn put_i64(&mut self, offset: usize, value: i64) {
        self.put_u64(offset, value as u64);
    }
}

/// One resolved view of the buffer allocation and staging window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferGeometry {
    /// Allocation base at `+0x108`.
    pub allocation: u64,
    /// Backward write ceiling at `+0x110`.
    pub write_ceiling: u64,
    /// Bytes in the staging allocation.
    pub allocation_bytes: u32,
    /// Frame count `mode` at `+0xE4`.
    pub mode: i32,
    /// Frame shift at `+0x48`.
    pub frame_shift: i32,
    /// Staging elements, `2 * mode`.
    pub staging_elements: usize,
    /// Cached range start at `+0xC0`.
    pub cached_start: i64,
    /// Cached range end at `+0xC8`.
    pub cached_end: i64,
}

/// What the render loop does at the end of a non-looping source.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TailAction {
    /// The frame is before the end; stage and count it.
    Continue,
    /// Stop before the frame; the block result ends here.
    Stop,
    /// Stage and count the frame, then clamp the block result to it.
    StageAndCut,
}

/// One copy-body operation: copy one element or write silence.
///
/// The two-pass staging fill is `Buffer::stage_block`. This type covers one
/// frame: the proven read/write width, the range clamp and the silence pad.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameCopy {
    /// Body selected by the frame shift.
    pub body: CopyBody,
    /// Silence branch flag.
    pub silence: bool,
}

/// Source choice for one copied frame.
///
/// The branches at `0x27E03B`, `0x27E24B` and `0x27E44B` clamp a position to
/// the valid range and let the silence flag skip the read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramePick {
    /// Read the source frame at this index.
    Source(usize),
    /// Write zero and do not read the source.
    Silence,
}

impl FrameCopy {
    /// Build a copy operation from buffer state.
    pub const fn new(body: CopyBody, silence: bool) -> Self {
        Self { body, silence }
    }

    /// Choose the source frame with the three body branches.
    ///
    /// A frame before `start` repeats the first valid frame. A frame at or
    /// after `end` repeats the last valid frame. The silence flag replaces
    /// both out-of-range samples with zeros. An in-range frame always reads
    /// the source: the bodies have no silence test on that path.
    ///
    /// The reference has no range guard. This function rejects a negative
    /// start or an empty range so a bad range cannot index outside the source.
    pub fn pick(&self, position: i64, start: i64, end: i64) -> Result<FramePick, MixerError> {
        if start < 0 || end <= start {
            return Err(MixerError::InvalidRange { start, end });
        }
        if position < start {
            return Ok(self.pad_or(start as usize));
        }
        if position >= end {
            return Ok(self.pad_or((end - 1) as usize));
        }
        Ok(FramePick::Source(position as usize))
    }

    fn pad_or(&self, index: usize) -> FramePick {
        if self.silence {
            FramePick::Silence
        } else {
            FramePick::Source(index)
        }
    }

    /// Copy one frame with the range clamp and the out-of-range zero pad.
    pub fn copy_frame(
        &self,
        source: &[u8],
        position: i64,
        start: i64,
        end: i64,
        output: &mut [u8],
        output_index: usize,
    ) -> Result<(), MixerError> {
        match self.pick(position, start, end)? {
            FramePick::Silence => {
                FrameCopy::new(self.body, true).copy_element(source, 0, output, output_index)
            }
            FramePick::Source(index) => {
                // The silence flag only pads out-of-range frames, so the
                // in-range copy must run with it cleared.
                FrameCopy::new(self.body, false).copy_element(source, index, output, output_index)
            }
        }
    }

    /// Copy one source element to one destination element.
    ///
    /// A set `silence` flag writes zeros instead. `copy_frame` clears it for
    /// in-range frames, because the reference does not mute them.
    pub fn copy_element(
        &self,
        source: &[u8],
        source_index: usize,
        output: &mut [u8],
        output_index: usize,
    ) -> Result<(), MixerError> {
        let width = self.body.width();
        let output_offset = output_index
            .checked_mul(width)
            .ok_or(MixerError::OutputOutOfBounds)?;
        let output_end = output_offset
            .checked_add(width)
            .ok_or(MixerError::OutputOutOfBounds)?;
        if output_end > output.len() {
            return Err(MixerError::OutputOutOfBounds);
        }
        if self.silence {
            output[output_offset..output_end].fill(0);
            return Ok(());
        }
        let source_offset = source_index
            .checked_mul(width)
            .ok_or(MixerError::OutputOutOfBounds)?;
        let source_end = source_offset
            .checked_add(width)
            .ok_or(MixerError::OutputOutOfBounds)?;
        if source_end > source.len() {
            return Err(MixerError::BufferTooShort {
                needed: source_end,
                available: source.len(),
            });
        }
        output[output_offset..output_end].copy_from_slice(&source[source_offset..source_end]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp_source(frames: u32) -> Vec<u8> {
        let mut source = vec![0u8; frames as usize * 4];
        for frame in 0..frames {
            let offset = frame as usize * 4;
            source[offset..offset + 4].copy_from_slice(&frame.to_le_bytes());
        }
        source
    }

    fn dwords(bytes: &[u8]) -> Vec<u32> {
        bytes
            .chunks_exact(4)
            .map(|chunk| u32::from_le_bytes(chunk.try_into().unwrap()))
            .collect()
    }

    #[test]
    fn format_table_and_empty_source_are_exact() {
        assert_eq!(FORMAT_TABLE, [1, 2, 3, 0, 0, 1, 5, 2]);
        assert_eq!(SampleSource::EMPTY.frame_shift(), 2);
        assert_eq!(SampleSource::EMPTY.copy_body(), CopyBody::Dword);
        assert_eq!(SampleSource::EMPTY.copy_body().address(), 0x27E1F0);
    }

    #[test]
    fn loaded_stereo_selects_qword_body() {
        assert_eq!(SampleSource::LOADED_STEREO.frame_shift(), 3);
        assert_eq!(SampleSource::LOADED_STEREO.copy_body(), CopyBody::Qword);
        assert_eq!(SampleSource::LOADED_STEREO.copy_body().address(), 0x27E3F0);
    }

    #[test]
    fn format_one_stereo_trace_uses_the_qword_body() {
        // Command-line render (05-mixer-voices.md 4.8.2): a 2-channel
        // format-1 AudioClip source wrote +0x48 = 3 and ran 0x27E3F0.
        let trace = SampleSource::new(2, 1).unwrap();
        assert_eq!(trace.frame_shift(), 3);
        assert_eq!(trace.copy_body(), CopyBody::Qword);
        assert_eq!(trace.copy_body().address(), 0x27E3F0);
    }

    #[test]
    fn mono_sources_follow_the_four_cases() {
        let mono16 = SampleSource::new(1, 0).unwrap();
        let mono32 = SampleSource::new(1, 1).unwrap();
        assert_eq!(mono16.frame_shift(), 1);
        assert_eq!(mono16.copy_body(), CopyBody::Word);
        assert_eq!(mono16.copy_body().address(), 0x27DFE0);
        assert_eq!(mono32.frame_shift(), 2);
        assert_eq!(mono32.copy_body(), CopyBody::Dword);
    }

    #[test]
    fn source_metadata_reads_the_object_bytes() {
        let mut object = [0u8; 0x50];
        object[SOURCE_CHANNELS] = 2;
        object[SOURCE_FORMAT] = 1;
        assert_eq!(
            SampleSource::from_object_bytes(&object),
            Some(SampleSource::LOADED_STEREO)
        );
        object[SOURCE_FORMAT] = 0;
        assert_eq!(
            SampleSource::from_object_bytes(&object),
            Some(SampleSource::EMPTY)
        );
        assert_eq!(SampleSource::from_object_bytes(&object[..0x4D]), None);
    }

    #[test]
    fn invalid_sources_are_rejected() {
        assert_eq!(SampleSource::new(0, 0), Err(MixerError::InvalidChannels(0)));
        assert_eq!(SampleSource::new(2, 8), Err(MixerError::InvalidFormat(8)));
        assert_eq!(SampleSource::format_count(), 8);
    }

    #[test]
    fn dumped_format_entries_are_kept() {
        assert_eq!(FORMAT_TABLE, [1, 2, 3, 0, 0, 1, 5, 2]);
        let format_3 = SampleSource::new(2, 3).unwrap();
        assert_eq!(format_3.frame_shift(), 1);
        assert_eq!(format_3.copy_body(), CopyBody::Word);
    }

    #[test]
    fn copy_body_metadata_matches_the_dumps() {
        assert_eq!(CopyBody::Word.first_read(), 0x27E07A);
        assert_eq!(CopyBody::Word.first_write(), 0x27E07F);
        assert_eq!(CopyBody::Word.silence_write(), 0x27E05B);
        assert_eq!(CopyBody::Dword.first_read(), 0x27E288);
        assert_eq!(CopyBody::Dword.first_write(), 0x27E28C);
        assert_eq!(CopyBody::Dword.silence_write(), 0x27E2AF);
        assert_eq!(CopyBody::Qword.first_read(), 0x27E48C);
        assert_eq!(CopyBody::Qword.first_write(), 0x27E490);
        assert_eq!(CopyBody::Qword.silence_write(), 0x27E46B);
    }

    #[test]
    fn allocation_uses_two_times_mode_shifted() {
        let mut buffer = Buffer::new();
        buffer.apply_source(SampleSource::LOADED_STEREO);
        buffer.set_allocation(0x1000, 5).unwrap();
        assert_eq!(buffer.mode(), 5);
        assert_eq!(buffer.allocation(), 0x1000);
        assert_eq!(buffer.allocation_size(), 96); // 2*5*8 = 80, rounded to 32
        assert_eq!(buffer.write_ceiling(), 0x1020); // 0x1000 + (4 << 3)
        assert_eq!(buffer.copy_body(), CopyBody::Qword);
    }

    #[test]
    fn allocation_rounds_to_thirty_two_bytes() {
        let mut buffer = Buffer::new();
        buffer.apply_source(SampleSource::EMPTY);
        buffer.set_allocation(0, 3).unwrap();
        assert_eq!(buffer.allocation_size(), 32);
        assert_eq!(buffer.write_ceiling(), 8);
    }

    #[test]
    fn allocation_rejects_bad_mode_or_shift() {
        let mut buffer = Buffer::new();
        assert_eq!(buffer.set_allocation(0, 0), Err(MixerError::InvalidMode(0)));
        buffer.set_frame_shift(32);
        assert_eq!(
            buffer.set_allocation(0, 2),
            Err(MixerError::InvalidFrameShift(32))
        );
    }

    #[test]
    fn geometry_resolves_the_allocated_staging_window() {
        let mut buffer = Buffer::new();
        buffer.apply_source(SampleSource::LOADED_STEREO);
        buffer.set_allocation(0x2_0000, 4).unwrap();
        buffer.set_range(0, 100);
        buffer.set_loop(40, 60);
        buffer.set_cached_range();
        let geometry = buffer.geometry();
        assert_eq!(geometry.allocation, 0x2_0000);
        assert_eq!(geometry.write_ceiling, 0x2_0018);
        assert_eq!(geometry.allocation_bytes, 64);
        assert_eq!(geometry.mode, 4);
        assert_eq!(geometry.frame_shift, 3);
        assert_eq!(geometry.staging_elements, 8);
        assert_eq!(geometry.cached_start, 3);
        assert_eq!(geometry.cached_end, 56);
    }

    #[test]
    fn write_ceiling_is_the_staging_pivot() {
        let mut buffer = Buffer::new();
        buffer.apply_source(SampleSource::LOADED_STEREO);
        buffer.set_allocation(0x2000, 5).unwrap();
        let pivot = (buffer.write_ceiling() - buffer.allocation()) >> buffer.frame_shift();
        assert_eq!(pivot, buffer.staging_pivot() as u64);
        assert_eq!(buffer.staging_pivot(), 4);
        assert_eq!(buffer.staging_len(), 10);
    }

    #[test]
    fn every_documented_buffer_field_has_its_offset() {
        let mut buffer = Buffer::new();
        buffer.set_source(1);
        buffer.apply_source(SampleSource::LOADED_STEREO);
        buffer.set_range(-1, 99);
        buffer.set_loop(7, 8);
        buffer.set_loop_wraps(9);
        buffer.set_looping(true);
        buffer.set_silence(true);
        buffer.set_pad_tail(true);
        buffer.set_allocator(15);
        buffer.set_mode(4);
        buffer.set_output_table(10, 11, 12);
        buffer.put_u64(CALLBACK_F0, 13);
        buffer.put_u64(AUXILIARY_F8, 14);
        assert_eq!(buffer.source(), 1);
        assert_eq!(buffer.frame_shift(), 3);
        assert_eq!(buffer.range_start(), -1);
        assert_eq!(buffer.range_end(), 99);
        assert_eq!(buffer.loop_start(), 7);
        assert_eq!(buffer.loop_end(), 8);
        assert_eq!(buffer.loop_length(), 1);
        assert_eq!(buffer.loop_wraps(), 9);
        assert!(buffer.looping());
        assert!(buffer.silence());
        assert!(buffer.pad_tail());
        assert_eq!(buffer.allocator(), 15);
        assert_eq!(buffer.mode(), 4);
        buffer.set_entry_100(21);
        assert_eq!(buffer.entry_100(), 21);
        assert_eq!(buffer.output_table(), 10);
        assert_eq!(buffer.output_table_end(), 11);
        assert_eq!(buffer.output_table_cursor(), 12);
        assert_eq!(buffer.callback(), 13);
        assert_eq!(buffer.auxiliary(), 14);
    }

    #[test]
    fn buffer_fields_have_literal_offsets() {
        let mut buffer = Buffer::new();
        buffer.apply_source(SampleSource::LOADED_STEREO);
        buffer.set_mode(7);
        buffer.set_entry_100(0x11223344);
        buffer.set_loop(0x01020304, 0x05060708);
        assert_eq!(&buffer.raw()[0x48..0x4C], &3i32.to_le_bytes());
        assert_eq!(&buffer.raw()[0xE4..0xE8], &7i32.to_le_bytes());
        assert_eq!(&buffer.raw()[0x100..0x104], &0x11223344u32.to_le_bytes());
        assert_eq!(&buffer.raw()[0x60..0x68], &0x01020304u64.to_le_bytes());
        assert_eq!(&buffer.raw()[0x68..0x70], &0x05060708u64.to_le_bytes());
    }

    #[test]
    fn staging_block_fills_both_sides_of_the_pivot() {
        let mut buffer = Buffer::new();
        buffer.apply_source(SampleSource::EMPTY);
        buffer.set_allocation(0x1000, 3).unwrap();
        buffer.set_range(0, 100);
        let source = ramp_source(100);
        let mut output = [0xAAu8; 24];
        buffer.stage_block(&source, 50, &mut output).unwrap();
        assert_eq!(dwords(&output), vec![48, 49, 50, 51, 52, 53]);
        assert_eq!(buffer.staging_pivot(), 2);
    }

    #[test]
    fn staging_block_needs_the_whole_allocation() {
        let mut buffer = Buffer::new();
        buffer.apply_source(SampleSource::EMPTY);
        buffer.set_allocation(0, 3).unwrap();
        buffer.set_range(0, 10);
        let source = ramp_source(10);
        let mut short = [0u8; 23];
        assert_eq!(
            buffer.stage_block(&source, 5, &mut short),
            Err(MixerError::StagingTooShort {
                needed: 24,
                available: 23
            })
        );
        buffer.set_mode(0);
        assert_eq!(
            buffer.stage_block(&source, 5, &mut short),
            Err(MixerError::InvalidMode(0))
        );
    }

    #[test]
    fn staging_block_keeps_stereo_pairs_together() {
        let mut buffer = Buffer::new();
        buffer.apply_source(SampleSource::LOADED_STEREO);
        buffer.set_allocation(0, 2).unwrap();
        buffer.set_range(0, 10);
        let mut source = Vec::new();
        for frame in 0..10u32 {
            source.extend_from_slice(&frame.to_le_bytes());
            source.extend_from_slice(&(100 + frame).to_le_bytes());
        }
        let mut output = [0u8; 32];
        buffer.stage_block(&source, 2, &mut output).unwrap();
        let values = dwords(&output);
        assert_eq!(values, [1, 101, 2, 102, 3, 103, 4, 104]);
    }

    #[test]
    fn staging_block_wraps_the_source_at_the_loop() {
        let mut buffer = Buffer::new();
        buffer.apply_source(SampleSource::EMPTY);
        buffer.set_allocation(0, 2).unwrap();
        buffer.set_range(0, 40);
        buffer.set_loop(10, 20);
        buffer.set_looping(true);
        buffer.set_loop_wraps(1);
        let source = ramp_source(40);
        let mut output = [0u8; 16];
        buffer.stage_block(&source, 9, &mut output).unwrap();
        // 9 is before the loop start, so the first pass spends its one wrap on
        // 19. The next frame is 18 and the budget is gone. The backwards pass
        // writes 19 at the pivot and 18 one element lower.
        assert_eq!(dwords(&output), vec![18, 19, 10, 11]);
    }

    #[test]
    fn backwards_pass_wraps_before_the_loop_start() {
        let mut buffer = Buffer::new();
        buffer.set_loop(10, 20);
        assert_eq!(buffer.loop_length(), 10);
        assert_eq!(buffer.wrap_before_loop(7, 4), (17, 3));
        assert_eq!(buffer.wrap_before_loop(7, 1), (17, 0));
        assert_eq!(buffer.wrap_before_loop(7, 0), (7, 0));
        assert_eq!(buffer.wrap_before_loop(15, 4), (15, 4));
    }

    #[test]
    fn forwards_pass_wraps_only_at_the_loop_end() {
        let mut buffer = Buffer::new();
        buffer.set_loop(10, 20);
        assert_eq!(buffer.wrap_at_loop_end(25), 25);
        buffer.set_looping(true);
        assert_eq!(buffer.wrap_at_loop_end(25), 15);
        assert_eq!(buffer.wrap_at_loop_end(20), 10);
        assert_eq!(buffer.wrap_at_loop_end(19), 19);
        assert_eq!(buffer.wrap_at_loop_end(31), 11);
    }

    #[test]
    fn wrap_arithmetic_handles_extreme_positions() {
        let mut buffer = Buffer::new();
        buffer.set_loop(0, 1);
        buffer.set_looping(true);
        assert_eq!(buffer.wrap_at_loop_end(i32::MAX), 0);
        assert_eq!(buffer.wrap_before_loop(i32::MIN, 3), (i32::MIN + 3, 0));
        assert_eq!(buffer.wrap_before_loop(i32::MIN, i32::MAX), (-1, 0));
    }

    #[test]
    fn degenerate_loop_is_not_wrapped() {
        let mut buffer = Buffer::new();
        buffer.set_loop(10, 10);
        buffer.set_looping(true);
        assert_eq!(buffer.wrap_before_loop(7, 5), (7, 5));
        assert_eq!(buffer.wrap_at_loop_end(25), 25);
        buffer.set_loop(20, 10);
        assert_eq!(buffer.wrap_before_loop(7, 5), (7, 5));
        assert_eq!(buffer.wrap_at_loop_end(25), 25);
    }

    #[test]
    fn restage_check_uses_the_cached_bounds() {
        let mut buffer = Buffer::new();
        buffer.set_range(0, 100);
        buffer.set_loop(40, 60);
        buffer.set_mode(4);
        buffer.set_cached_range();
        assert_eq!(
            (buffer.cache_safe_start(), buffer.cache_safe_end()),
            (6, 53)
        );
        assert!(!buffer.needs_restage(5, 52));
        assert!(buffer.needs_restage(6, 52));
        assert!(buffer.needs_restage(5, 53));
    }

    #[test]
    fn tail_action_follows_the_loop_and_pad_flags() {
        let mut buffer = Buffer::new();
        buffer.set_loop(10, 20);
        assert_eq!(buffer.tail_action(19), TailAction::Continue);
        assert_eq!(buffer.tail_action(20), TailAction::Stop);
        buffer.set_pad_tail(true);
        assert_eq!(buffer.tail_action(20), TailAction::StageAndCut);
        buffer.set_looping(true);
        assert_eq!(buffer.tail_action(100), TailAction::Continue);
    }

    #[test]
    fn cached_range_anchors_on_the_loop_after_a_wrap() {
        let mut buffer = Buffer::new();
        buffer.set_range(0, 100);
        buffer.set_loop(40, 60);
        buffer.set_mode(4);
        buffer.set_cached_range();
        assert_eq!((buffer.cached_start(), buffer.cached_end()), (3, 56));
        assert_eq!(
            (buffer.cache_safe_start(), buffer.cache_safe_end()),
            (6, 53)
        );
        buffer.set_loop_wraps(1);
        buffer.set_cached_range();
        assert_eq!((buffer.cached_start(), buffer.cached_end()), (43, 56));
    }

    #[test]
    fn frame_copy_uses_the_selected_width() {
        let source = [1u8, 2, 3, 4, 5, 6, 7, 8];
        let mut output = [0u8; 8];
        let copy = FrameCopy::new(CopyBody::Dword, false);
        copy.copy_element(&source, 1, &mut output, 1).unwrap();
        assert_eq!(&output[..], &[0, 0, 0, 0, 5, 6, 7, 8]);
    }

    #[test]
    fn frame_copy_silence_writes_zero_without_a_source_read() {
        let mut output = [0xAAu8; 8];
        let copy = FrameCopy::new(CopyBody::Qword, true);
        copy.copy_element(&[], 99, &mut output, 0).unwrap();
        assert_eq!(output, [0u8; 8]);
    }

    #[test]
    fn frame_copy_bounds_are_checked() {
        let source = [0u8; 4];
        let mut output = [0u8; 4];
        let copy = FrameCopy::new(CopyBody::Dword, false);
        assert_eq!(
            copy.copy_element(&source, 2, &mut output, 0),
            Err(MixerError::BufferTooShort {
                needed: 12,
                available: 4
            })
        );
        assert_eq!(
            copy.copy_element(&source, 0, &mut output, 2),
            Err(MixerError::OutputOutOfBounds)
        );
    }

    #[test]
    fn frame_pick_clamps_to_the_valid_range() {
        let copy = FrameCopy::new(CopyBody::Word, false);
        assert_eq!(copy.pick(2, 4, 9), Ok(FramePick::Source(4)));
        assert_eq!(copy.pick(8, 4, 9), Ok(FramePick::Source(8)));
        assert_eq!(copy.pick(9, 4, 9), Ok(FramePick::Source(8)));
        assert_eq!(copy.pick(40, 4, 9), Ok(FramePick::Source(8)));
    }

    #[test]
    fn frame_pick_silence_pads_only_outside_the_range() {
        let copy = FrameCopy::new(CopyBody::Qword, true);
        assert_eq!(copy.pick(-100, 0, 4), Ok(FramePick::Silence));
        assert_eq!(copy.pick(4, 0, 4), Ok(FramePick::Silence));
        assert_eq!(copy.pick(2, 0, 4), Ok(FramePick::Source(2)));
    }

    #[test]
    fn frame_pick_rejects_an_empty_range() {
        let copy = FrameCopy::new(CopyBody::Dword, false);
        assert_eq!(
            copy.pick(0, 4, 4),
            Err(MixerError::InvalidRange { start: 4, end: 4 })
        );
        assert_eq!(
            copy.pick(0, -1, 4),
            Err(MixerError::InvalidRange { start: -1, end: 4 })
        );
    }

    #[test]
    fn copy_frame_uses_the_clamped_frame() {
        let source = [11u8, 0, 22, 0, 33, 0]; // three 16-bit frames
        let mut output = [0u8; 2];
        let copy = FrameCopy::new(CopyBody::Word, false);
        copy.copy_frame(&source, -3, 1, 3, &mut output, 0).unwrap();
        assert_eq!(output, [22, 0]);
    }

    #[test]
    fn copy_frame_silence_pads_outside_the_range() {
        let mut output = [0xAAu8; 4];
        let copy = FrameCopy::new(CopyBody::Word, true);
        copy.copy_frame(&[], -1, 2, 5, &mut output, 0).unwrap();
        assert_eq!(output, [0, 0, 0xAA, 0xAA]);
    }

    #[test]
    fn copy_frame_silence_still_reads_inside_the_range() {
        let source = [11u8, 0, 22, 0, 33, 0];
        let mut output = [0u8; 2];
        let copy = FrameCopy::new(CopyBody::Word, true);
        copy.copy_frame(&source, 1, 0, 3, &mut output, 0).unwrap();
        assert_eq!(output, [22, 0]);
    }

    #[test]
    fn callback_bucket_follows_27d360() {
        assert_eq!(callback_bucket(1), CallbackBucket { bucket: 1, mode: 1 });
        assert_eq!(callback_bucket(2), CallbackBucket { bucket: 1, mode: 1 });
        assert_eq!(callback_bucket(3), CallbackBucket { bucket: 2, mode: 3 });
        assert_eq!(callback_bucket(4), CallbackBucket { bucket: 3, mode: 4 });
        assert_eq!(
            callback_bucket(0x300),
            CallbackBucket {
                bucket: 3,
                mode: 0x200
            }
        );
    }

    #[test]
    fn callback_index_uses_the_documented_strides() {
        assert_eq!(callback_index(1, 1, 0), 6);
        assert_eq!(callback_index(1, 2, 1), 9);
        assert_eq!(callback_index(2, 2, 0), 12);
        assert_eq!(callback_index(3, 2, 1), 17);
    }

    #[test]
    fn stretch_gate_reads_offset_78() {
        let mut buffer = Buffer::new();
        assert!(!buffer.has_stretch());
        buffer.raw_mut()[STRETCH_78] = 1;
        assert!(buffer.has_stretch());
    }

    #[test]
    fn buffer_copies_with_its_own_range_and_silence() {
        let mut buffer = Buffer::new();
        buffer.apply_source(SampleSource::LOADED_STEREO);
        buffer.set_range(0, 2);
        buffer.set_silence(true);
        let mut output = [0xAAu8; 8];
        buffer.copy_frame(&[], 5, &mut output, 0).unwrap();
        assert_eq!(output, [0u8; 8]);
        let source = [1u8, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0];
        buffer.copy_frame(&source, 1, &mut output, 0).unwrap();
        assert_eq!(output, [2u8, 0, 0, 0, 0, 0, 0, 0]);
    }
}
