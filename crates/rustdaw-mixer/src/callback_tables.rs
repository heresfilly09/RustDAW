//! The per-frame tables that the bucket-3 `+0xF0` callbacks read.
//!
//! `0x27EB90` and `0x27F790` fill three regions from one allocation:
//! `[+0x140]` gets one `f64` fraction per output frame, `[+0x148]` gets one
//! source pointer per frame, and `[+0x150]` gets `0x40` scratch bytes per
//! frame. A bucket-3 callback reads frame `k` from both tables in lockstep:
//! the fraction drives a window pass, the pointer drives a sample pass.
//!
//! Source: `docs/re-notes/05-mixer-voices.md` section 4.10.1.

/// Byte stride of one `+0x140` fraction entry.
///
/// Both passes advance the fraction cursor by 8 (`0x27926F`, `0x2794B6`).
pub const FRACTION_STRIDE: usize = 8;

/// Byte stride of one `+0x148` pointer entry.
///
/// The writers use one entry per frame (`0x27F5DC`, `0x27F69C`), and pass 2
/// reads them with `add r14, 8` (`0x2794C0`).
pub const POINTER_STRIDE: usize = 8;

/// Window bytes that a window pass writes per frame.
pub const WINDOW_BYTES: usize = 0x20;

/// Total `+0x150` scratch bytes per frame: two window halves.
pub const SCRATCH_STRIDE: usize = 0x40;

/// Allocation bytes per frame: two table regions and the scratch.
///
/// `0x27EC73` allocates `count4 * 0x50` bytes.
pub const TABLE_STRIDE: usize = 0x50;

/// Region offsets inside the `+0x140` allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableLayout {
    /// Frame count rounded up to four, `(count + 3) & ~3`.
    pub frames: usize,
    /// Fraction region offset, always 0.
    pub fractions: usize,
    /// Pointer region offset, one qword region after the fractions.
    pub pointers: usize,
    /// Scratch region offset, after both qword regions.
    pub scratch: usize,
    /// Total allocation size.
    pub total: usize,
}

impl TableLayout {
    /// Bytes of the scratch region.
    pub const fn scratch_len(self) -> usize {
        self.frames * SCRATCH_STRIDE
    }
}

/// The `0x27EC59` allocation arithmetic: `count4 = (count + 3) & ~3`, then
/// `count4 * 0x50` bytes, split into `count4 * 8` fraction qwords, `count4 * 8`
/// pointer qwords and `count4 * 0x40` scratch bytes.
pub const fn table_layout(count: i32) -> TableLayout {
    let count = if count < 0 { 0 } else { count as usize };
    let frames = (count + 3) & !3;
    let pointers = frames * FRACTION_STRIDE;
    let scratch = pointers * 2;
    TableLayout {
        frames,
        fractions: 0,
        pointers,
        scratch,
        total: frames * TABLE_STRIDE,
    }
}

/// One frame row as a bucket-3 callback reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CallbackFrame {
    /// `[+0x140][k]`, the sub-frame play position.
    pub fraction: f64,
    /// `[+0x148][k]`, the source pointer for this frame.
    pub pointer: u64,
}

/// Read-only view of the `+0x140` allocation.
///
/// A chunk starts at table index 0. The window pass turns each fraction into
/// four doubles; the sample pass reads those doubles and the pointer and
/// writes one `f32` per frame per channel: 4 bytes for mono and 8 bytes for
/// stereo.
#[derive(Debug, Clone, Copy)]
pub struct CallbackTables<'a> {
    block: &'a [u8],
    count: usize,
    layout: TableLayout,
}

impl<'a> CallbackTables<'a> {
    /// Borrow a table block. Returns `None` when the block is shorter than
    /// `table_layout(count).total`.
    pub fn new(block: &'a [u8], count: usize) -> Option<Self> {
        let layout = table_layout(i32::try_from(count).ok()?);
        if block.len() < layout.total {
            return None;
        }
        Some(Self {
            block,
            count,
            layout,
        })
    }

    /// Frame count of the chunk.
    pub const fn count(&self) -> usize {
        self.count
    }

    /// Region layout of the block.
    pub const fn layout(&self) -> TableLayout {
        self.layout
    }

