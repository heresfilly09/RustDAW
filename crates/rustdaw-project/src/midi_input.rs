//! Live MIDI input through `midir`.
//!
//! A `MidiInputDevice` keeps one `midir` connection alive and parses the raw
//! channel messages into [`LiveMidiEvent`] values. The callback runs on the
//! platform MIDI thread. `open` forwards the events into a bounded channel;
//! `open_with` lets the caller receive them directly.
//!
//! Virtual ports exist only on Linux and macOS. On Windows `open_virtual`
//! reports `Unsupported`; a loopback driver such as loopMIDI is the external
//! equivalent.

use crossbeam_channel::Sender;
use midir::MidiInput;

use crate::ProjectError;

/// A MIDI channel message kind that the session understands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiveMidiKind {
    /// Note start with a non-zero velocity.
    NoteOn,
    /// Note end, including note-on with velocity zero.
    NoteOff,
    /// Controller change.
    ControlChange,
    /// Pitch bend, `data1` is the low seven bits.
    PitchBend,
}

/// One parsed channel message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveMidiEvent {
    /// MIDI channel 0..=15.
    pub channel: u8,
    /// Message kind.
    pub kind: LiveMidiKind,
    /// First data byte: key, controller or bend low bits.
    pub data1: u8,
    /// Second data byte: velocity, controller value or bend high bits.
    pub data2: u8,
}

impl LiveMidiEvent {
    /// MIDI key for note events.
    pub const fn key(&self) -> u8 {
        self.data1
    }

    /// Attack velocity for note events.
    pub const fn velocity(&self) -> u8 {
        self.data2
    }

    /// Controller number for a controller change.
    pub const fn controller(&self) -> u8 {
        self.data1
    }

    /// Controller value for a controller change.
    pub const fn value(&self) -> u8 {
        self.data2
    }

    /// Signed 14-bit pitch bend, `-8192..=8191`, centred at zero.
    pub const fn bend(&self) -> i16 {
        (((self.data2 as i16) << 7) | self.data1 as i16) - 8_192
    }
}

/// Parse one complete MIDI channel message.
///
/// System real-time and system common messages return `None`; the session
/// handles notes, controllers and pitch bend. A channel message with fewer
/// than three bytes is refused because `midir` delivers complete messages.
pub fn parse_midi(message: &[u8]) -> Option<LiveMidiEvent> {
    let status = *message.first()?;
    if status < 0x80 {
        return None;
    }
    let channel = status & 0x0F;
    let data1 = *message.get(1)? & 0x7F;
    let data2 = *message.get(2)? & 0x7F;
    match status & 0xF0 {
        0x80 => Some(LiveMidiEvent {
            channel,
            kind: LiveMidiKind::NoteOff,
            data1,
            data2,
        }),
        0x90 if data2 == 0 => Some(LiveMidiEvent {
            channel,
            kind: LiveMidiKind::NoteOff,
            data1,
            data2,
        }),
        0x90 => Some(LiveMidiEvent {
            channel,
            kind: LiveMidiKind::NoteOn,
            data1,
            data2,
        }),
        0xB0 => Some(LiveMidiEvent {
            channel,
            kind: LiveMidiKind::ControlChange,
            data1,
            data2,
        }),
        0xE0 => Some(LiveMidiEvent {
            channel,
            kind: LiveMidiKind::PitchBend,
            data1,
            data2,
        }),
        _ => None,
    }
}

/// One MIDI input port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MidiPortInfo {
    /// Port index in `midir` enumeration order.
    pub index: usize,
    /// Display name reported by the driver.
    pub name: String,
}

/// A live MIDI input connection.
///
/// Dropping the value closes the port.
pub struct MidiInputDevice {
    _connection: midir::MidiInputConnection<()>,
}

impl MidiInputDevice {
    /// List the available MIDI input ports.
    pub fn ports() -> Result<Vec<MidiPortInfo>, ProjectError> {
        let input = MidiInput::new("RustDAW")
            .map_err(|error| ProjectError::Midi(format!("cannot open MIDI input: {error}")))?;
        Ok(input
            .ports()
            .iter()
            .enumerate()
            .map(|(index, port)| MidiPortInfo {
                index,
                name: input
                    .port_name(port)
                    .unwrap_or_else(|_| "<unnamed>".to_string()),
            })
            .collect())
    }

