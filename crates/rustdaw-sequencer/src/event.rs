//! MIDI events, wire encoding, decoding and clock reception.
//!
//! The reference keeps one 40-byte `TMidiEvent` base with two slots and four
//! subclasses in `MIDIFileParser` (channel, file, SysEx and marker events).
//! The base constructor copies a 32-bit field at `+0xC` and 16 bytes at
//! `+0x10`. `TChannelEvent` adds five bytes at `+0x20..+0x25`. The device
//! layer has `TMIDIInput` (280 B, 17 slots), `TMidiOutput` (200 B, 17 slots),
//! `TMIDIThread` (128 B, 4 slots) and `TMIDIClockReceiver` (120 B).
//!
//! See `08-sequencer.md` section 2.

use crate::{SequencerError, Tick, TICKS_PER_CLOCK};

/// MIDI clock pulses in one song-position unit.
const CLOCKS_PER_SONG_POSITION: u64 = 6;

/// Largest SysEx block the decoder buffers before it refuses the stream.
pub const MAX_SYSEX_BYTES: usize = 1 << 20;

/// One MIDI channel voice or system message.
#[derive(Clone, Debug, PartialEq)]
pub enum MidiMessage {
    /// Note released. Velocity is kept for release velocity.
    NoteOff {
        /// Note number 0..=127.
        key: u8,
        /// Release velocity 0..=127.
        velocity: u8,
    },
    /// Note pressed. A velocity of zero is a note-off in running status.
    NoteOn {
        /// Note number 0..=127.
        key: u8,
        /// Attack velocity 0..=127.
        velocity: u8,
    },
    /// Polyphonic key pressure.
    PolyPressure {
        /// Note number.
        key: u8,
        /// Pressure 0..=127.
        pressure: u8,
    },
    /// Controller change.
    ControlChange {
        /// Controller number 0..=127.
        controller: u8,
        /// Controller value 0..=127.
        value: u8,
    },
    /// Program change.
    ProgramChange {
        /// Program number 0..=127.
        program: u8,
    },
    /// Channel pressure.
    ChannelPressure {
        /// Pressure 0..=127.
        pressure: u8,
    },
    /// Pitch bend in the 14-bit range. 8192 is the center.
    PitchBend {
        /// 0..=16383.
        value: u16,
    },
    /// System exclusive payload without the `F0` and `F7` bytes.
    SysEx(Vec<u8>),
    /// MIDI timing clock, 24 per quarter note.
    Clock,
    /// Start from the first beat.
    Start,
    /// Continue from the current position.
    Continue,
    /// Stop.
    Stop,
    /// MIDI time code quarter frame.
    MtcQuarterFrame(u8),
    /// Song position in sixteenth notes.
    SongPosition(u16),
    /// Song select.
    SongSelect(u8),
    /// Tune request.
    TuneRequest,
    /// Active sensing.
    ActiveSensing,
    /// Reset all receivers.
    Reset,
    /// MIDI file marker. It has no wire form.
    Marker(String),
}

impl MidiMessage {
    /// Status byte for a channel message. A marker has no status.
    pub fn status(&self, channel: u8) -> Option<u8> {
        let channel = channel & 0x0F;
        match self {
            Self::NoteOff { .. } => Some(0x80 | channel),
            Self::NoteOn { .. } => Some(0x90 | channel),
            Self::PolyPressure { .. } => Some(0xA0 | channel),
            Self::ControlChange { .. } => Some(0xB0 | channel),
            Self::ProgramChange { .. } => Some(0xC0 | channel),
            Self::ChannelPressure { .. } => Some(0xD0 | channel),
            Self::PitchBend { .. } => Some(0xE0 | channel),
            Self::SysEx(_) => Some(0xF0),
            Self::Clock => Some(0xF8),
            Self::Start => Some(0xFA),
            Self::Continue => Some(0xFB),
            Self::Stop => Some(0xFC),
            Self::MtcQuarterFrame(_) => Some(0xF1),
            Self::SongPosition(_) => Some(0xF2),
            Self::SongSelect(_) => Some(0xF3),
            Self::TuneRequest => Some(0xF6),
            Self::ActiveSensing => Some(0xFE),
            Self::Reset => Some(0xFF),
            Self::Marker(_) => None,
        }
    }

