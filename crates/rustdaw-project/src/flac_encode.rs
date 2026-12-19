//! Pure-Rust FLAC encoder for offline export.
//!
//! Writes a native FLAC stream (`fLaC` marker, one `STREAMINFO` metadata block
//! and fixed-blocksize frames) with no encoder crate. Each frame uses a
//! verbatim or constant subframe, a UTF-8 frame number, CRC-8 in the frame
//! header and CRC-16 in the frame footer, as defined by the FLAC format. Input
//! is planar `f32` in `-1.0..=1.0` at 16 or 24 bits per sample, mono or
//! stereo.
//!
//! The decoder tests round-trip through `claxon` and `symphonia`.

use std::path::Path;

/// Frames per FLAC frame.
pub const BLOCK_SIZE: usize = 4096;

/// Largest sample count FLAC can describe in `STREAMINFO` (36 bits).
const MAX_TOTAL_SAMPLES: u64 = (1_u64 << 36) - 1;

/// A FLAC encoder error. It names the rejected value.
#[derive(Clone, Debug, PartialEq)]
pub enum FlacError {
    /// The sample rate is outside the FLAC range `1..=655350`.
    InvalidSampleRate(u32),
    /// The channel count is outside `1..=2`.
    InvalidChannels(usize),
    /// The bit depth is not 16 or 24.
    InvalidBits(u8),
    /// The input has no frames.
    Empty,
    /// The planar sample count is not `channels * frames`.
    LengthMismatch {
        /// Required sample count.
        expected: usize,
        /// Supplied sample count.
        actual: usize,
    },
    /// The frame count does not fit in 36 bits.
    TooLong(usize),
    /// An output file could not be written.
    Io(String),
}

impl core::fmt::Display for FlacError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::InvalidSampleRate(rate) => write!(f, "invalid FLAC sample rate {rate}"),
            Self::InvalidChannels(channels) => write!(f, "invalid FLAC channel count {channels}"),
            Self::InvalidBits(bits) => write!(f, "invalid FLAC bit depth {bits}"),
            Self::Empty => f.write_str("FLAC input has no frames"),
            Self::LengthMismatch { expected, actual } => {
                write!(f, "FLAC needs {expected} samples, got {actual}")
            }
            Self::TooLong(frames) => write!(f, "FLAC frame count {frames} is too long"),
            Self::Io(message) => write!(f, "FLAC I/O error: {message}"),
        }
    }
}

impl std::error::Error for FlacError {}

/// Encode planar `f32` samples as a FLAC stream.
///
/// `samples` is channel-major: channel `c`, frame `f` sits at
/// `samples[c * frames + f]`.
pub fn encode_flac(
    samples: &[f32],
    sample_rate: u32,
    channels: usize,
    frames: usize,
    bits_per_sample: u8,
) -> Result<Vec<u8>, FlacError> {
    validate(sample_rate, channels, frames, bits_per_sample)?;
    let expected = channels
        .checked_mul(frames)
        .ok_or(FlacError::TooLong(frames))?;
    if samples.len() != expected {
        return Err(FlacError::LengthMismatch {
            expected,
            actual: samples.len(),
        });
    }
    let quantized: Vec<i32> = samples
        .iter()
        .map(|sample| quantize(*sample, bits_per_sample))
        .collect();
    let mut planes: Vec<&[i32]> = Vec::with_capacity(channels);
    for channel in 0..channels {
        planes.push(&quantized[channel * frames..(channel + 1) * frames]);
    }
    encode_planes(&planes, sample_rate, bits_per_sample)
}

/// Encode interleaved integer samples as a FLAC stream.
pub fn encode_flac_interleaved(
    samples: &[i32],
    sample_rate: u32,
    channels: usize,
    bits_per_sample: u8,
) -> Result<Vec<u8>, FlacError> {
    if channels == 0 || !samples.len().is_multiple_of(channels) {
        return Err(FlacError::LengthMismatch {
            expected: channels,
            actual: samples.len(),
        });
    }
    let frames = samples.len() / channels;
    validate(sample_rate, channels, frames, bits_per_sample)?;
    let (min, max) = sample_range(bits_per_sample);
    let mut planes: Vec<Vec<i32>> = vec![Vec::with_capacity(frames); channels];
    for frame in 0..frames {
        for channel in 0..channels {
            planes[channel].push(samples[frame * channels + channel].clamp(min, max));
        }
    }
    let refs: Vec<&[i32]> = planes.iter().map(Vec::as_slice).collect();
    encode_planes(&refs, sample_rate, bits_per_sample)
}

