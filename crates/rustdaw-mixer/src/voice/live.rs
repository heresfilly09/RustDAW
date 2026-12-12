//! A live f32 path for the documented voice objects.
//!
//! `LiveVoice` keeps one exact [`MixVoice`] image and drives it from a mono
//! f32 source. The source is staged through the documented [`Buffer`] geometry
//! and [`FrameCopy`](crate::buffer::FrameCopy) body, so the live output uses
//! the same range clamp, loop wrap, staging pivot and copy-width selection as
//! the model. A bucket-3 table supplies one fraction and one callback pointer
//! per frame. The fraction is the live pan; the pointer records the selected
//! callback address.
//!
//! A [`VoiceMixer`] sums voices and their five post-fader sends. It is a safe
//! render path with no allocation after the first block of a block shape, when
//! the table and staging buffers are sized.

use rustdaw_engine::AudioBlock;

use crate::buffer::{
    callback_bucket, callback_index, Buffer, BufferGeometry, CopyBody, SampleSource,
};
use crate::callback_tables::{
    bucket3_callback, table_layout, Bucket3Callback, CallbackFrame, CallbackTables,
};
use crate::layout::{Slot, VoiceKind};
use crate::records::{RouteRecord, SendRecord, SEND_RECORD_COUNT};
use crate::voice::{MixVoice, VoiceState};
use crate::MixerError;

/// A voice with a live mono f32 source.
pub struct LiveVoice {
    voice: MixVoice,
    buffer: Buffer,
    callback: &'static Bucket3Callback,
    source: Vec<f32>,
    source_bytes: Vec<u8>,
    staging: Vec<u8>,
    table: Vec<u8>,
    frame: i64,
    gain: f32,
    pan: f32,
    send_records: [SendRecord; SEND_RECORD_COUNT],
    route: RouteRecord,
    copy_body: CopyBody,
}

impl LiveVoice {
    /// Build a voice for one class. The source is mono f32 and uses the
    /// documented dword copy body.
    pub fn new(kind: VoiceKind, source: Vec<f32>) -> Result<Self, MixerError> {
        if source.is_empty() {
            return Err(MixerError::InvalidRange { start: 0, end: 0 });
        }
        let sample_source = SampleSource::new(1, 1)?;
        let mut voice = MixVoice::new(kind);
        voice.reset();
        let mut buffer = Buffer::new();
        buffer.apply_source(sample_source);
        buffer.set_range(0, source.len() as i64);
        buffer.set_loop(0, source.len() as i64);
        buffer.set_looping(false);
        buffer.set_mode(1);
        let callback = bucket3_callback(1, 0, false).ok_or(MixerError::InvalidChannels(1))?;
        let mut source_bytes = Vec::with_capacity(source.len() * 4);
        for sample in &source {
            source_bytes.extend_from_slice(&sample.to_le_bytes());
        }
        Ok(Self {
            voice,
            buffer,
            callback,
            source,
            source_bytes,
            staging: Vec::new(),
            table: Vec::new(),
            frame: 0,
            gain: 1.0,
            pan: 0.0,
            send_records: [SendRecord::default(); SEND_RECORD_COUNT],
            route: RouteRecord::new(),
            copy_body: sample_source.copy_body(),
        })
    }

    /// Build a voice and copy its five sends from a `TChanWAVSample` byte
    /// image through [`SampleSends`](crate::chan_sample::SampleSends).
    pub fn from_sample_object(
        kind: VoiceKind,
        source: Vec<f32>,
        sample: &[u8],
    ) -> Result<Self, MixerError> {
        let sends =
            crate::chan_sample::SampleSends::new(sample).ok_or(MixerError::BufferTooShort {
                needed: crate::chan_sample::CHAN_SEND_END,
                available: sample.len(),
            })?;
        let mut voice = Self::new(kind, source)?;
        for (index, record) in sends.records().iter().enumerate() {
            voice.set_send(index, *record);
        }
        Ok(voice)
    }

    /// The exact voice image.
    pub const fn voice(&self) -> &MixVoice {
        &self.voice
    }

    /// The exact voice image, for class initializers and record writes.
    pub fn voice_mut(&mut self) -> &mut MixVoice {
        &mut self.voice
    }

    /// Decoded state at the documented offsets.
    pub fn state(&self) -> VoiceState {
        self.voice.state()
    }

    /// Voice class.
    pub fn kind(&self) -> VoiceKind {
        self.voice.kind()
    }

