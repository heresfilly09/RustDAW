# Playlist & Arrangement — track lanes, clips, automation, markers, modes

Scope: the Playlist / Arrangement components in the RustDAW plan. The evidence
is from `reference-engine.dll` (MD5
`60a4e5191250b2f4dbaf33c1bc11ca7b`, preferred base 0x400000). RVAs below are
evidence labels. The Rust crate is `crates/rustdaw-playlist`.

| Layer | Reference evidence | Rust module | Confidence |
|-------|--------------------|-------------|------------|
| Playlist track lanes | `TPLArrangement` 138400 B / 0 slots, class ref 0xEDF428, unit `NewPlayList`; `TPLTrackInfo` 276 B, `TPLTrackInfo_LiveCache` 8 B, `TPLTrackInfoArray`; `TPLTrackControls` 56 B / 0 | `track.rs`, `playlist.rs` | class and record sizes confirmed; field offsets open; controls candidate |
| Clip arrangement and editing | `TPLClipPropForm` 2400 B / 115 slots, class ref 0xA28D88; `TPLMergeArrangementForm` 2016 B / 110, class ref 0x9FA1D8; clip action strings | `clip.rs`, `playlist.rs` | form fields confirmed; clip record layout open; edit policy candidate |
| Automation clips | `TPLMEnvEditor` 240 B / 0, class ref 0x9D5408; `TAutomationControlPoint` 24 B; `TAutomationControlPoints` 24 B; `TCreateAutoClipInfo` 20 B; undo classes | `automation.rs` | point size and commands confirmed; field map and curve math candidate |
| Time markers and regions | `TUndoEvent_PLMarker` 48 B / 3, class ref 0xC0E5B0; `TAddMarkerSettingsForm` 2000 B / 110, class ref 0xD56BD8; marker/region commands | `marker.rs`, `playlist.rs` | undo class and form fields confirmed; record layout open |
| Song mode vs pattern mode | `Toolbar: Song mode`, `Toolbar: Playback mode`, `SONG` and tutorial strings | `mode.rs`, `playlist.rs` | UX rule confirmed by strings; mode state machine candidate |

## 1. Playlist track lanes

`TPLArrangement` is one 138400-byte object with **no virtual slots**. Its class
ref is 0xEDF428 in unit `NewPlayList`; the type info is 0xEDF4C0. This is the
playlist aggregate, not a form.

The track array is described by separate extended RTTI records:

| Record | Type-info RVA | Size | Role |
|--------|---------------|------|------|
| `TPLTrackInfo` | 0xC0446A | 0x114 = 276 B | One track lane |
| `TPLTrackInfo_LiveCache` | 0xC0454A | 0x8 | Per-track live state |
| `TPLTrackInfoArray` | 0xC04592 | dynamic array | Track array |

The name `TPLTrackInfoArray` and the type-info link to `TPLTrackInfo` confirm
the array shape. The 276-byte record is large enough for name, color, height,
mute, solo, lock, arm and several cached pointers; the exact offsets are **open**
because `TPLTrackInfo` has no published fields.

`TPLTrackControls` (class ref 0xC043B0, 56 B, no slots, unit
`PlaylistTracks`) is the track-header control object. It has no RTTI fields, so
its members are **candidate**.

The strings and actions that pin the feature set:

| RVA | Text | Meaning |
|-----|------|---------|
| 0x98A72C | `Toolbar: Show Playlist` | The playlist has a dedicated toolbar |
| 0x98BF3C | `Your beat is now in Pattern 1. Drag that into the Playlist on Track 1's header.` | Pattern clips are dropped on a track header |
| 0x82910C | `DeletePLTrack` | Delete playlist track |
| 0x829364 | `ClonePLTracks` | Clone selected playlist tracks |
| 0x9C35C8 | `There aren't enough empty playlist tracks available.` | Tracks are allocated from empty slots |

The Rust model gives each track a stable id, name, color, mute, solo, lock,
arm, height, collapse and automation flag. `Playlist::add_track` uses the
lowest free id, which follows the empty-slot rule. `remove_track` removes the
track's clips and automation clips. These control semantics are a model; the
reference field offsets are not read.

The ordered track vector is the lane list. A track is audible when it is not
muted and, if any track is soloed, when it is soloed. This is also a model rule;
the reference names the controls, not their exact evaluation order.

See `crates/rustdaw-playlist/src/track.rs` and the track tests in
`playlist.rs`.