/// Encode planar `f32` samples and write them to a `.flac` file.
pub fn write_flac(
    path: impl AsRef<Path>,
    samples: &[f32],
    sample_rate: u32,
    channels: usize,
    frames: usize,
    bits_per_sample: u8,
) -> Result<(), FlacError> {
    let bytes = encode_flac(samples, sample_rate, channels, frames, bits_per_sample)?;
    std::fs::write(path, bytes).map_err(|error| FlacError::Io(error.to_string()))
}

/// Quantize one `f32` sample to a signed integer for `bits` bits.
///
/// Non-finite values become zero, and values outside `-1..=1` clamp.
pub fn quantize(sample: f32, bits: u8) -> i32 {
    let (min, max) = sample_range(bits);
    if !sample.is_finite() {
        return 0;
    }
    let scale = max as f32;
    let value = (sample.clamp(-1.0, 1.0) * scale).round() as i64;
    value.clamp(i64::from(min), i64::from(max)) as i32
}

fn sample_range(bits: u8) -> (i32, i32) {
    if bits >= 32 {
        return (i32::MIN + 1, i32::MAX);
    }
    let max = (1_i64 << (bits - 1)) - 1;
    (-max as i32, max as i32)
}

fn validate(
    sample_rate: u32,
    channels: usize,
    frames: usize,
    bits_per_sample: u8,
) -> Result<(), FlacError> {
    if !(1..=655_350).contains(&sample_rate) {
        return Err(FlacError::InvalidSampleRate(sample_rate));
    }
    if !(1..=2).contains(&channels) {
        return Err(FlacError::InvalidChannels(channels));
    }
    if bits_per_sample != 16 && bits_per_sample != 24 {
        return Err(FlacError::InvalidBits(bits_per_sample));
    }
    if frames == 0 {
        return Err(FlacError::Empty);
    }
    if frames as u64 > MAX_TOTAL_SAMPLES {
        return Err(FlacError::TooLong(frames));
    }
    Ok(())
}

/// Encode already-quantized channel planes.
///
/// Both public encoders quantize or clamp before this step, so the planes
/// already hold signed values in the FLAC range.
fn encode_planes(
    planes: &[&[i32]],
    sample_rate: u32,
    bits_per_sample: u8,
) -> Result<Vec<u8>, FlacError> {
    let channels = planes.len();
    let frames = planes.first().map_or(0, |plane| plane.len());
    let mut out = Vec::with_capacity(frames / 2 + 128);
    out.extend_from_slice(b"fLaC");
    write_stream_info(&mut out, sample_rate, channels, bits_per_sample, frames);
    let mut frame_number = 0_u64;
    let mut start = 0_usize;
    while start < frames {
        let block_frames = BLOCK_SIZE.min(frames - start);
        let frame = encode_frame(planes, start, block_frames, frame_number, bits_per_sample);
        out.extend_from_slice(&frame);
        frame_number += 1;
        start += block_frames;
    }
    Ok(out)
}

fn write_stream_info(
    out: &mut Vec<u8>,
    sample_rate: u32,
    channels: usize,
    bits_per_sample: u8,
    frames: usize,
) {
    // Last metadata block flag plus block type 0 (STREAMINFO), then the
    // 24-bit length, 34 bytes.
    out.push(0x80);
    out.extend_from_slice(&[0x00, 0x00, 0x22]);
    // FLAC requires a STREAMINFO block size of at least 16 samples; a final
    // short frame may still be smaller.
    let block = BLOCK_SIZE.min(frames).max(16) as u16;
    out.extend_from_slice(&block.to_be_bytes());
    out.extend_from_slice(&block.to_be_bytes());
    // Minimum and maximum frame size stay unknown (zero).
    out.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    let packed: u64 = ((u64::from(sample_rate) & 0x000F_FFFF) << 44)
        | (((channels as u64 - 1) & 0x7) << 41)
        | ((u64::from(bits_per_sample - 1) & 0x1F) << 36)
        | ((frames as u64) & MAX_TOTAL_SAMPLES);
    out.extend_from_slice(&packed.to_be_bytes());
    // No MD5 signature (all zeros means unset).
    out.extend_from_slice(&[0_u8; 16]);
}

