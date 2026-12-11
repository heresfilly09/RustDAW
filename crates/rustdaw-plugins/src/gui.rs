//! Plugin editor windows.
//!
//! Every format has an editor subclass of `TBaseAudioPluginEditor` (88 B,
//! 14 slots, unit `AudioPlug`): `TVST3Editor` (136 B), `TCLAPPluginEditor`
//! (128 B), `TVSTPluginEditor` (104 B) and `TGenericPluginEditor` (104 B). The
//! window itself is a `TWPControl` panel: `TVST3Panel` and `TCLAPPanel` are
//! 1432 B with 82 slots.
//!
//! VST3 exposes the editor through `IPlugView` (15 slots). The host asks
//! `isPlatformTypeSupported` for `HWND` on Windows, calls `attached` with the
//! parent handle, reads `getSize`, sends `onSize` on a resize, sets an
//! `IPlugFrame` (`TVST3EditorFrame`, 32 B, 4 slots) and finally calls
//! `removed`. `TVST3AttributeList` (32 B, 11 slots) carries the attributes of
//! the view.
//!
//! The editor subclasses override the first slots. `TVST3Editor` replaces
//! slots 0-4, 6, 7, 9, 10 and 13; `TCLAPPluginEditor` replaces 0-13 except the
//! inherited rest. The 14-slot shape is shared, so the host drives the window
//! the same way for every format.
//!
//! See `07-plugin-host.md` section 7.

use crate::PluginError;

/// Window platform type that VST3 checks before it creates a view.
pub const PLATFORM_WINDOW: &str = "HWND";

/// Largest editor side in pixels.
pub const MAX_SIDE: u32 = 8_192;

/// Smallest editor side in pixels.
pub const MIN_SIDE: u32 = 1;

/// A plugin editor size in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EditorSize {
    /// Width.
    pub width: u32,
    /// Height.
    pub height: u32,
}

impl EditorSize {
    /// Build a size inside the host limits.
    pub fn new(width: u32, height: u32) -> Result<Self, PluginError> {
        if !(MIN_SIDE..=MAX_SIDE).contains(&width) || !(MIN_SIDE..=MAX_SIDE).contains(&height) {
            return Err(PluginError::Editor(format!("size {width}x{height}")));
        }
        Ok(Self { width, height })
    }
}

/// Editor attachment state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditorState {
    /// No window.
    Closed,
    /// Attached to a parent window.
    Attached,
    /// Attached and focused.
    Focused,
}

/// Host callbacks for one editor.
pub trait EditorHost {
    /// The view opened with this size.
    fn editor_opened(&mut self, size: EditorSize);
    /// The view changed size.
    fn editor_resized(&mut self, size: EditorSize);
    /// The view lost or gained focus.
    fn editor_focus(&mut self, focused: bool);
    /// The view closed.
    fn editor_closed(&mut self);
}

/// One plugin editor window.
#[derive(Clone, Debug)]
pub struct PluginEditor {
    plugin: String,
    state: EditorState,
    size: EditorSize,
    resizable: bool,
    scale: f32,
    parent: Option<u64>,
}

impl PluginEditor {
    /// Build a closed editor with a fixed size.
    pub fn new(plugin: impl Into<String>, size: EditorSize) -> Self {
        Self {
            plugin: plugin.into(),
            state: EditorState::Closed,
            size,
            resizable: false,
            scale: 1.0,
            parent: None,
        }
    }

    /// Plugin name.
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// Current state.
    pub const fn state(&self) -> EditorState {
        self.state
    }

    /// Current size.
    pub const fn size(&self) -> EditorSize {
        self.size
    }

    /// True when the plugin allows a resize.
    pub const fn is_resizable(&self) -> bool {
        self.resizable
    }

    /// Allow or refuse a resize.
    pub fn set_resizable(&mut self, resizable: bool) {
        self.resizable = resizable;
    }

    /// Current content scale.
    pub const fn scale(&self) -> f32 {
        self.scale
    }