    /// Slot address for this class. The live voice accepts every slot that the
    /// class table contains.
    pub fn slot_address(&self, slot: Slot) -> Option<u32> {
        self.voice.has_slot(slot).then(|| slot.address(self.kind()))
    }

    /// Copy body selected from the source metadata.
    pub const fn copy_body(&self) -> CopyBody {
        self.copy_body
    }

    /// The buffer object and its current geometry.
    pub const fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    /// Selected bucket-3 callback.
    pub const fn callback(&self) -> &'static Bucket3Callback {
        self.callback
    }

    /// Bucket and callback index for the current mode.
    pub fn callback_selection(&self) -> (u8, usize) {
        let bucket = callback_bucket(self.buffer.mode());
        (
            bucket.bucket,
            callback_index(bucket.bucket, self.callback.channels, self.callback.plane),
        )
    }

    /// One row of the live bucket-3 table.
    pub fn table_frame(&self, index: usize) -> Option<CallbackFrame> {
        CallbackTables::new(&self.table, self.buffer.mode().max(0) as usize)?.frame(index)
    }

    /// Buffer allocation view after the last render.
    pub fn geometry(&self) -> BufferGeometry {
        self.buffer.geometry()
    }

    /// Post-fader send levels, one per send slot.
    pub fn send_levels(&self) -> [f32; SEND_RECORD_COUNT] {
        core::array::from_fn(|index| {
            let record = self.send_records[index];
            if record.state == 0 {
                0.0
            } else {
                record.gain
            }
        })
    }

    /// Set a send record in both the model and the live voice.
    pub fn set_send(&mut self, index: usize, record: SendRecord) -> bool {
        if !self.voice.set_send(index, record) {
            return false;
        }
        self.send_records[index] = record;
        true
    }

    /// Replace the route record. It is kept in the voice image.
    pub fn set_route(&mut self, route: RouteRecord) -> bool {
        if !self.voice.set_route(route) {
            return false;
        }
        self.route = route;
        true
    }

    /// The route record.
    pub const fn route(&self) -> RouteRecord {
        self.route
    }

    /// Linear master gain.
    pub fn set_gain(&mut self, gain: f32) -> Result<(), MixerError> {
        if !gain.is_finite() || !(0.0..=4.0).contains(&gain) {
            return Err(MixerError::InvalidMode(gain as i32));
        }
        self.gain = gain;
        Ok(())
    }

    /// Balance pan, `-1.0..=1.0`.
    pub fn set_pan(&mut self, pan: f32) -> Result<(), MixerError> {
        if !pan.is_finite() || !(-1.0..=1.0).contains(&pan) {
            return Err(MixerError::InvalidRange {
                start: 0,
                end: pan as i64,
            });
        }
        self.pan = pan;
        Ok(())
    }

    /// Current sample position.
    pub const fn position(&self) -> i64 {
        self.frame
    }

    /// Set a loop in source frames and enable or disable it.
    pub fn set_loop(&mut self, start: i64, end: i64, enabled: bool) -> Result<(), MixerError> {
        if start < 0 || end <= start {
            return Err(MixerError::InvalidRange { start, end });
        }
        self.buffer.set_loop(start, end);
        self.buffer.set_looping(enabled);
        if enabled {
            self.buffer.set_loop_wraps(1);
        }
        Ok(())
    }

    /// Rewind to the first frame.
    pub fn rewind(&mut self) {
        self.frame = 0;
    }

    /// Render one block and advance the source position. Returns the send
    /// levels used for this block.
    pub fn render_block(
        &mut self,
        output: &mut AudioBlock,
    ) -> Result<[f32; SEND_RECORD_COUNT], MixerError> {
        let frames = output.frames();
        if frames == 0 || output.channels() == 0 {
            return Err(MixerError::InvalidChannels(0));
        }
        output.clear();
        self.prepare(frames)?;
        self.buffer
            .stage_block(&self.source_bytes, self.frame, &mut self.staging)?;
        let tables = CallbackTables::new(&self.table, frames)
            .ok_or(MixerError::InvalidMode(frames as i32))?;
        let pivot = frames - 1;
        let channels = output.channels();
        for index in 0..frames {
            let source_frame = self.frame + index as i64;
            if source_frame >= self.source.len() as i64 {
                continue;
            }
            let offset = (pivot + index) * 4;
            let sample = f32::from_le_bytes(
                self.staging[offset..offset + 4]
                    .try_into()
                    .expect("four bytes"),
            ) * self.gain;
            let fraction = tables
                .fraction(index)
                .unwrap_or(f64::from(self.pan))
                .clamp(-1.0, 1.0) as f32;
            let (left, right) = if channels == 1 {
                (1.0, 1.0)
            } else {
                (
                    if fraction > 0.0 { 1.0 - fraction } else { 1.0 },
                    if fraction < 0.0 { 1.0 + fraction } else { 1.0 },
                )
            };
            for channel in 0..channels {
                let gain = match channel {
                    0 => left,
                    1 => right,
                    _ => 1.0,
                };
                output.channel_mut(channel)[index] += sample * gain;
            }
        }
        self.frame = self.frame.saturating_add(frames as i64);
        if self.buffer.looping() {
            let end = self.buffer.loop_end();
            let start = self.buffer.loop_start();
            if end > start && self.frame >= end {
                let length = end - start;
                self.frame = start + (self.frame - start) % length;
            }
        }
        Ok(self.send_levels())
    }

    fn prepare(&mut self, frames: usize) -> Result<(), MixerError> {
        let mode = i32::try_from(frames).map_err(|_| MixerError::InvalidMode(i32::MAX))?;
        if self.buffer.mode() != mode {
            self.buffer.set_allocation(0, mode)?;
            self.buffer.set_cached_range();
            let layout = table_layout(mode);
            self.table.clear();
            self.table.resize(layout.total, 0);
            let geometry = self.buffer.geometry();
            self.staging
                .resize(geometry.staging_elements.saturating_mul(4), 0);
        }
        let layout = table_layout(mode);
        for index in 0..frames {
            let fraction_at = layout.fractions + index * 8;
            let pointer_at = layout.pointers + index * 8;
            self.table[fraction_at..fraction_at + 8]
                .copy_from_slice(&f64::from(self.pan).to_le_bytes());
            self.table[pointer_at..pointer_at + 8]
                .copy_from_slice(&(u64::from(self.callback.address)).to_le_bytes());
        }
        Ok(())
    }
}