    /// True for a system real-time message. Real-time bytes may sit inside a
    /// SysEx block.
    pub const fn is_realtime(&self) -> bool {
        matches!(
            self,
            Self::Clock
                | Self::Start
                | Self::Continue
                | Self::Stop
                | Self::ActiveSensing
                | Self::Reset
        )
    }

    /// True for a channel voice message.
    pub const fn is_channel(&self) -> bool {
        matches!(
            self,
            Self::NoteOff { .. }
                | Self::NoteOn { .. }
                | Self::PolyPressure { .. }
                | Self::ControlChange { .. }
                | Self::ProgramChange { .. }
                | Self::ChannelPressure { .. }
                | Self::PitchBend { .. }
        )
    }

    fn validate(&self) -> Result<(), SequencerError> {
        match self {
            Self::NoteOff { key, velocity } | Self::NoteOn { key, velocity } => {
                check7(*key)?;
                check7(*velocity)
            }
            Self::PolyPressure { key, pressure } => {
                check7(*key)?;
                check7(*pressure)
            }
            Self::ControlChange { controller, value } => {
                check7(*controller)?;
                check7(*value)
            }
            Self::ProgramChange { program } => check7(*program),
            Self::ChannelPressure { pressure } => check7(*pressure),
            Self::PitchBend { value } => {
                if *value > 16_383 {
                    return Err(SequencerError::Midi(format!("pitch bend {value}")));
                }
                Ok(())
            }
            Self::SysEx(data) => {
                if data.iter().any(|byte| *byte >= 0x80) {
                    return Err(SequencerError::Midi(
                        "SysEx data has the high bit set".into(),
                    ));
                }
                Ok(())
            }
            Self::MtcQuarterFrame(value) => {
                if *value > 0x7F {
                    return Err(SequencerError::Midi(
                        "MTC quarter frame is above 127".into(),
                    ));
                }
                Ok(())
            }
            Self::SongPosition(value) => {
                if *value > 16_383 {
                    return Err(SequencerError::Midi(format!("song position {value}")));
                }
                Ok(())
            }
            Self::SongSelect(value) => check7(*value),
            Self::Clock
            | Self::Start
            | Self::Continue
            | Self::Stop
            | Self::TuneRequest
            | Self::ActiveSensing
            | Self::Reset
            | Self::Marker(_) => Ok(()),
        }
    }
}

fn check7(value: u8) -> Result<(), SequencerError> {
    if value > 127 {
        return Err(SequencerError::InvalidVelocity(value));
    }
    Ok(())
}

/// One event at an absolute tick.
#[derive(Clone, Debug, PartialEq)]
pub struct MidiEvent {
    /// Absolute tick.
    pub tick: Tick,
    /// MIDI channel 0..=15. System messages use 0.
    pub channel: u8,
    /// Event payload.
    pub message: MidiMessage,
}

impl MidiEvent {
    /// Build an event and check the tick and the channel.
    pub fn new(tick: Tick, channel: u8, message: MidiMessage) -> Result<Self, SequencerError> {
        if tick < 0 {
            return Err(SequencerError::InvalidTick(tick));
        }
        if channel > 15 {
            return Err(SequencerError::InvalidChannel(channel));
        }
        Ok(Self {
            tick,
            channel,
            message,
        })
    }
}

/// Writes MIDI bytes and keeps one running status.
#[derive(Clone, Debug, Default)]
pub struct MidiEncoder {
    running: Option<u8>,
}

impl MidiEncoder {
    /// Start with no running status.
    pub const fn new() -> Self {
        Self { running: None }
    }

    /// The channel status that the next message may reuse.
    pub const fn running(&self) -> Option<u8> {
        self.running
    }

    /// Forget the running status.
    pub fn reset(&mut self) {
        self.running = None;
    }