    /// Connect one port and send every parsed message to `sender`.
    pub fn open(index: usize, sender: Sender<LiveMidiEvent>) -> Result<Self, ProjectError> {
        Self::open_with(index, move |event| {
            let _ = sender.try_send(event);
        })
    }

    /// Connect one port and call `callback` on the MIDI thread for every
    /// parsed message.
    pub fn open_with<F>(index: usize, mut callback: F) -> Result<Self, ProjectError>
    where
        F: FnMut(LiveMidiEvent) + Send + 'static,
    {
        let input = MidiInput::new("RustDAW")
            .map_err(|error| ProjectError::Midi(format!("cannot open MIDI input: {error}")))?;
        let ports = input.ports();
        let port = ports.get(index).ok_or_else(|| {
            ProjectError::Midi(format!(
                "MIDI input port {index} does not exist; {} port(s) found",
                ports.len()
            ))
        })?;
        let name = input
            .port_name(port)
            .unwrap_or_else(|_| format!("port {index}"));
        let connection = input
            .connect(
                port,
                "RustDAW input",
                move |_timestamp, message, _data| {
                    if let Some(event) = parse_midi(message) {
                        callback(event);
                    }
                },
                (),
            )
            .map_err(|error| {
                ProjectError::Midi(format!("cannot connect MIDI input `{name}`: {error}"))
            })?;
        Ok(Self {
            _connection: connection,
        })
    }

    /// Open a virtual input port.
    ///
    /// `midir` supports virtual ports only on Linux and macOS. Windows has no
    /// virtual input in `midir`; use a loopback driver and a real port.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub fn open_virtual(name: &str, sender: Sender<LiveMidiEvent>) -> Result<Self, ProjectError> {
        let input = MidiInput::new("RustDAW")
            .map_err(|error| ProjectError::Midi(format!("cannot open MIDI input: {error}")))?;
        let connection = input
            .create_virtual(
                name,
                move |_timestamp, message, _data| {
                    if let Some(event) = parse_midi(message) {
                        let _ = sender.try_send(event);
                    }
                },
                (),
            )
            .map_err(|error| {
                ProjectError::Midi(format!(
                    "cannot create virtual MIDI input `{name}`: {error}"
                ))
            })?;
        Ok(Self {
            _connection: connection,
        })
    }

    /// Windows cannot create a virtual `midir` port.
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    pub fn open_virtual(_name: &str, _sender: Sender<LiveMidiEvent>) -> Result<Self, ProjectError> {
        Err(ProjectError::Midi(
            "virtual MIDI input is not supported on this platform; install a loopback driver"
                .to_string(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_controllers_and_bends_parse() {
        let note = parse_midi(&[0x90, 60, 100]).unwrap();
        assert_eq!(note.kind, LiveMidiKind::NoteOn);
        assert_eq!(note.channel, 0);
        assert_eq!(note.key(), 60);
        assert_eq!(note.velocity(), 100);

        let zero = parse_midi(&[0x91, 60, 0]).unwrap();
        assert_eq!(zero.kind, LiveMidiKind::NoteOff);
        assert_eq!(zero.channel, 1);

        let off = parse_midi(&[0x82, 62, 40]).unwrap();
        assert_eq!(off.kind, LiveMidiKind::NoteOff);

        let cc = parse_midi(&[0xB3, 7, 90]).unwrap();
        assert_eq!(cc.kind, LiveMidiKind::ControlChange);
        assert_eq!(cc.controller(), 7);
        assert_eq!(cc.value(), 90);

        let bend = parse_midi(&[0xE0, 0x00, 0x40]).unwrap();
        assert_eq!(bend.kind, LiveMidiKind::PitchBend);
        assert_eq!(bend.bend(), 0);
    }

    #[test]
    fn short_and_system_messages_are_ignored() {
        assert_eq!(parse_midi(&[]), None);
        assert_eq!(parse_midi(&[0xF8]), None);
        assert_eq!(parse_midi(&[0x90, 60]), None);
        assert_eq!(parse_midi(&[0x40, 1, 2]), None);
    }

    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    #[test]
    fn virtual_ports_are_refused_on_this_platform() {
        let (sender, _receiver) = crossbeam_channel::bounded(1);
        let error = match MidiInputDevice::open_virtual("RustDAW test", sender) {
            Err(error) => error,
            Ok(_) => panic!("a Windows virtual input was accepted"),
        };
        assert!(
            error.to_string().contains("not supported on this platform"),
            "unexpected error: {error}"
        );
    }
}