fn encode_frame(
    planes: &[&[i32]],
    start: usize,
    block_frames: usize,
    frame_number: u64,
    bits_per_sample: u8,
) -> Vec<u8> {
    let channels = planes.len();
    let size_code: u64 = match bits_per_sample {
        8 => 1,
        12 => 2,
        16 => 4,
        20 => 5,
        24 => 6,
        _ => 0,
    };
    let mut header = BitWriter::new();
    // Sync code 0b11111111111110, reserved 0, fixed-blocksize strategy 0.
    header.write_bits(0b1111_1111_1111_1110, 14);
    header.write_bits(0, 1);
    header.write_bits(0, 1);
    // Block size 16-bit (blocksize - 1) placed at the end of the header.
    header.write_bits(0b0111, 4);
    // Sample rate comes from STREAMINFO.
    header.write_bits(0, 4);
    // Independent channels.
    header.write_bits((channels as u64) - 1, 4);
    header.write_bits(size_code, 3);
    header.write_bits(0, 1);
    for byte in utf8_number(frame_number) {
        header.write_bits(u64::from(byte), 8);
    }
    header.write_bits(block_frames as u64 - 1, 16);
    let header_bytes = header.finish();
    let mut frame = Vec::with_capacity(64 + block_frames * channels * 3);
    frame.extend_from_slice(&header_bytes);
    frame.push(crc8(&header_bytes));

    let mut writer = BitWriter::with_bytes(frame);
    for plane in planes {
        let block = &plane[start..start + block_frames];
        let constant = block.iter().all(|sample| *sample == block[0]);
        writer.write_bits(0, 1);
        if constant {
            writer.write_bits(0b000000, 6);
        } else {
            writer.write_bits(0b000001, 6);
        }
        writer.write_bits(0, 1);
        let bits = u32::from(bits_per_sample);
        if constant {
            writer.write_signed(block[0], bits);
        } else {
            for &sample in block {
                writer.write_signed(sample, bits);
            }
        }
    }
    let mut bytes = writer.finish();
    let checksum = crc16(&bytes);
    bytes.extend_from_slice(&checksum.to_be_bytes());
    bytes
}

/// MSB-first bit writer that appends to a byte buffer.
struct BitWriter {
    bytes: Vec<u8>,
    accumulator: u8,
    bits: u8,
}

impl BitWriter {
    fn new() -> Self {
        Self::with_bytes(Vec::new())
    }

    fn with_bytes(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            accumulator: 0,
            bits: 0,
        }
    }

    fn write_bits(&mut self, value: u64, count: u32) {
        let mut remaining = count;
        while remaining > 0 {
            let space = 8 - self.bits;
            let take = remaining.min(u32::from(space));
            let shift = remaining - take;
            let mask = if take >= 8 {
                u64::MAX
            } else {
                (1_u64 << take) - 1
            };
            let chunk = ((value >> shift) & mask) as u8;
            let combined = (u16::from(self.accumulator) << take) | u16::from(chunk);
            self.accumulator = combined as u8;
            self.bits += take as u8;
            remaining -= take;
            if self.bits == 8 {
                self.bytes.push(self.accumulator);
                self.accumulator = 0;
                self.bits = 0;
            }
        }
    }

    fn write_signed(&mut self, value: i32, bits: u32) {
        let mask = (1_u64 << bits) - 1;
        self.write_bits((i64::from(value) as u64) & mask, bits);
    }

    fn finish(mut self) -> Vec<u8> {
        if self.bits > 0 {
            let pad = 8 - self.bits;
            let padded = (u16::from(self.accumulator) << pad) as u8;
            self.bytes.push(padded);
        }
        self.bytes
    }
}

