//! Note events for the engine block path.
//!
//! The engine schedules audio control events at absolute samples. A sequencer
//! also produces note events, which an instrument sink turns into voices. This
//! module keeps that event shape and the sink boundary.
//!
//! `Engine::schedule_note` places one event in the note queue. During
//! `render_block_into`, the engine drains the note queue for the block and
//! calls the sink and the optional instrument with the block offset. Both run
//! on the render thread, so neither must allocate or lock. `SineInstrument`
//! is the built-in instrument; see `instrument.rs`.

/// Note-on or note-off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteEventKind {
    /// The note starts.
    On,
    /// The note ends.
    Off,
}

/// One note event at an absolute sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NoteEvent {
    /// On or off.
    pub kind: NoteEventKind,
    /// Musical position in ticks, when the producer knows it.
    pub tick: i64,
    /// Track index.
    pub track: u32,
    /// Source pattern id.
    pub pattern: u32,
    /// MIDI key 0..=127.
    pub key: u8,
    /// Attack velocity. It is zero on an off event.
    pub velocity: u8,
    /// Pan -64..=64.
    pub pan: i8,
    /// Pitch offset in cents.
    pub pitch: f32,
    /// Slide flag.
    pub slide: bool,
    /// Portamento flag.
    pub porta: bool,
    /// Pairs the on and the off of one note.
    pub note_id: u64,
}

impl NoteEvent {
    /// True for a note-on.
    pub const fn is_on(&self) -> bool {
        matches!(self.kind, NoteEventKind::On)
    }
}

/// Receives note events on the render thread.
///
/// `offset` is the frame offset inside the current block. The engine calls the
/// sink before it renders the lanes, so a sink may start a voice for the block.
pub trait NoteSink: Send {
    /// Handle one event.
    fn handle(&mut self, event: &NoteEvent, offset: usize);
}

/// A sink that drops every event.
pub(crate) struct NullNoteSink;

impl NoteSink for NullNoteSink {
    fn handle(&mut self, _event: &NoteEvent, _offset: usize) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_is_reported() {
        let mut event = NoteEvent {
            kind: NoteEventKind::On,
            tick: 0,
            track: 0,
            pattern: 1,
            key: 60,
            velocity: 100,
            pan: 0,
            pitch: 0.0,
            slide: false,
            porta: false,
            note_id: 1,
        };
        assert!(event.is_on());
        event.kind = NoteEventKind::Off;
        assert!(!event.is_on());
    }
}
