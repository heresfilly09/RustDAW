//! Planar audio blocks, a block pool and a planar ring buffer.
//!
//! The reference keeps channel data in separate planes. This module keeps the
//! same shape so a copy between the device callback and a render lane does not
//! interleave channels. `TAudioBuffer` is 88 bytes and `TLFSharedRingBuffer` is
//! 112 bytes in the reference; the Rust types are safe containers, not memory
//! images (see `docs/re-notes/06-core-engine.md` section 5).

use crate::EngineError;

/// A planar block of `channels` planes with `frames` samples each.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioBlock {
    channels: usize,
    frames: usize,
    data: Vec<f32>,
}

impl AudioBlock {
    /// Allocate a silent block.
    pub fn new(channels: usize, frames: usize) -> Result<Self, EngineError> {
        if channels == 0 {
            return Err(EngineError::InvalidChannels(channels));
        }
        if frames == 0 {
            return Err(EngineError::InvalidFrames(frames));
        }
        let samples = channels
            .checked_mul(frames)
            .ok_or(EngineError::InvalidFrames(frames))?;
        Ok(Self {
            channels,
            frames,
            data: vec![0.0; samples],
        })
    }

    /// Allocate a block and fill every sample with `value`.
    pub fn filled(channels: usize, frames: usize, value: f32) -> Result<Self, EngineError> {
        let mut block = Self::new(channels, frames)?;
        block.fill(value);
        Ok(block)
    }

    /// Channel count.
    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// Frames per channel.
    pub const fn frames(&self) -> usize {
        self.frames
    }

    /// Total sample count.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// True when the block has no samples.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// One channel plane.
    ///
    /// # Panics
    ///
    /// Panics when `channel >= self.channels()`.
    pub fn channel(&self, channel: usize) -> &[f32] {
        let start = channel * self.frames;
        &self.data[start..start + self.frames]
    }

    /// One mutable channel plane.
    ///
    /// # Panics
    ///
    /// Panics when `channel >= self.channels()`.
    pub fn channel_mut(&mut self, channel: usize) -> &mut [f32] {
        let start = channel * self.frames;
        &mut self.data[start..start + self.frames]
    }

    /// All samples in channel-major order.
    pub fn data(&self) -> &[f32] {
        &self.data
    }

    /// All samples in channel-major order.
    pub fn data_mut(&mut self) -> &mut [f32] {
        &mut self.data
    }

    /// Set every sample to zero.
    pub fn clear(&mut self) {
        self.data.fill(0.0);
    }

    /// Set every sample to `value`.
    pub fn fill(&mut self, value: f32) {
        self.data.fill(value);
    }

    /// Copy every sample from a block with the same shape.
    pub fn copy_from(&mut self, source: &Self) -> Result<(), EngineError> {
        self.check_shape(source)?;
        self.data.copy_from_slice(&source.data);
        Ok(())
    }

    /// Add every sample from a block with the same shape.
    pub fn add_from(&mut self, source: &Self) -> Result<(), EngineError> {
        self.check_shape(source)?;
        for (dst, src) in self.data.iter_mut().zip(&source.data) {
            *dst += *src;
        }
        Ok(())
    }

    /// Add a scaled block with the same shape.
    pub fn add_scaled(&mut self, source: &Self, gain: f32) -> Result<(), EngineError> {
        self.check_shape(source)?;
        for (dst, src) in self.data.iter_mut().zip(&source.data) {
            *dst += *src * gain;
        }
        Ok(())
    }

    /// Multiply every sample by `gain`.
    pub fn scale(&mut self, gain: f32) {
        for sample in &mut self.data {
            *sample *= gain;
        }
    }

    /// Replace one frame from an interleaved frame slice.
    pub fn write_frame(&mut self, frame: usize, samples: &[f32]) -> Result<(), EngineError> {
        if frame >= self.frames {
            return Err(EngineError::InvalidFrames(frame));
        }
        if samples.len() != self.channels {
            return Err(EngineError::FrameChannels {
                expected: self.channels,
                actual: samples.len(),
            });
        }
        for (channel, sample) in samples.iter().enumerate() {
            self.channel_mut(channel)[frame] = *sample;
        }
        Ok(())
    }