/// FLAC UTF-8-like coded frame number, up to 36 bits.
fn utf8_number(value: u64) -> Vec<u8> {
    let extra = if value < 0x80 {
        0
    } else if value < 0x800 {
        1
    } else if value < 0x10000 {
        2
    } else if value < 0x200000 {
        3
    } else if value < 0x4000000 {
        4
    } else if value < 0x80000000 {
        5
    } else {
        6
    };
    if extra == 0 {
        return vec![value as u8];
    }
    let prefix: u8 = match extra {
        1 => 0xC0,
        2 => 0xE0,
        3 => 0xF0,
        4 => 0xF8,
        5 => 0xFC,
        _ => 0xFE,
    };
    let lead_bits = 6 - extra;
    let lead_mask = if lead_bits == 0 {
        0
    } else {
        (1_u64 << lead_bits) - 1
    };
    let mut out = Vec::with_capacity(extra + 1);
    out.push(prefix | ((value >> (6 * extra)) as u8 & lead_mask as u8));
    for index in (0..extra).rev() {
        out.push(0x80 | ((value >> (6 * index)) as u8 & 0x3F));
    }
    out
}

fn crc8(bytes: &[u8]) -> u8 {
    let mut crc = 0_u8;
    for &byte in bytes {
        crc ^= byte;
        for _ in 0..8 {
            crc = if crc & 0x80 != 0 {
                (crc << 1) ^ 0x07
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn crc16(bytes: &[u8]) -> u16 {
    let mut crc = 0_u16;
    for &byte in bytes {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x8005
            } else {
                crc << 1
            };
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "rustdaw-flac-encode-{}-{}-{name}.flac",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn sine_planar(channels: usize, frames: usize, bits: u8) -> Vec<f32> {
        let scale = ((1_i64 << (bits - 1)) - 1) as f32;
        let mut samples = vec![0.0_f32; channels * frames];
        for channel in 0..channels {
            for frame in 0..frames {
                let frequency = if channel == 0 { 440.0 } else { 660.0 };
                let value =
                    (std::f32::consts::TAU * frequency * frame as f32 / 48_000.0).sin() * 0.5;
                samples[channel * frames + frame] = (value * scale).round() / scale;
            }
        }
        samples
    }

    fn decode_claxon(bytes: &[u8]) -> (u32, u32, Vec<i32>) {
        let path = temp_path("decode");
        std::fs::write(&path, bytes).unwrap();
        let mut reader = claxon::FlacReader::open(&path).unwrap();
        let info = reader.streaminfo();
        let sample_rate = info.sample_rate;
        let channels = info.channels;
        let samples: Vec<i32> = reader.samples().map(Result::unwrap).collect();
        std::fs::remove_file(path).unwrap();
        (sample_rate, channels, samples)
    }

    fn decode_symphonia(bytes: &[u8]) -> (usize, usize, Vec<f32>) {
        use symphonia::core::audio::SampleBuffer;
        use symphonia::core::codecs::DecoderOptions;
        use symphonia::core::formats::FormatOptions;
        use symphonia::core::io::MediaSourceStream;
        use symphonia::core::meta::MetadataOptions;
        use symphonia::core::probe::Hint;

        let path = temp_path("symphonia");
        std::fs::write(&path, bytes).unwrap();
        let file = std::fs::File::open(&path).unwrap();
        let source = MediaSourceStream::new(Box::new(file), Default::default());
        let mut hint = Hint::new();
        hint.with_extension("flac");
        let probed = symphonia::default::get_probe()
            .format(
                &hint,
                source,
                &FormatOptions::default(),
                &MetadataOptions::default(),
            )
            .unwrap();
        let mut format = probed.format;
        let track = format.default_track().unwrap();
        let track_id = track.id;
        let mut decoder = symphonia::default::get_codecs()
            .make(&track.codec_params, &DecoderOptions::default())
            .unwrap();
        let mut channels = 0;
        let mut frames = 0;
        let mut interleaved = Vec::new();
        loop {
            let packet = match format.next_packet() {
                Ok(packet) => packet,
                Err(symphonia::core::errors::Error::IoError(error))
                    if error.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    break;
                }
                Err(error) => panic!("symphonia read: {error}"),
            };
            if packet.track_id() != track_id {
                continue;
            }
            let decoded = decoder.decode(&packet).unwrap();
            let spec = *decoded.spec();
            channels = spec.channels.count();
            frames += decoded.frames();
            let mut buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
            buffer.copy_interleaved_ref(decoded);
            interleaved.extend_from_slice(buffer.samples());
        }
        std::fs::remove_file(path).unwrap();
        (channels, frames, interleaved)
    }

    #[test]
    fn header_has_flac_marker_streaminfo_and_sync() {
        let samples = [0.0_f32, 0.25, -0.25, 0.0, 0.5, -0.5, 0.1, -0.1];
        let bytes = encode_flac(&samples, 48_000, 1, 8, 16).unwrap();
        assert_eq!(&bytes[..4], b"fLaC");
        assert_eq!(bytes[4], 0x80, "last metadata block, type STREAMINFO");
        assert_eq!(&bytes[5..8], &[0, 0, 34], "STREAMINFO is 34 bytes");
        let packed = u64::from_be_bytes(bytes[18..26].try_into().unwrap());
        assert_eq!((packed >> 44) & 0x000F_FFFF, 48_000);
        assert_eq!((packed >> 41) & 0x7, 0, "mono");
        assert_eq!((packed >> 36) & 0x1F, 15, "16 bits per sample");
        assert_eq!(packed & 0x000F_FFFF_FFFF, 8, "eight total samples");
        assert_eq!(&bytes[26..42], &[0_u8; 16], "MD5 unset");
        assert_eq!(bytes[42], 0xFF);
        assert_eq!(bytes[43], 0xF8, "sync code, reserved bit, fixed strategy");
        assert!(bytes.len() > 44, "frame body and CRC-16 follow the header");
    }

    #[test]
    fn empty_and_invalid_inputs_are_refused() {
        assert_eq!(encode_flac(&[], 48_000, 1, 0, 16), Err(FlacError::Empty));
        assert_eq!(
            encode_flac(&[0.0; 4], 48_000, 1, 4, 12),
            Err(FlacError::InvalidBits(12))
        );
        assert_eq!(
            encode_flac(&[0.0; 4], 0, 1, 4, 16),
            Err(FlacError::InvalidSampleRate(0))
        );
        assert_eq!(
            encode_flac(&[0.0; 8], 48_000, 3, 2, 16).unwrap_err(),
            FlacError::InvalidChannels(3)
        );
        // Three channels with a valid-looking length.
        let samples = [0.0_f32; 12];
        assert_eq!(
            encode_flac(&samples, 48_000, 3, 4, 16).unwrap_err(),
            FlacError::InvalidChannels(3)
        );
        assert_eq!(
            encode_flac(&[0.0; 3], 48_000, 1, 4, 16),
            Err(FlacError::LengthMismatch {
                expected: 4,
                actual: 3
            })
        );
    }

    #[test]
    fn quantize_clamps_and_scales() {
        assert_eq!(quantize(0.0, 16), 0);
        assert_eq!(quantize(1.0, 16), 32_767);
        assert_eq!(quantize(-1.0, 16), -32_767);
        assert_eq!(quantize(2.0, 24), 8_388_607);
        assert_eq!(quantize(f32::NAN, 16), 0);
        assert_eq!(quantize(f32::INFINITY, 24), 0);
    }

    #[test]
    fn utf8_frame_numbers_match_the_flac_rules() {
        assert_eq!(utf8_number(0), vec![0x00]);
        assert_eq!(utf8_number(0x7F), vec![0x7F]);
        assert_eq!(utf8_number(0x80), vec![0xC2, 0x80]);
        assert_eq!(utf8_number(0x7FF), vec![0xDF, 0xBF]);
        assert_eq!(utf8_number(0x800), vec![0xE0, 0xA0, 0x80]);
        assert_eq!(utf8_number(0xFFFF), vec![0xEF, 0xBF, 0xBF]);
        assert_eq!(utf8_number(0x1FFFFF).len(), 4);
        assert_eq!(utf8_number(0x200000).len(), 5);
        assert_eq!(utf8_number(0x7FFFFFFF).len(), 6);
        assert_eq!(utf8_number(0x80000000).len(), 7);
        assert_eq!(utf8_number(0xFFFFFFFFF).len(), 7);
    }

    #[test]
    fn checksums_match_known_vectors() {
        // CRC-8 of the sync header bytes "123456789" is 0xF4 for poly 0x07.
        assert_eq!(crc8(b"123456789"), 0xF4);
        // CRC-16/UMTS (poly 0x8005, init 0) of "123456789" is 0xFEE8.
        assert_eq!(crc16(b"123456789"), 0xFEE8);
    }

    #[test]
    fn sixteen_bit_mono_round_trips_through_claxon() {
        let frames = 4_800;
        let samples = sine_planar(1, frames, 16);
        let bytes = encode_flac(&samples, 48_000, 1, frames, 16).unwrap();
        let (rate, channels, decoded) = decode_claxon(&bytes);
        assert_eq!(rate, 48_000);
        assert_eq!(channels, 1);
        assert_eq!(decoded.len(), frames);
        for frame in [0, 1, 123, 2_400, frames - 1] {
            let expected = quantize(samples[frame], 16);
            assert_eq!(decoded[frame], expected, "frame {frame}");
        }
        assert!(decoded.iter().any(|sample| *sample != 0));
    }

    #[test]
    fn twenty_four_bit_stereo_round_trips_through_claxon() {
        let frames = 5_000;
        let samples = sine_planar(2, frames, 24);
        let bytes = encode_flac(&samples, 44_100, 2, frames, 24).unwrap();
        let (rate, channels, decoded) = decode_claxon(&bytes);
        assert_eq!(rate, 44_100);
        assert_eq!(channels, 2);
        assert_eq!(decoded.len(), frames * 2);
        for frame in [0, 7, 4_095, 4_096, 4_999] {
            for channel in 0..2 {
                let expected = quantize(samples[channel * frames + frame], 24);
                let actual = decoded[frame * 2 + channel];
                assert_eq!(actual, expected, "frame {frame} ch {channel}");
            }
        }
        assert_ne!(
            decoded[10 * 2],
            decoded[10 * 2 + 1],
            "stereo channels stay independent"
        );
    }

    #[test]
    fn short_and_silent_inputs_round_trip() {
        let short = [0.0_f32, 0.5, -0.5];
        let bytes = encode_flac(&short, 22_050, 1, 3, 16).unwrap();
        let (rate, _, decoded) = decode_claxon(&bytes);
        assert_eq!(rate, 22_050);
        assert_eq!(
            decoded,
            short.iter().map(|s| quantize(*s, 16)).collect::<Vec<_>>()
        );

        let silence = vec![0.0_f32; 1_000];
        let bytes = encode_flac(&silence, 48_000, 1, 1_000, 16).unwrap();
        let (_, _, decoded) = decode_claxon(&bytes);
        assert_eq!(decoded.len(), 1_000);
        assert!(decoded.iter().all(|sample| *sample == 0));
        // A constant block uses a constant subframe and stays compact.
        assert!(bytes.len() < 200, "silence took {} bytes", bytes.len());
    }

    #[test]
    fn interleaved_integer_input_round_trips() {
        let frames = 300;
        let mut interleaved = Vec::with_capacity(frames * 2);
        for frame in 0..frames {
            let left = ((frame as f64 * 0.1).sin() * 12_000.0) as i32;
            let right = ((frame as f64 * 0.2).cos() * 12_000.0) as i32;
            interleaved.push(left);
            interleaved.push(right);
        }
        let bytes = encode_flac_interleaved(&interleaved, 48_000, 2, 16).unwrap();
        let (_, channels, decoded) = decode_claxon(&bytes);
        assert_eq!(channels, 2);
        assert_eq!(decoded, interleaved);
    }

    #[test]
    fn sixteen_bit_stereo_decodes_with_symphonia() {
        let frames = 4_800;
        let samples = sine_planar(2, frames, 16);
        let bytes = encode_flac(&samples, 48_000, 2, frames, 16).unwrap();
        let (channels, decoded_frames, interleaved) = decode_symphonia(&bytes);
        assert_eq!(channels, 2);
        assert_eq!(decoded_frames, frames);
        assert_eq!(interleaved.len(), frames * 2);
        for frame in [0, 100, 2_400, 4_799] {
            for channel in 0..2 {
                let expected = samples[channel * frames + frame];
                let actual = interleaved[frame * 2 + channel];
                assert!(
                    (actual - expected).abs() < 1e-3,
                    "frame {frame} ch {channel}"
                );
            }
        }
    }

    #[test]
    fn write_flac_creates_a_decodable_file() {
        let frames = 512;
        let samples = sine_planar(1, frames, 16);
        let path = temp_path("file");
        write_flac(&path, &samples, 48_000, 1, frames, 16).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(&bytes[..4], b"fLaC");
        let (rate, _, decoded) = decode_claxon(&bytes);
        assert_eq!(rate, 48_000);
        assert_eq!(decoded.len(), frames);
    }
}