    /// Encode one event. A marker is refused because it has no wire form.
    pub fn encode(&mut self, event: &MidiEvent, out: &mut Vec<u8>) -> Result<(), SequencerError> {
        if event.tick < 0 {
            return Err(SequencerError::InvalidTick(event.tick));
        }
        if event.channel > 15 {
            return Err(SequencerError::InvalidChannel(event.channel));
        }
        event.message.validate()?;

        match &event.message {
            MidiMessage::Marker(_) => {
                return Err(SequencerError::Midi(
                    "a marker is a file event, not a wire message".into(),
                ));
            }
            MidiMessage::SysEx(data) => {
                out.push(0xF0);
                out.extend_from_slice(data);
                out.push(0xF7);
                self.running = None;
            }
            MidiMessage::Clock => out.push(0xF8),
            MidiMessage::Start => out.push(0xFA),
            MidiMessage::Continue => out.push(0xFB),
            MidiMessage::Stop => out.push(0xFC),
            MidiMessage::ActiveSensing => out.push(0xFE),
            MidiMessage::Reset => out.push(0xFF),
            MidiMessage::TuneRequest => {
                out.push(0xF6);
                self.running = None;
            }
            MidiMessage::MtcQuarterFrame(value) => {
                out.extend_from_slice(&[0xF1, value & 0x7F]);
                self.running = None;
            }
            MidiMessage::SongPosition(value) => {
                out.extend_from_slice(&[0xF2, (value & 0x7F) as u8, (value >> 7) as u8]);
                self.running = None;
            }
            MidiMessage::SongSelect(value) => {
                out.extend_from_slice(&[0xF3, value & 0x7F]);
                self.running = None;
            }
            _ => {
                let status = event
                    .message
                    .status(event.channel)
                    .ok_or_else(|| SequencerError::Midi("message has no status".into()))?;
                if self.running != Some(status) {
                    out.push(status);
                    self.running = Some(status);
                }
                match &event.message {
                    MidiMessage::NoteOff { key, velocity }
                    | MidiMessage::NoteOn { key, velocity } => {
                        out.extend_from_slice(&[key & 0x7F, velocity & 0x7F]);
                    }
                    MidiMessage::PolyPressure { key, pressure } => {
                        out.extend_from_slice(&[key & 0x7F, pressure & 0x7F]);
                    }
                    MidiMessage::ControlChange { controller, value } => {
                        out.extend_from_slice(&[controller & 0x7F, value & 0x7F]);
                    }
                    MidiMessage::ProgramChange { program } => out.push(program & 0x7F),
                    MidiMessage::ChannelPressure { pressure } => out.push(pressure & 0x7F),
                    MidiMessage::PitchBend { value } => {
                        out.push((value & 0x7F) as u8);
                        out.push((value >> 7) as u8);
                    }
                    _ => unreachable!("the channel arm is the only way here"),
                }
            }
        }
        Ok(())
    }
}

/// Streaming MIDI byte decoder with running-status support.
#[derive(Clone, Debug, Default)]
pub struct MidiDecoder {
    status: Option<u8>,
    data: Vec<u8>,
    sysex: Option<Vec<u8>>,
}

impl MidiDecoder {
    /// Start a decoder with no state.
    pub fn new() -> Self {
        Self::default()
    }

    /// True while a SysEx block is open.
    pub const fn in_sysex(&self) -> bool {
        self.sysex.is_some()
    }