    /// Window platform string for `isPlatformTypeSupported`.
    pub const fn platform_type() -> &'static str {
        PLATFORM_WINDOW
    }

    /// Attach the view to a parent window handle.
    pub fn attach(&mut self, host: &mut dyn EditorHost, parent: u64) -> Result<(), PluginError> {
        if self.state != EditorState::Closed {
            return Err(PluginError::Editor("editor is already open".into()));
        }
        if parent == 0 {
            return Err(PluginError::Editor("parent handle is zero".into()));
        }
        self.state = EditorState::Attached;
        self.parent = Some(parent);
        host.editor_opened(self.size);
        Ok(())
    }

    /// Remove the view from its parent.
    pub fn detach(&mut self, host: &mut dyn EditorHost) -> Result<(), PluginError> {
        if self.state == EditorState::Closed {
            return Err(PluginError::Editor("editor is closed".into()));
        }
        self.state = EditorState::Closed;
        self.parent = None;
        host.editor_closed();
        Ok(())
    }

    /// Give or take focus.
    pub fn focus(&mut self, host: &mut dyn EditorHost, focused: bool) -> Result<(), PluginError> {
        if self.state == EditorState::Closed {
            return Err(PluginError::Editor("editor is closed".into()));
        }
        self.state = if focused {
            EditorState::Focused
        } else {
            EditorState::Attached
        };
        host.editor_focus(focused);
        Ok(())
    }

    /// Resize an open, resizable view.
    pub fn resize(
        &mut self,
        host: &mut dyn EditorHost,
        size: EditorSize,
    ) -> Result<(), PluginError> {
        if self.state == EditorState::Closed {
            return Err(PluginError::Editor("editor is closed".into()));
        }
        if !self.resizable {
            return Err(PluginError::Editor("editor is fixed".into()));
        }
        self.size = size;
        host.editor_resized(size);
        Ok(())
    }

    /// Apply a new content scale and return the new size.
    pub fn content_scale_changed(&mut self, scale: f32) -> Result<EditorSize, PluginError> {
        if !(0.5..=4.0).contains(&scale) || !scale.is_finite() {
            return Err(PluginError::Editor(format!("scale {scale}")));
        }
        let width =
            (f64::from(self.size.width) * f64::from(scale) / f64::from(self.scale)).round() as u32;
        let height =
            (f64::from(self.size.height) * f64::from(scale) / f64::from(self.scale)).round() as u32;
        let size = EditorSize::new(width, height)?;
        self.scale = scale;
        self.size = size;
        Ok(size)
    }

    /// Parent window handle while attached.
    pub const fn parent(&self) -> Option<u64> {
        self.parent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct RecordingHost {
        opened: Vec<EditorSize>,
        resized: Vec<EditorSize>,
        focus: Vec<bool>,
        closed: usize,
    }

    impl EditorHost for RecordingHost {
        fn editor_opened(&mut self, size: EditorSize) {
            self.opened.push(size);
        }

        fn editor_resized(&mut self, size: EditorSize) {
            self.resized.push(size);
        }

        fn editor_focus(&mut self, focused: bool) {
            self.focus.push(focused);
        }

        fn editor_closed(&mut self) {
            self.closed += 1;
        }
    }

    fn editor() -> PluginEditor {
        PluginEditor::new("com.acme.synth", EditorSize::new(640, 480).unwrap())
    }

    #[test]
    fn editor_opens_and_closes() {
        let mut host = RecordingHost::default();
        let mut editor = editor();
        assert_eq!(editor.state(), EditorState::Closed);
        assert_eq!(PluginEditor::platform_type(), "HWND");
        editor.attach(&mut host, 7).unwrap();
        assert_eq!(editor.state(), EditorState::Attached);
        assert_eq!(editor.parent(), Some(7));
        assert_eq!(host.opened, vec![EditorSize::new(640, 480).unwrap()]);
        editor.detach(&mut host).unwrap();
        assert_eq!(editor.state(), EditorState::Closed);
        assert_eq!(editor.parent(), None);
        assert_eq!(host.closed, 1);
        assert!(editor.detach(&mut host).is_err());
    }

    #[test]
    fn attach_refuses_a_second_open_and_a_zero_handle() {
        let mut host = RecordingHost::default();
        let mut editor = editor();
        assert!(editor.attach(&mut host, 0).is_err());
        editor.attach(&mut host, 1).unwrap();
        assert!(editor.attach(&mut host, 2).is_err());
    }

    #[test]
    fn resize_needs_an_open_resizable_view() {
        let mut host = RecordingHost::default();
        let mut editor = editor();
        let bigger = EditorSize::new(800, 600).unwrap();
        assert!(editor.resize(&mut host, bigger).is_err());
        editor.attach(&mut host, 1).unwrap();
        assert!(editor.resize(&mut host, bigger).is_err());
        editor.set_resizable(true);
        editor.resize(&mut host, bigger).unwrap();
        assert_eq!(editor.size(), bigger);
        assert_eq!(host.resized, vec![bigger]);
    }

    #[test]
    fn focus_needs_an_open_view() {
        let mut host = RecordingHost::default();
        let mut editor = editor();
        assert!(editor.focus(&mut host, true).is_err());
        editor.attach(&mut host, 1).unwrap();
        editor.focus(&mut host, true).unwrap();
        assert_eq!(editor.state(), EditorState::Focused);
        editor.focus(&mut host, false).unwrap();
        assert_eq!(editor.state(), EditorState::Attached);
        assert_eq!(host.focus, vec![true, false]);
    }

    #[test]
    fn content_scale_resizes_and_is_checked() {
        let mut editor = editor();
        let doubled = editor.content_scale_changed(2.0).unwrap();
        assert_eq!(doubled, EditorSize::new(1280, 960).unwrap());
        assert_eq!(editor.scale(), 2.0);
        let back = editor.content_scale_changed(1.0).unwrap();
        assert_eq!(back, EditorSize::new(640, 480).unwrap());
        assert!(editor.content_scale_changed(0.1).is_err());
        assert!(editor.content_scale_changed(f32::NAN).is_err());
    }

    #[test]
    fn size_rejects_values_outside_the_limits() {
        assert!(EditorSize::new(0, 100).is_err());
        assert!(EditorSize::new(100, MAX_SIDE + 1).is_err());
        assert_eq!(EditorSize::new(1, 1).unwrap().width, 1);
    }
}
