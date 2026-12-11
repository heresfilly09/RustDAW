# Audio editor, UI framework and shortcuts

Scope: subsystems 15, 16 and 17. The UI is excluded from the Rust
implementation by the current task; this note records the reference surface.

## 1. Evidence

| Class | Unit | Size | Slots | Parent |
|-------|------|------|-------|--------|
| `TCustomWAVScope` | `WAVScope` | 992 | 63 | `TQuickGraphicControl` |
| `THQWAVScope` | `WAVScope` | 1,136 | 63 | `TCustomWAVScope` |
| `TWAVVolumeter` | `WAVScope` | 1,056 | 59 | `TQuickGraphicControl` |
| `TThemeEditorForm` | `ThemeEditor` | 6,648 | 110 | `TFLBaseVectorForm` |
| `TThemePaintInfo` | `ThemeSupport` | 112 | 0 | `TObject` |
| `TShortcutsModule` | `gui.ShortcutsModule` | 3,384 | 20 | `TDataModule` |
| `TCustomShortcut` | `CustomShortcuts` | — | — | string/RTTI only |
| `TMainForm` | `TechUnit` | 13,632 | 110 | `TForm` |
| `TRenderForm` | `gui.RenderWindow` | 3,840 | 110 | `TFLBaseVectorForm` |

Strings: `Spectrum` (23 hits), `Oscilloscope` (6), `Vocoder` (3), `WAVEditor`,
`grapheditor`, `grapheditorform`, `shortcut` (471), `theme` (113), `skin` (1),
`undo` (191), `forms.<form>.<control>` paths, `gui.Theme`, `ThemePage`,
`ThemeTree`, `forms.themeeditorform.newcaption`.

## 2. Reading

The editor is a set of scope widgets: a 992-byte base WAV scope, a 1,136-byte
high-quality scope and a 1,056-byte volume meter. Spectrum and oscilloscope
modes are strings in the same surface. `WAVEditor` and `grapheditor` are the
sample editor and graph editor forms. The DSP classes `DSP_SpectralPrint`,
`DSP_FFT`, `DSP_BeatDetection` and `DSP_TempoDetection*` supply the analysis,
but their bodies are not read.

The UI is VCL plus OpenGL (`wgl*` imports). The class map has 25 `Renderer`
classes (shader, material, texture, mesh, text, tiles, beams) and a separate
`gui.*` form family. `TMainForm` is 13,632 bytes with 110 slots. The theme
editor is 6,648 bytes; themes are XML-backed (`TThemeBitmapData`, `TXMLNodeEx`).

Commands follow `ShortcutsModule.EE<Name>Action`: 171 distinct strings.
`TShortcutsModule` is a 3,384-byte data module with 20 slots. `TCustomShortcut`
and `TCustomShortcutListener` are the binding and listener types. Undo is a
separate 51-class `Undo2` unit; `TUndoEvent_MixerStates` is one mixer event.

## 3. Limits

1. The editor DSP and the scope drawing bodies are not read.
2. The 78 form names and published control paths are a UI map, not a layout
   capture; no screen coordinates or sizes are claimed.
3. Shortcut binding resolution (key, modifier, context) is not read; only the
   action names are.
4. The UI is out of scope for the Rust implementation, so none of this is
   transliterated.

## 4. Rust mapping

No UI crate is built. The engine exposes view models for the piano roll and
the step grid, and the mixer exposes strip, send, matrix, master and meter
types for a future UI. The scope and editor DSP are not implemented.

## 5. Reproduce

```bash
py -3 tools/rtti_map.py reference/reference-engine.dll --unit WAVScope
py -3 tools/rtti_map.py reference/reference-engine.dll --class TShortcutsModule
grep -nE "Spectrum|Oscilloscope|shortcut|theme|grapheditor" docs/re-notes/dumps/engine.triage.txt
```