    /// Fraction at `[+0x140][k]`.
    pub fn fraction(&self, k: usize) -> Option<f64> {
        if k >= self.count {
            return None;
        }
        let start = self.layout.fractions + k * FRACTION_STRIDE;
        let raw = self.block.get(start..start + FRACTION_STRIDE)?;
        Some(f64::from_le_bytes(raw.try_into().ok()?))
    }

    /// Pointer at `[+0x148][k]`.
    pub fn pointer(&self, k: usize) -> Option<u64> {
        if k >= self.count {
            return None;
        }
        let start = self.layout.pointers + k * POINTER_STRIDE;
        let raw = self.block.get(start..start + POINTER_STRIDE)?;
        Some(u64::from_le_bytes(raw.try_into().ok()?))
    }

    /// First window half that the window pass writes for frame `k`.
    pub fn seed(&self, k: usize) -> Option<&'a [u8]> {
        self.window_at(self.layout.scratch, k)
    }

    /// Second window half that the sample pass reads for frame `k`.
    ///
    /// The caller starts this half at `[+0x150] + count * 0x20` and uses the
    /// exact count, not `count4` (`0x279689`).
    pub fn window(&self, k: usize) -> Option<&'a [u8]> {
        self.window_at(self.layout.scratch + self.count * WINDOW_BYTES, k)
    }

    /// One frame from both tables.
    pub fn frame(&self, k: usize) -> Option<CallbackFrame> {
        if k >= self.count {
            return None;
        }
        Some(CallbackFrame {
            fraction: self.fraction(k)?,
            pointer: self.pointer(k)?,
        })
    }

    /// Every frame of the chunk, in table order.
    pub fn frames(&self) -> impl Iterator<Item = CallbackFrame> + '_ {
        (0..self.count).filter_map(|k| self.frame(k))
    }

    fn window_at(&self, base: usize, k: usize) -> Option<&'a [u8]> {
        if k >= self.count {
            return None;
        }
        let start = base + k * WINDOW_BYTES;
        self.block.get(start..start + WINDOW_BYTES)
    }
}

/// One bucket-3 `+0xF0` slot and its table consumers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bucket3Callback {
    /// Channel count byte at `+0xA0`.
    pub channels: u8,
    /// Plane byte at `+0xA1`.
    pub plane: u8,
    /// True for the second table base at `0xFE6F68`.
    pub second_table: bool,
    /// Callback RVA selected into `+0xF0`.
    pub address: u32,
    /// Pass-1 helper RVA that reads `[+0x140]`.
    pub window_pass: u32,
    /// Pass-2 helper RVA that reads `[+0x148]`.
    pub sample_pass: u32,
}

impl Bucket3Callback {
    /// Qword index inside the bucket-3 group, `12 + channels * 2 + plane`.
    pub const fn slot(self) -> usize {
        12 + self.channels as usize * 2 + self.plane as usize
    }
}

/// Every bucket-3 slot, from the two `+0xF0` tables at `0xFE6F08` and
/// `0xFE6F68`.
///
/// The first four sample passes write the output directly. The second four
/// are per-frame drivers: 0x27BAF0 calls 0x27B8F0, 0x27C730 calls 0x27C550,
/// 0x27C120 calls 0x27BF20 and 0x27CD30 calls 0x27CB60 for the taps.
pub const BUCKET3_CALLBACKS: [Bucket3Callback; 8] = [
    Bucket3Callback {
        channels: 1,
        plane: 0,
        second_table: false,
        address: 0x279530,
        window_pass: 0x279230,
        sample_pass: 0x279290,
    },
    Bucket3Callback {
        channels: 1,
        plane: 1,
        second_table: false,
        address: 0x279E90,
        window_pass: 0x279BB0,
        sample_pass: 0x279C10,
    },
    Bucket3Callback {
        channels: 2,
        plane: 0,
        second_table: false,
        address: 0x2799F0,
        window_pass: 0x2796F0,
        sample_pass: 0x279750,
    },
    Bucket3Callback {
        channels: 2,
        plane: 1,
        second_table: false,
        address: 0x27A330,
        window_pass: 0x27A050,
        sample_pass: 0x27A0B0,
    },
    Bucket3Callback {
        channels: 1,
        plane: 0,
        second_table: true,
        address: 0x27BC70,
        window_pass: 0x27B800,
        sample_pass: 0x27BAF0,
    },
    Bucket3Callback {
        channels: 1,
        plane: 1,
        second_table: true,
        address: 0x27C8B0,
        window_pass: 0x27C460,
        sample_pass: 0x27C730,
    },
    Bucket3Callback {
        channels: 2,
        plane: 0,
        second_table: true,
        address: 0x27C2A0,
        window_pass: 0x27BE30,
        sample_pass: 0x27C120,
    },
    Bucket3Callback {
        channels: 2,
        plane: 1,
        second_table: true,
        address: 0x27CEB0,
        window_pass: 0x27CA70,
        sample_pass: 0x27CD30,
    },
];

