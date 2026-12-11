//! Plugin state and the state container.
//!
//! A VST3 plugin saves through `IComponent::getState` and loads through
//! `setState`, both with an `IBStream` (7 slots: 3 `FUnknown` plus read, write,
//! seek and tell). The reference implements the stream in `TVST3BStream`
//! (32 B, unit `Plugin.Formats.VST3`).
//!
//! Its `read` body at 0x761CE0 is short: it loads the inner object from
//! `[rcx + 8]`, calls its vtable slot at `+0x30` (the seventh entry), writes the
//! returned byte count to the out pointer in `r9`, and returns 0
//! (`kResultOk`). The stream therefore wraps a second stream and forwards the
//! call.
//!
//! Other state classes: `TExtractedPluginState` (64 B, unit `VSTPlug`) holds a
//! VST2 chunk, `TVSTPresetFile` (2616 B) and `TBStream` (56 B, 7 slots) read a
//! preset file, and `TPluginPresetInfo` (64 B) and `TPluginPresetList` (88 B)
//! list presets. See `07-plugin-host.md` section 5.

use crate::scan::PluginKind;
use crate::PluginError;

/// Start, current position or end of a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeekMode {
    /// From the first byte.
    Start,
    /// From the current position.
    Current,
    /// From the end.
    End,
}

/// A resizable byte stream that models `IBStream`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ByteStream {
    data: Vec<u8>,
    position: usize,
}

impl ByteStream {
    /// An empty stream.
    pub const fn new() -> Self {
        Self {
            data: Vec::new(),
            position: 0,
        }
    }

    /// An empty stream with room for `capacity` bytes.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            data: Vec::with_capacity(capacity),
            position: 0,
        }
    }

    /// A stream over existing bytes, at position zero.
    pub fn from_bytes(data: Vec<u8>) -> Self {
        Self { data, position: 0 }
    }

    /// Length in bytes.
    pub fn len(&self) -> usize {
        self.data.len()
    }

    /// True when the stream has no byte.
    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Current position.
    pub const fn tell(&self) -> usize {
        self.position
    }

    /// The bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.data
    }

    /// Write at the position. A gap is filled with zeros.
    pub fn write(&mut self, bytes: &[u8]) -> usize {
        if self.position > self.data.len() {
            self.data.resize(self.position, 0);
        }
        let end = self.position + bytes.len();
        if end > self.data.len() {
            self.data.resize(end, 0);
        }
        self.data[self.position..end].copy_from_slice(bytes);
        self.position = end;
        bytes.len()
    }

    /// Read into `out` and return the byte count. A short read at the end is
    /// allowed; a read at the end returns zero.
    pub fn read(&mut self, out: &mut [u8]) -> usize {
        let available = self.data.len().saturating_sub(self.position);
        let count = available.min(out.len());
        if count == 0 {
            return 0;
        }
        out[..count].copy_from_slice(&self.data[self.position..self.position + count]);
        self.position += count;
        count
    }

    /// Move the position. It may pass the end, so a later write leaves zeros.
    pub fn seek(&mut self, mode: SeekMode, offset: i64) -> Result<usize, PluginError> {
        let base = match mode {
            SeekMode::Start => 0,
            SeekMode::Current => self.position,
            SeekMode::End => self.data.len(),
        } as i64;
        let target = base
            .checked_add(offset)
            .filter(|target| *target >= 0)
            .ok_or_else(|| PluginError::BadState("seek before the start".into()))?;
        self.position = target as usize;
        Ok(self.position)
    }
}

/// One plugin's opaque state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginState {
    /// Format of the plugin that wrote the bytes.
    pub kind: PluginKind,
    /// Opaque chunk.
    pub bytes: Vec<u8>,
}

impl PluginState {
    /// Build a state chunk.
    pub fn new(kind: PluginKind, bytes: Vec<u8>) -> Self {
        Self { kind, bytes }
    }