    /// Read one frame into an interleaved frame slice.
    pub fn read_frame(&self, frame: usize, samples: &mut [f32]) -> Result<(), EngineError> {
        if frame >= self.frames {
            return Err(EngineError::InvalidFrames(frame));
        }
        if samples.len() != self.channels {
            return Err(EngineError::FrameChannels {
                expected: self.channels,
                actual: samples.len(),
            });
        }
        for (channel, sample) in samples.iter_mut().enumerate() {
            *sample = self.channel(channel)[frame];
        }
        Ok(())
    }

    fn check_shape(&self, other: &Self) -> Result<(), EngineError> {
        if self.channels == other.channels && self.frames == other.frames {
            return Ok(());
        }
        Err(EngineError::ShapeMismatch {
            expected_channels: self.channels,
            expected_frames: self.frames,
            actual_channels: other.channels,
            actual_frames: other.frames,
        })
    }
}

/// A small free list of blocks with one fixed shape.
#[derive(Debug)]
pub struct BufferPool {
    channels: usize,
    frames: usize,
    free: Vec<AudioBlock>,
}

impl BufferPool {
    /// Create an empty pool for one block shape.
    pub fn new(channels: usize, frames: usize) -> Result<Self, EngineError> {
        AudioBlock::new(channels, frames)?;
        Ok(Self {
            channels,
            frames,
            free: Vec::new(),
        })
    }

    /// Block shape.
    pub const fn shape(&self) -> (usize, usize) {
        (self.channels, self.frames)
    }

    /// Number of blocks ready for reuse.
    pub fn available(&self) -> usize {
        self.free.len()
    }

    /// Preallocate `blocks` silent free blocks.
    pub fn reserve(&mut self, blocks: usize) -> Result<(), EngineError> {
        while self.free.len() < blocks {
            self.free.push(AudioBlock::new(self.channels, self.frames)?);
        }
        Ok(())
    }

    /// Take a silent block, or allocate one when the free list is empty.
    pub fn acquire(&mut self) -> Result<AudioBlock, EngineError> {
        match self.free.pop() {
            Some(mut block) => {
                block.clear();
                Ok(block)
            }
            None => AudioBlock::new(self.channels, self.frames),
        }
    }

    /// Return a block to the pool. A wrong shape is rejected and not stored.
    pub fn release(&mut self, mut block: AudioBlock) -> Result<(), EngineError> {
        if block.channels() != self.channels || block.frames() != self.frames {
            return Err(EngineError::ShapeMismatch {
                expected_channels: self.channels,
                expected_frames: self.frames,
                actual_channels: block.channels(),
                actual_frames: block.frames(),
            });
        }
        block.clear();
        self.free.push(block);
        Ok(())
    }
}

/// A planar ring buffer of `capacity` frames.
#[derive(Debug)]
pub struct RingBuffer {
    channels: usize,
    capacity: usize,
    data: Vec<f32>,
    write: usize,
    read: usize,
    len: usize,
}

impl RingBuffer {
    /// Create an empty ring with `channels` planes and `capacity` frames.
    pub fn new(channels: usize, capacity: usize) -> Result<Self, EngineError> {
        if channels == 0 {
            return Err(EngineError::InvalidChannels(channels));
        }
        if capacity == 0 {
            return Err(EngineError::InvalidFrames(capacity));
        }
        let samples = channels
            .checked_mul(capacity)
            .ok_or(EngineError::InvalidFrames(capacity))?;
        Ok(Self {
            channels,
            capacity,
            data: vec![0.0; samples],
            write: 0,
            read: 0,
            len: 0,
        })
    }

    /// Channel count.
    pub const fn channels(&self) -> usize {
        self.channels
    }

    /// Frame capacity.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Frames ready to read.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Free frames before the ring is full.
    pub const fn available(&self) -> usize {
        self.capacity - self.len
    }

    /// True when no frame is ready.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// True when no free frame remains.
    pub const fn is_full(&self) -> bool {
        self.len == self.capacity
    }

    /// Drop every ready frame.
    pub fn clear(&mut self) {
        self.write = 0;
        self.read = 0;
        self.len = 0;
    }

    /// Push one interleaved frame.
    pub fn push_frame(&mut self, frame: &[f32]) -> Result<(), EngineError> {
        if frame.len() != self.channels {
            return Err(EngineError::FrameChannels {
                expected: self.channels,
                actual: frame.len(),
            });
        }
        if self.is_full() {
            return Err(EngineError::BufferFull);
        }
        for (channel, sample) in frame.iter().enumerate() {
            self.data[channel * self.capacity + self.write] = *sample;
        }
        self.write = (self.write + 1) % self.capacity;
        self.len += 1;
        Ok(())
    }