/// A small live voice bank with five send buses.
pub struct VoiceMixer {
    channels: usize,
    frames: usize,
    voices: Vec<LiveVoice>,
    buses: Vec<AudioBlock>,
    scratch: AudioBlock,
}

impl VoiceMixer {
    /// Build a mixer for one block shape. Send buses are silent.
    pub fn new(channels: usize, frames: usize) -> Result<Self, MixerError> {
        if channels == 0 || frames == 0 {
            return Err(MixerError::InvalidChannels(channels as u8));
        }
        let block = |value| {
            AudioBlock::filled(channels, frames, value).map_err(|_| MixerError::OutputOutOfBounds)
        };
        Ok(Self {
            channels,
            frames,
            voices: Vec::new(),
            buses: (0..SEND_RECORD_COUNT)
                .map(|_| block(0.0))
                .collect::<Result<_, _>>()?,
            scratch: block(0.0)?,
        })
    }

    /// Add a voice. It must keep the mixer block shape at render time.
    pub fn add_voice(&mut self, voice: LiveVoice) -> usize {
        self.voices.push(voice);
        self.voices.len() - 1
    }

    /// Voices in insertion order.
    pub fn voices(&self) -> &[LiveVoice] {
        &self.voices
    }

    /// One send bus.
    pub fn bus(&self, index: usize) -> Option<&AudioBlock> {
        self.buses.get(index)
    }