    /// Feed one byte. It returns one message when a message completes.
    pub fn feed(&mut self, byte: u8) -> Result<Option<MidiMessage>, SequencerError> {
        if byte >= 0xF8 {
            return Ok(match byte {
                0xF8 => Some(MidiMessage::Clock),
                0xFA => Some(MidiMessage::Start),
                0xFB => Some(MidiMessage::Continue),
                0xFC => Some(MidiMessage::Stop),
                0xFE => Some(MidiMessage::ActiveSensing),
                0xFF => Some(MidiMessage::Reset),
                _ => None,
            });
        }

        if byte == 0xF7 {
            if let Some(data) = self.sysex.take() {
                self.status = None;
                self.data.clear();
                return Ok(Some(MidiMessage::SysEx(data)));
            }
            return Ok(None);
        }

        if byte >= 0x80 {
            self.sysex = None;
            self.data.clear();
            self.status = None;
            match byte {
                0xF0 => {
                    self.sysex = Some(Vec::new());
                }
                0xF1..=0xF3 => self.status = Some(byte),
                0xF4 | 0xF5 => {}
                0xF6 => return Ok(Some(MidiMessage::TuneRequest)),
                _ => self.status = Some(byte),
            }
            return Ok(None);
        }

        if let Some(data) = self.sysex.as_mut() {
            if data.len() >= MAX_SYSEX_BYTES {
                self.sysex = None;
                return Err(SequencerError::Midi("SysEx block is too large".into()));
            }
            data.push(byte);
            return Ok(None);
        }

        let Some(status) = self.status else {
            return Err(SequencerError::Midi(
                "data byte before a status byte".into(),
            ));
        };
        self.data.push(byte);
        if self.data.len() < data_len(status) {
            return Ok(None);
        }
        let message = build(status, &self.data)?;
        self.data.clear();
        if status >= 0xF0 {
            self.status = None;
        }
        Ok(Some(message))
    }

    /// Feed a byte slice and collect every complete message.
    pub fn feed_slice(&mut self, bytes: &[u8]) -> Result<Vec<MidiMessage>, SequencerError> {
        let mut out = Vec::new();
        for byte in bytes {
            if let Some(message) = self.feed(*byte)? {
                out.push(message);
            }
        }
        Ok(out)
    }

    /// Check that no partial message waits.
    pub fn finish(&self) -> Result<(), SequencerError> {
        if self.sysex.is_some() {
            return Err(SequencerError::Midi("unterminated SysEx block".into()));
        }
        if !self.data.is_empty() {
            return Err(SequencerError::Midi("truncated MIDI message".into()));
        }
        Ok(())
    }
}

const fn data_len(status: u8) -> usize {
    match status {
        0xF1 | 0xF3 => 1,
        0xF2 => 2,
        _ => match status & 0xF0 {
            0xC0 | 0xD0 => 1,
            _ => 2,
        },
    }
}

fn build(status: u8, data: &[u8]) -> Result<MidiMessage, SequencerError> {
    if status >= 0xF0 {
        return match (status, data) {
            (0xF1, [value]) => Ok(MidiMessage::MtcQuarterFrame(*value)),
            (0xF2, [low, high]) => Ok(MidiMessage::SongPosition(
                u16::from(*low) | (u16::from(*high) << 7),
            )),
            (0xF3, [value]) => Ok(MidiMessage::SongSelect(*value)),
            _ => Err(SequencerError::Midi("unsupported system message".into())),
        };
    }
    let channel = status & 0x0F;
    match status & 0xF0 {
        0x80 => Ok(MidiMessage::NoteOff {
            key: data[0],
            velocity: data[1],
        }),
        0x90 => Ok(MidiMessage::NoteOn {
            key: data[0],
            velocity: data[1],
        }),
        0xA0 => Ok(MidiMessage::PolyPressure {
            key: data[0],
            pressure: data[1],
        }),
        0xB0 => Ok(MidiMessage::ControlChange {
            controller: data[0],
            value: data[1],
        }),
        0xC0 => Ok(MidiMessage::ProgramChange { program: data[0] }),
        0xD0 => Ok(MidiMessage::ChannelPressure { pressure: data[0] }),
        0xE0 => Ok(MidiMessage::PitchBend {
            value: u16::from(data[0]) | (u16::from(data[1]) << 7),
        }),
        _ => Err(SequencerError::Midi(format!(
            "unsupported status 0x{status:02X} on channel {channel}"
        ))),
    }
}

/// Counts MIDI clock and tracks the external transport.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MidiClockReceiver {
    pulses: u64,
    running: bool,
}

impl MidiClockReceiver {
    /// Start at zero, stopped.
    pub const fn new() -> Self {
        Self {
            pulses: 0,
            running: false,
        }
    }

    /// True after start or continue, until stop.
    pub const fn running(&self) -> bool {
        self.running
    }

    /// Clock pulses since the last start or song position.
    pub const fn pulses(&self) -> u64 {
        self.pulses
    }