    /// Chunk length.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// True when the chunk is empty.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }
}

/// One named plugin state in a container.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateEntry {
    /// Plugin id or stable name.
    pub plugin: String,
    /// Saved chunk.
    pub state: PluginState,
}

impl StateEntry {
    /// Build an entry.
    pub fn new(plugin: impl Into<String>, state: PluginState) -> Self {
        Self {
            plugin: plugin.into(),
            state,
        }
    }
}

/// A versioned container of plugin states, as one project chunk.
///
/// Layout: `RDPS`, a `u16` version, a `u32` entry count, then per entry a
/// `u16` name length, the name, a `u8` kind code, a `u32` data length, the data
/// and a `u32` FNV-1a checksum over the name, kind and data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateContainer {
    entries: Vec<StateEntry>,
    limit: usize,
}

impl StateContainer {
    /// Container magic.
    pub const MAGIC: [u8; 4] = *b"RDPS";
    /// Container version.
    pub const VERSION: u16 = 1;
    /// Default size limit for one chunk: 1 MiB.
    pub const DEFAULT_LIMIT: usize = 1 << 20;

    /// An empty container with the default limit.
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
            limit: Self::DEFAULT_LIMIT,
        }
    }

    /// An empty container with a size limit per chunk.
    pub const fn with_limit(limit: usize) -> Self {
        Self {
            entries: Vec::new(),
            limit,
        }
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// True when no entry is stored.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Size limit for one chunk.
    pub const fn limit(&self) -> usize {
        self.limit
    }

    /// Store one entry. A second entry with the same plugin name replaces the
    /// first and keeps its position.
    pub fn add(&mut self, entry: StateEntry) -> Result<(), PluginError> {
        if entry.plugin.trim().is_empty() {
            return Err(PluginError::BadState("empty entry name".into()));
        }
        if entry.plugin.len() > u16::MAX as usize {
            return Err(PluginError::BadState("entry name is too long".into()));
        }
        if entry.state.bytes.len() > self.limit {
            return Err(PluginError::StateTooLarge {
                bytes: entry.state.bytes.len(),
                limit: self.limit,
            });
        }
        if let Some(index) = self
            .entries
            .iter()
            .position(|known| known.plugin == entry.plugin)
        {
            self.entries[index] = entry;
        } else {
            self.entries.push(entry);
        }
        Ok(())
    }

    /// Remove one entry.
    pub fn remove(&mut self, plugin: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.plugin != plugin);
        self.entries.len() != before
    }

    /// One entry by plugin name.
    pub fn get(&self, plugin: &str) -> Option<&PluginState> {
        self.entries
            .iter()
            .find(|entry| entry.plugin == plugin)
            .map(|entry| &entry.state)
    }

    /// The entries in insertion order.
    pub fn entries(&self) -> &[StateEntry] {
        &self.entries
    }

    /// Encode the container.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32 + self.entries.len() * 32);
        out.extend_from_slice(&Self::MAGIC);
        out.extend_from_slice(&Self::VERSION.to_le_bytes());
        out.extend_from_slice(&(self.entries.len() as u32).to_le_bytes());
        for entry in &self.entries {
            out.extend_from_slice(&(entry.plugin.len() as u16).to_le_bytes());
            out.extend_from_slice(entry.plugin.as_bytes());
            out.push(kind_code(entry.state.kind));
            out.extend_from_slice(&(entry.state.bytes.len() as u32).to_le_bytes());
            out.extend_from_slice(&entry.state.bytes);
            out.extend_from_slice(&checksum(entry).to_le_bytes());
        }
        out
    }

    /// Decode a container with the default limit.
    pub fn decode(bytes: &[u8]) -> Result<Self, PluginError> {
        Self::decode_with_limit(bytes, Self::DEFAULT_LIMIT)
    }

    /// Decode a container with a size limit for each chunk.
    pub fn decode_with_limit(bytes: &[u8], limit: usize) -> Result<Self, PluginError> {
        let mut cursor = Cursor::new(bytes);
        if cursor.take(4) != Some(Self::MAGIC.as_slice()) {
            return Err(PluginError::BadState("bad magic".into()));
        }
        let version = cursor.u16().ok_or_else(short)?;
        if version != Self::VERSION {
            return Err(PluginError::BadState(format!("version {version}")));
        }
        let count = cursor.u32().ok_or_else(short)? as usize;
        if count > 1024 {
            return Err(PluginError::BadState("entry count is too large".into()));
        }
        let mut container = Self::with_limit(limit);
        for _ in 0..count {
            let name_length = cursor.u16().ok_or_else(short)? as usize;
            let name = cursor.take(name_length).ok_or_else(short)?;
            let name = core::str::from_utf8(name)
                .map_err(|_| PluginError::BadState("entry name is not UTF-8".into()))?
                .to_string();
            let kind = kind_from(cursor.u8().ok_or_else(short)?)
                .ok_or_else(|| PluginError::BadState("unknown kind".into()))?;
            let data_length = cursor.u32().ok_or_else(short)? as usize;
            let data = cursor.take(data_length).ok_or_else(short)?.to_vec();
            let stored = cursor.u32().ok_or_else(short)?;
            let entry = StateEntry::new(name, PluginState::new(kind, data));
            if checksum(&entry) != stored {
                return Err(PluginError::BadState("checksum mismatch".into()));
            }
            if entry.state.bytes.len() > container.limit {
                return Err(PluginError::StateTooLarge {
                    bytes: entry.state.bytes.len(),
                    limit: container.limit,
                });
            }
            container.add(entry)?;
        }
        if !cursor.is_empty() {
            return Err(PluginError::BadState("trailing bytes".into()));
        }
        Ok(container)
    }
}