    /// Render every voice and sum its post-fader sends.
    pub fn render(&mut self, output: &mut AudioBlock) -> Result<(), MixerError> {
        if output.channels() != self.channels || output.frames() != self.frames {
            return Err(MixerError::OutputOutOfBounds);
        }
        output.clear();
        for bus in &mut self.buses {
            bus.clear();
        }
        let Self {
            voices,
            buses,
            scratch,
            ..
        } = self;
        for voice in voices {
            let sends = voice.render_block(scratch)?;
            output
                .add_from(scratch)
                .map_err(|_| MixerError::OutputOutOfBounds)?;
            for (index, level) in sends.iter().enumerate() {
                if *level > 0.0 {
                    buses[index]
                        .add_scaled(scratch, *level)
                        .map_err(|_| MixerError::OutputOutOfBounds)?;
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::VoiceKind;

    const FRAMES: usize = 16;

    fn ramp(len: usize) -> Vec<f32> {
        (0..len).map(|index| index as f32 / len as f32).collect()
    }

    fn output() -> AudioBlock {
        AudioBlock::new(2, FRAMES).unwrap()
    }

    #[test]
    fn every_voice_class_has_a_live_path() {
        for kind in VoiceKind::ALL {
            let mut voice = LiveVoice::new(kind, ramp(128)).unwrap();
            voice.set_gain(0.5).unwrap();
            let mut block = output();
            voice.render_block(&mut block).unwrap();
            assert!(
                block.channel(0).iter().any(|sample| *sample > 0.0),
                "{kind:?} rendered silence"
            );
            assert_eq!(voice.kind(), kind);
        }
    }

    #[test]
    fn the_channel_sample_supplies_send_records() {
        let mut voice = LiveVoice::new(VoiceKind::Hybrid, ramp(64)).unwrap();
        let record = SendRecord {
            state: 2,
            gain: 0.25,
            gain_copy: 0.25,
            ..SendRecord::default()
        };
        assert!(voice.set_send(0, record));
        assert_eq!(voice.send_levels()[0], 0.25);
        assert_eq!(voice.send_levels()[1], 0.0);
        assert!(!voice.set_send(5, record));
    }

    #[test]
    fn a_channel_sample_image_supplies_the_live_sends() {
        use crate::chan_sample::{CHAN_SEND_BASE, CHAN_WAV_SAMPLE_SIZE};

        let mut sample = vec![0u8; CHAN_WAV_SAMPLE_SIZE];
        sample[CHAN_SEND_BASE] = 0x04;
        let voice = LiveVoice::from_sample_object(VoiceKind::Hybrid, ramp(64), &sample).unwrap();
        assert_eq!(voice.send_levels()[0], 1.0);
        assert_eq!(voice.send_levels()[1], 0.0);
        assert!(LiveVoice::from_sample_object(VoiceKind::Hybrid, ramp(64), &sample[..10]).is_err());
    }

    #[test]
    fn the_slot_map_is_the_class_table() {
        let voice = LiveVoice::new(VoiceKind::AudioClip, ramp(32)).unwrap();
        for index in 0..17 {
            let slot = Slot::new(index).unwrap();
            assert_eq!(
                voice.slot_address(slot),
                Some(slot.address(VoiceKind::AudioClip))
            );
        }
    }

    #[test]
    fn live_state_reads_the_voice_image() {
        let mut voice = LiveVoice::new(VoiceKind::Hybrid, ramp(32)).unwrap();
        voice
            .voice_mut()
            .initialize_hybrid(crate::voice::HybridInit {
                owner: 7,
                bind_handle: Some(9),
                d8: 2,
                ..Default::default()
            })
            .unwrap();
        let state = voice.state();
        assert_eq!(state.owner, 7);
        assert_eq!(state.bind_handle, Some(9));
        assert_eq!(state.mode, 2);
    }

    #[test]
    fn send_records_reach_the_aux_bus() {
        let mut mixer = VoiceMixer::new(1, FRAMES).unwrap();
        let mut voice = LiveVoice::new(VoiceKind::GenPlug, vec![0.5; 128]).unwrap();
        voice.set_send(
            2,
            SendRecord {
                state: 2,
                gain: 0.5,
                gain_copy: 0.5,
                ..SendRecord::default()
            },
        );
        mixer.add_voice(voice);
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        mixer.render(&mut block).unwrap();
        assert!((block.channel(0)[0] - 0.5).abs() < 1e-6);
        assert!((mixer.bus(2).unwrap().channel(0)[0] - 0.25).abs() < 1e-6);
        assert_eq!(mixer.bus(0).unwrap().channel(0)[0], 0.0);
    }

    #[test]
    fn geometry_and_staging_match_the_live_block() {
        let mut voice = LiveVoice::new(VoiceKind::Base, ramp(128)).unwrap();
        let mut block = output();
        voice.render_block(&mut block).unwrap();
        let geometry = voice.geometry();
        assert_eq!(geometry.mode, FRAMES as i32);
        assert_eq!(geometry.staging_elements, FRAMES * 2);
        assert_eq!(geometry.frame_shift, 2);
        assert!(block.channel(0).iter().any(|sample| *sample > 0.0));
    }

    #[test]
    fn callback_selection_uses_the_bucket_table() {
        let mut voice = LiveVoice::new(VoiceKind::Base, ramp(600)).unwrap();
        let mut block = AudioBlock::new(1, 512).unwrap();
        voice.render_block(&mut block).unwrap();
        let (bucket, index) = voice.callback_selection();
        assert_eq!(bucket, 3);
        assert_eq!(index, 14);
        assert_eq!(voice.callback().slot(), index);
    }

    #[test]
    fn bucket3_tables_carry_the_callback_and_pan() {
        let mut voice = LiveVoice::new(VoiceKind::Base, ramp(128)).unwrap();
        voice.set_pan(0.5).unwrap();
        let mut block = output();
        voice.render_block(&mut block).unwrap();
        let frame = voice.table_frame(0).unwrap();
        assert_eq!(frame.fraction, 0.5);
        assert_eq!(frame.pointer, u64::from(voice.callback().address));
    }

    #[test]
    fn a_pan_change_after_the_first_block_is_heard() {
        let mut voice = LiveVoice::new(VoiceKind::Base, vec![1.0; 2 * FRAMES]).unwrap();
        let mut block = AudioBlock::new(2, FRAMES).unwrap();
        voice.render_block(&mut block).unwrap();
        assert!((block.channel(0)[0] - 1.0).abs() < 1e-6);
        voice.set_pan(1.0).unwrap();
        voice.render_block(&mut block).unwrap();
        assert!(block.channel(0)[0].abs() < 1e-6);
        assert!((block.channel(1)[0] - 1.0).abs() < 1e-6);
        assert_eq!(voice.table_frame(0).unwrap().fraction, 1.0);
    }

    #[test]
    fn the_copy_body_is_selected_from_the_source() {
        let voice = LiveVoice::new(VoiceKind::Base, ramp(32)).unwrap();
        assert_eq!(voice.copy_body(), CopyBody::Dword);
        assert_eq!(voice.copy_body().width(), 4);
        assert_eq!(voice.buffer().copy_body(), CopyBody::Dword);
    }

    #[test]
    fn the_sample_copy_matches_the_source() {
        let source = vec![0.1, 0.2, 0.3, 0.4, 0.5];
        let mut voice = LiveVoice::new(VoiceKind::Base, source.clone()).unwrap();
        let mut block = AudioBlock::new(1, 4).unwrap();
        voice.render_block(&mut block).unwrap();
        for (index, expected) in source.iter().take(4).enumerate() {
            assert!((block.channel(0)[index] - expected).abs() < 1e-7);
        }
    }

    #[test]
    fn the_mixer_sums_voices_and_loops() {
        let mut mixer = VoiceMixer::new(1, FRAMES).unwrap();
        for _ in 0..2 {
            let mut voice = LiveVoice::new(VoiceKind::Base, vec![0.25; 2 * FRAMES]).unwrap();
            voice.set_gain(1.0).unwrap();
            mixer.add_voice(voice);
        }
        let mut block = AudioBlock::new(1, FRAMES).unwrap();
        mixer.render(&mut block).unwrap();
        assert!((block.channel(0)[0] - 0.5).abs() < 1e-6);

        let mut looped = LiveVoice::new(VoiceKind::Base, vec![1.0, 2.0, 3.0, 4.0]).unwrap();
        looped.set_loop(0, 4, true).unwrap();
        let mut block = AudioBlock::new(1, 4).unwrap();
        looped.render_block(&mut block).unwrap();
        assert_eq!(block.channel(0), &[1.0, 2.0, 3.0, 4.0]);
        looped.render_block(&mut block).unwrap();
        assert_eq!(block.channel(0), &[1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn route_record_is_kept_on_the_voice_image() {
        let mut voice = LiveVoice::new(VoiceKind::Hybrid, ramp(32)).unwrap();
        let mut route = RouteRecord::new();
        route.set_u32(0x08, 3);
        assert!(voice.set_route(route));
        assert_eq!(voice.route(), route);
        assert_eq!(voice.state().route, Some(route));
    }

    #[test]
    fn bad_values_are_refused() {
        assert!(LiveVoice::new(VoiceKind::Base, Vec::new()).is_err());
        let mut voice = LiveVoice::new(VoiceKind::Base, ramp(16)).unwrap();
        assert!(voice.set_gain(-1.0).is_err());
        assert!(voice.set_pan(2.0).is_err());
        assert!(voice.set_loop(4, 4, true).is_err());
        let mut mixer = VoiceMixer::new(2, FRAMES).unwrap();
        let mut wrong = AudioBlock::new(1, FRAMES).unwrap();
        assert!(mixer.render(&mut wrong).is_err());
    }

    #[test]
    fn buffer_geometry_type_is_public() {
        let voice = LiveVoice::new(VoiceKind::Base, ramp(16)).unwrap();
        let geometry: BufferGeometry = voice.geometry();
        assert_eq!(geometry.mode, 1);
    }
}