    /// Position in 96 PPQ ticks.
    pub fn position_ticks(&self) -> Tick {
        (self.pulses * TICKS_PER_CLOCK as u64) as Tick
    }

    /// Apply one message. Other messages are ignored.
    pub fn on(&mut self, message: &MidiMessage) {
        match message {
            MidiMessage::Clock => self.pulses = self.pulses.saturating_add(1),
            MidiMessage::Start => {
                self.running = true;
                self.pulses = 0;
            }
            MidiMessage::Continue => self.running = true,
            MidiMessage::Stop => self.running = false,
            MidiMessage::SongPosition(position) => {
                self.pulses = u64::from(*position) * CLOCKS_PER_SONG_POSITION;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MIDI_CLOCK_PPQN, PPQ};

    #[test]
    fn channel_messages_round_trip_with_running_status() {
        let mut encoder = MidiEncoder::new();
        let mut bytes = Vec::new();
        encoder
            .encode(
                &MidiEvent::new(
                    0,
                    0,
                    MidiMessage::NoteOn {
                        key: 60,
                        velocity: 100,
                    },
                )
                .unwrap(),
                &mut bytes,
            )
            .unwrap();
        encoder
            .encode(
                &MidiEvent::new(
                    0,
                    0,
                    MidiMessage::NoteOn {
                        key: 64,
                        velocity: 90,
                    },
                )
                .unwrap(),
                &mut bytes,
            )
            .unwrap();
        assert_eq!(bytes, [0x90, 60, 100, 64, 90]);

        let mut decoder = MidiDecoder::new();
        let messages = decoder.feed_slice(&bytes).unwrap();
        assert_eq!(
            messages,
            [
                MidiMessage::NoteOn {
                    key: 60,
                    velocity: 100
                },
                MidiMessage::NoteOn {
                    key: 64,
                    velocity: 90
                }
            ]
        );
        assert_eq!(encoder.running(), Some(0x90));
    }

    #[test]
    fn all_channel_messages_encode_and_decode() {
        let cases = [
            (
                MidiMessage::NoteOff {
                    key: 1,
                    velocity: 2,
                },
                0x81,
            ),
            (
                MidiMessage::PolyPressure {
                    key: 3,
                    pressure: 4,
                },
                0xA1,
            ),
            (
                MidiMessage::ControlChange {
                    controller: 7,
                    value: 99,
                },
                0xB1,
            ),
            (MidiMessage::ProgramChange { program: 12 }, 0xC1),
            (MidiMessage::ChannelPressure { pressure: 13 }, 0xD1),
            (MidiMessage::PitchBend { value: 16_000 }, 0xE1),
        ];
        for (message, status) in cases {
            let mut encoder = MidiEncoder::new();
            let mut bytes = Vec::new();
            encoder
                .encode(&MidiEvent::new(4, 1, message.clone()).unwrap(), &mut bytes)
                .unwrap();
            assert_eq!(bytes[0], status);
            let mut decoder = MidiDecoder::new();
            assert_eq!(decoder.feed_slice(&bytes).unwrap(), [message]);
        }
    }

    #[test]
    fn pitch_bend_uses_both_bytes() {
        let mut encoder = MidiEncoder::new();
        let mut bytes = Vec::new();
        encoder
            .encode(
                &MidiEvent::new(0, 2, MidiMessage::PitchBend { value: 8192 }).unwrap(),
                &mut bytes,
            )
            .unwrap();
        assert_eq!(bytes, [0xE2, 0x00, 0x40]);
        let mut decoder = MidiDecoder::new();
        assert_eq!(
            decoder.feed_slice(&bytes).unwrap(),
            [MidiMessage::PitchBend { value: 8192 }]
        );
    }

    #[test]
    fn sysex_and_realtime_inside_it_are_separate() {
        let mut encoder = MidiEncoder::new();
        let mut bytes = Vec::new();
        encoder
            .encode(
                &MidiEvent::new(0, 0, MidiMessage::SysEx(vec![7, 8, 9])).unwrap(),
                &mut bytes,
            )
            .unwrap();
        assert_eq!(bytes, [0xF0, 7, 8, 9, 0xF7]);

        let mut decoder = MidiDecoder::new();
        assert_eq!(decoder.feed(0xF0).unwrap(), None);
        assert_eq!(decoder.feed(1).unwrap(), None);
        assert_eq!(decoder.feed(0xF8).unwrap(), Some(MidiMessage::Clock));
        assert_eq!(decoder.feed(2).unwrap(), None);
        assert_eq!(
            decoder.feed(0xF7).unwrap(),
            Some(MidiMessage::SysEx(vec![1, 2]))
        );
        decoder.finish().unwrap();
    }

    #[test]
    fn partial_and_orphan_data_are_errors() {
        let mut decoder = MidiDecoder::new();
        assert!(decoder.feed(60).is_err());
        assert_eq!(decoder.feed(0x90).unwrap(), None);
        assert_eq!(decoder.feed(60).unwrap(), None);
        assert!(decoder.finish().is_err());

        let mut decoder = MidiDecoder::new();
        decoder.feed(0xF0).unwrap();
        decoder.feed(1).unwrap();
        assert!(decoder.finish().is_err());
    }

    #[test]
    fn a_sysex_block_is_capped() {
        let mut decoder = MidiDecoder::new();
        decoder.feed(0xF0).unwrap();
        for _ in 0..MAX_SYSEX_BYTES {
            decoder.feed(1).unwrap();
        }
        assert!(decoder.feed(1).is_err());
        assert!(!decoder.in_sysex());
    }

    #[test]
    fn marker_has_no_wire_form() {
        let mut encoder = MidiEncoder::new();
        let mut bytes = Vec::new();
        assert!(encoder
            .encode(
                &MidiEvent::new(0, 0, MidiMessage::Marker("intro".into())).unwrap(),
                &mut bytes,
            )
            .is_err());
        assert!(bytes.is_empty());
    }

    #[test]
    fn a_system_message_clears_the_running_status() {
        let mut encoder = MidiEncoder::new();
        let mut bytes = Vec::new();
        encoder
            .encode(
                &MidiEvent::new(
                    0,
                    0,
                    MidiMessage::NoteOn {
                        key: 1,
                        velocity: 1,
                    },
                )
                .unwrap(),
                &mut bytes,
            )
            .unwrap();
        encoder
            .encode(
                &MidiEvent::new(0, 0, MidiMessage::SongPosition(0)).unwrap(),
                &mut bytes,
            )
            .unwrap();
        assert_eq!(encoder.running(), None);
        encoder
            .encode(
                &MidiEvent::new(
                    0,
                    0,
                    MidiMessage::NoteOn {
                        key: 2,
                        velocity: 2,
                    },
                )
                .unwrap(),
                &mut bytes,
            )
            .unwrap();
        assert_eq!(&bytes[6..], [0x90, 2, 2]);
    }

    #[test]
    fn clock_receiver_maps_pulses_and_song_position() {
        let mut clock = MidiClockReceiver::new();
        assert!(!clock.running());
        clock.on(&MidiMessage::Start);
        assert!(clock.running());
        for _ in 0..MIDI_CLOCK_PPQN {
            clock.on(&MidiMessage::Clock);
        }
        assert_eq!(clock.position_ticks(), PPQ);
        clock.on(&MidiMessage::SongPosition(4));
        assert_eq!(clock.position_ticks(), 4 * 6 * TICKS_PER_CLOCK);
        clock.on(&MidiMessage::Continue);
        assert!(clock.running());
        clock.on(&MidiMessage::Stop);
        assert!(!clock.running());
        clock.on(&MidiMessage::Start);
        assert_eq!(clock.position_ticks(), 0);
    }

    #[test]
    fn event_rejects_a_bad_tick_and_channel() {
        assert_eq!(
            MidiEvent::new(-1, 0, MidiMessage::Clock),
            Err(SequencerError::InvalidTick(-1))
        );
        assert_eq!(
            MidiEvent::new(0, 16, MidiMessage::Clock),
            Err(SequencerError::InvalidChannel(16))
        );
    }
}