impl Default for StateContainer {
    fn default() -> Self {
        Self::new()
    }
}

fn short() -> PluginError {
    PluginError::BadState("truncated state".into())
}

fn kind_code(kind: PluginKind) -> u8 {
    match kind {
        PluginKind::Vst2 => 0,
        PluginKind::Vst3 => 1,
        PluginKind::Clap => 2,
        PluginKind::Generic => 3,
    }
}

fn kind_from(code: u8) -> Option<PluginKind> {
    match code {
        0 => Some(PluginKind::Vst2),
        1 => Some(PluginKind::Vst3),
        2 => Some(PluginKind::Clap),
        3 => Some(PluginKind::Generic),
        _ => None,
    }
}

fn checksum(entry: &StateEntry) -> u32 {
    let mut hash = 0x811c_9dc5u32;
    for byte in entry.plugin.bytes().chain([kind_code(entry.state.kind)]) {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    for byte in &entry.state.bytes {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    hash
}

struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let end = self.position.checked_add(count)?;
        let slice = self.bytes.get(self.position..end)?;
        self.position = end;
        Some(slice)
    }

    fn u8(&mut self) -> Option<u8> {
        Some(*self.take(1)?.first()?)
    }

    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn is_empty(&self) -> bool {
        self.position == self.bytes.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, bytes: &[u8]) -> StateEntry {
        StateEntry::new(name, PluginState::new(PluginKind::Vst3, bytes.to_vec()))
    }

    #[test]
    fn stream_reads_writes_and_seeks() {
        let mut stream = ByteStream::new();
        assert_eq!(stream.write(&[1, 2, 3, 4]), 4);
        assert_eq!(stream.tell(), 4);
        stream.seek(SeekMode::Start, 0).unwrap();
        let mut out = [0u8; 2];
        assert_eq!(stream.read(&mut out), 2);
        assert_eq!(out, [1, 2]);
        assert_eq!(stream.seek(SeekMode::End, -1).unwrap(), 3);
        assert_eq!(stream.read(&mut out), 1);
        assert_eq!(out, [4, 2]);
        assert_eq!(stream.read(&mut out), 0);
    }

    #[test]
    fn stream_seek_past_the_end_leaves_zeros() {
        let mut stream = ByteStream::new();
        stream.seek(SeekMode::Start, 4).unwrap();
        stream.write(&[9]);
        assert_eq!(stream.bytes(), &[0, 0, 0, 0, 9]);
        assert!(stream.seek(SeekMode::Current, -8).is_err());
    }

    #[test]
    fn container_round_trips() {
        let mut container = StateContainer::new();
        container.add(entry("com.acme.synth", &[1, 2, 3])).unwrap();
        container
            .add(StateEntry::new(
                "com.acme.echo",
                PluginState::new(PluginKind::Clap, vec![4, 5]),
            ))
            .unwrap();
        let bytes = container.encode();
        let decoded = StateContainer::decode(&bytes).unwrap();
        assert_eq!(decoded, container);
        assert_eq!(decoded.get("com.acme.echo").unwrap().bytes, vec![4, 5]);
        assert_eq!(decoded.get("com.acme.echo").unwrap().kind, PluginKind::Clap);
    }

    #[test]
    fn container_replaces_one_plugin() {
        let mut container = StateContainer::new();
        container.add(entry("a", &[1])).unwrap();
        container.add(entry("b", &[2])).unwrap();
        container.add(entry("a", &[3])).unwrap();
        assert_eq!(container.len(), 2);
        assert_eq!(container.get("a").unwrap().bytes, vec![3]);
        assert_eq!(container.entries()[0].plugin, "a");
    }

    #[test]
    fn container_checks_the_limit() {
        let mut container = StateContainer::with_limit(2);
        assert_eq!(
            container.add(entry("a", &[1, 2, 3])),
            Err(PluginError::StateTooLarge { bytes: 3, limit: 2 })
        );
        assert!(container.add(entry("", &[1])).is_err());
    }

    #[test]
    fn container_round_trips_with_a_custom_limit() {
        let mut container = StateContainer::with_limit(4_096);
        container.add(entry("a", &[7; 3_000])).unwrap();
        let decoded = StateContainer::decode_with_limit(&container.encode(), 4_096).unwrap();
        assert_eq!(decoded, container);
        assert_eq!(decoded.limit(), 4_096);
        assert!(matches!(
            StateContainer::decode_with_limit(&container.encode(), 1_024),
            Err(PluginError::StateTooLarge { .. })
        ));
    }

    #[test]
    fn decode_rejects_bad_magic_and_version() {
        let mut container = StateContainer::new();
        container.add(entry("a", &[1])).unwrap();
        let mut bytes = container.encode();
        bytes[0] = b'X';
        assert!(matches!(
            StateContainer::decode(&bytes),
            Err(PluginError::BadState(_))
        ));
        let mut bytes = container.encode();
        bytes[4] = 9;
        assert!(matches!(
            StateContainer::decode(&bytes),
            Err(PluginError::BadState(_))
        ));
    }

    #[test]
    fn decode_rejects_truncation_and_bad_checksum() {
        let mut container = StateContainer::new();
        container.add(entry("a", &[1, 2, 3])).unwrap();
        let bytes = container.encode();
        assert!(matches!(
            StateContainer::decode(&bytes[..bytes.len() - 2]),
            Err(PluginError::BadState(_))
        ));
        let mut flipped = bytes.clone();
        let last = flipped.len() - 1;
        flipped[last] ^= 0xFF;
        assert!(matches!(
            StateContainer::decode(&flipped),
            Err(PluginError::BadState(_))
        ));
    }

    #[test]
    fn decode_rejects_trailing_bytes() {
        let mut container = StateContainer::new();
        container.add(entry("a", &[1])).unwrap();
        let mut bytes = container.encode();
        bytes.push(0);
        assert!(matches!(
            StateContainer::decode(&bytes),
            Err(PluginError::BadState(_))
        ));
    }
}