/// Find the bucket-3 slot for a channel count, plane and table base.
pub fn bucket3_callback(
    channels: u8,
    plane: u8,
    second_table: bool,
) -> Option<&'static Bucket3Callback> {
    BUCKET3_CALLBACKS.iter().find(|entry| {
        entry.channels == channels && entry.plane == plane && entry.second_table == second_table
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_layout_pads_to_four_frames() {
        let layout = table_layout(5);
        assert_eq!(layout.frames, 8);
        assert_eq!(layout.pointers, 0x40);
        assert_eq!(layout.scratch, 0x80);
        assert_eq!(layout.scratch_len(), 0x200);
        assert_eq!(layout.total, 0x280);
        assert_eq!(table_layout(0).total, 0);
        assert_eq!(table_layout(-3).total, 0);
        assert_eq!(table_layout(4).total, 0x140);
    }

    #[test]
    fn callback_tables_read_lockstep() {
        let count = 3usize;
        let layout = table_layout(count as i32);
        let mut block = vec![0u8; layout.total];
        for k in 0..count {
            let fraction = 0.25 + k as f64 * 0.5;
            let pointer = 0x1000 + k as u64 * 0x20;
            let f_at = layout.fractions + k * FRACTION_STRIDE;
            let p_at = layout.pointers + k * POINTER_STRIDE;
            block[f_at..f_at + 8].copy_from_slice(&fraction.to_le_bytes());
            block[p_at..p_at + 8].copy_from_slice(&pointer.to_le_bytes());
            let seed = layout.scratch + k * WINDOW_BYTES;
            block[seed] = k as u8 + 1;
            let window = layout.scratch + count * WINDOW_BYTES + k * WINDOW_BYTES;
            block[window] = k as u8 + 0x11;
        }
        let tables = CallbackTables::new(&block, count).expect("full block");
        assert_eq!(tables.layout(), layout);
        assert_eq!(tables.fraction(0), Some(0.25));
        assert_eq!(tables.fraction(2), Some(1.25));
        assert_eq!(tables.pointer(0), Some(0x1000));
        assert_eq!(tables.pointer(2), Some(0x1040));
        assert_eq!(tables.seed(1).map(|w| w[0]), Some(2));
        assert_eq!(tables.window(2).map(|w| w[0]), Some(0x13));
        assert_eq!(tables.fraction(3), None);
        assert_eq!(tables.pointer(3), None);
        assert_eq!(tables.window(3), None);
        let rows: Vec<_> = tables.frames().collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(
            rows[1],
            CallbackFrame {
                fraction: 0.75,
                pointer: 0x1020
            }
        );
    }

    #[test]
    fn callback_tables_reject_a_short_block() {
        let layout = table_layout(4);
        let short = vec![0u8; layout.total - 1];
        assert!(CallbackTables::new(&short, 4).is_none());
        let exact = vec![0u8; layout.total];
        assert!(CallbackTables::new(&exact, 4).is_some());
    }

    #[test]
    fn bucket3_slots_match_the_two_tables() {
        assert_eq!(BUCKET3_CALLBACKS.len(), 8);
        let first = bucket3_callback(2, 0, false).expect("first table stereo");
        assert_eq!((first.slot(), first.address), (16, 0x2799F0));
        assert_eq!(first.window_pass, 0x2796F0);
        assert_eq!(first.sample_pass, 0x279750);
        let second = bucket3_callback(1, 1, true).expect("second table mono plane 1");
        assert_eq!((second.slot(), second.address), (15, 0x27C8B0));
        assert_eq!(second.window_pass, 0x27C460);
        assert_eq!(second.sample_pass, 0x27C730);
        assert!(bucket3_callback(3, 0, false).is_none());
        assert_eq!(crate::buffer::callback_index(3, 2, 1), 17);
    }
}