    /// Pop one interleaved frame.
    pub fn pop_frame(&mut self, frame: &mut [f32]) -> Result<(), EngineError> {
        if frame.len() != self.channels {
            return Err(EngineError::FrameChannels {
                expected: self.channels,
                actual: frame.len(),
            });
        }
        if self.is_empty() {
            return Err(EngineError::BufferEmpty);
        }
        for (channel, sample) in frame.iter_mut().enumerate() {
            *sample = self.data[channel * self.capacity + self.read];
        }
        self.read = (self.read + 1) % self.capacity;
        self.len -= 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn block_rejects_bad_shapes() {
        assert_eq!(AudioBlock::new(0, 16), Err(EngineError::InvalidChannels(0)));
        assert_eq!(AudioBlock::new(2, 0), Err(EngineError::InvalidFrames(0)));
    }

    #[test]
    fn block_add_and_scale_keep_planes_separate() {
        let mut left = AudioBlock::filled(2, 2, 1.0).unwrap();
        let right = AudioBlock::filled(2, 2, 0.5).unwrap();
        left.add_scaled(&right, 2.0).unwrap();
        left.scale(0.5);
        assert_eq!(left.channel(0), &[1.0, 1.0]);
        assert_eq!(left.channel(1), &[1.0, 1.0]);
    }

    #[test]
    fn block_writes_interleaved_frames() {
        let mut block = AudioBlock::new(2, 2).unwrap();
        block.write_frame(1, &[0.25, -0.25]).unwrap();
        let mut frame = [0.0; 2];
        block.read_frame(1, &mut frame).unwrap();
        assert_eq!(frame, [0.25, -0.25]);
        assert_eq!(block.channel(0), &[0.0, 0.25]);
        assert_eq!(block.channel(1), &[0.0, -0.25]);
    }

    #[test]
    fn block_pool_reuses_and_clears() {
        let mut pool = BufferPool::new(2, 4).unwrap();
        let mut block = pool.acquire().unwrap();
        block.fill(1.0);
        pool.release(block).unwrap();
        assert_eq!(pool.available(), 1);
        let reused = pool.acquire().unwrap();
        assert_eq!(reused.data(), &[0.0; 8]);
        assert_eq!(
            pool.release(AudioBlock::new(1, 4).unwrap()),
            Err(EngineError::ShapeMismatch {
                expected_channels: 2,
                expected_frames: 4,
                actual_channels: 1,
                actual_frames: 4,
            })
        );
    }

    #[test]
    fn buffer_pool_reserve_preallocates() {
        let mut pool = BufferPool::new(2, 4).unwrap();
        pool.reserve(2).unwrap();
        assert_eq!(pool.available(), 2);
        let _one = pool.acquire().unwrap();
        let _two = pool.acquire().unwrap();
        assert_eq!(pool.available(), 0);
    }

    #[test]
    fn ring_buffer_reports_available_frames() {
        let mut ring = RingBuffer::new(1, 4).unwrap();
        assert_eq!(ring.available(), 4);
        ring.push_frame(&[1.0]).unwrap();
        assert_eq!(ring.available(), 3);
        ring.pop_frame(&mut [0.0]).unwrap();
        assert_eq!(ring.available(), 4);
    }

    #[test]
    fn ring_buffer_keeps_order_across_wrap() {
        let mut ring = RingBuffer::new(2, 3).unwrap();
        ring.push_frame(&[1.0, -1.0]).unwrap();
        ring.push_frame(&[2.0, -2.0]).unwrap();
        ring.push_frame(&[3.0, -3.0]).unwrap();
        assert!(ring.is_full());
        assert_eq!(ring.push_frame(&[4.0, -4.0]), Err(EngineError::BufferFull));

        let mut frame = [0.0; 2];
        ring.pop_frame(&mut frame).unwrap();
        assert_eq!(frame, [1.0, -1.0]);
        ring.push_frame(&[4.0, -4.0]).unwrap();
        for expected in [[2.0, -2.0], [3.0, -3.0], [4.0, -4.0]] {
            ring.pop_frame(&mut frame).unwrap();
            assert_eq!(frame, expected);
        }
        assert_eq!(ring.pop_frame(&mut frame), Err(EngineError::BufferEmpty));
    }
}
