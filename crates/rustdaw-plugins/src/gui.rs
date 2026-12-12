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

use crate::vst3::Vst3ParamInfo;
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

/// One row in the host's generic parameter editor.
#[derive(Clone, Debug, PartialEq)]
pub struct GenericParameter {
    /// VST3 parameter id.
    pub id: u32,
    /// Display name.
    pub name: String,
    /// Unit string.
    pub units: String,
    /// Normalized value, 0..=1.
    pub value: f64,
    /// Discrete steps; zero is continuous.
    pub steps: i32,
}

impl GenericParameter {
    fn from_vst3(info: &Vst3ParamInfo) -> Self {
        Self {
            id: info.id,
            name: info.name.clone(),
            units: info.units.clone(),
            value: info.value.clamp(0.0, 1.0),
            steps: info.steps,
        }
    }
}

/// The host's generic editor state. It does not create a vendor `IPlugView`;
/// it draws one row per VST3 parameter and returns normalized changes to the
/// caller, who applies them to the live controller.
#[derive(Clone, Debug, PartialEq)]
pub struct GenericEditor {
    plugin: String,
    parameters: Vec<GenericParameter>,
    pending: Vec<(u32, f64)>,
}

impl GenericEditor {
    /// Build the editor from the live parameter list.
    pub fn new(plugin: impl Into<String>, parameters: &[Vst3ParamInfo]) -> Self {
        Self {
            plugin: plugin.into(),
            parameters: parameters.iter().map(GenericParameter::from_vst3).collect(),
            pending: Vec::new(),
        }
    }

    /// Plugin display name.
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    /// One row per parameter.
    pub fn parameters(&self) -> &[GenericParameter] {
        &self.parameters
    }

    /// Number of parameters.
    pub fn len(&self) -> usize {
        self.parameters.len()
    }

    /// True when the plugin has no parameter.
    pub fn is_empty(&self) -> bool {
        self.parameters.is_empty()
    }

    /// Set one normalized value. A discrete parameter is rounded to its step.
    /// The change is queued for `apply_pending`.
    pub fn set_value(&mut self, index: usize, value: f64) -> Result<(), PluginError> {
        if !value.is_finite() {
            return Err(PluginError::InvalidValue);
        }
        let parameter = self
            .parameters
            .get_mut(index)
            .ok_or(PluginError::InvalidParam { id: index as u32 })?;
        let mut value = value.clamp(0.0, 1.0);
        if parameter.steps > 0 {
            value = (value * f64::from(parameter.steps)).round() / f64::from(parameter.steps);
        }
        parameter.value = value;
        self.pending.push((parameter.id, value));
        Ok(())
    }

    /// Read the live controller values into the editor. Pending changes stay
    /// queued.
    pub fn refresh(&mut self, plugin: &crate::Vst3Instance) {
        for parameter in &mut self.parameters {
            if let Some(value) = plugin.parameter(parameter.id) {
                if value.is_finite() {
                    parameter.value = value.clamp(0.0, 1.0);
                }
            }
        }
    }

    /// Remove and return the queued `(id, normalized)` changes.
    pub fn drain_changes(&mut self) -> Vec<(u32, f64)> {
        std::mem::take(&mut self.pending)
    }

    /// Apply every queued change to a live instance. Returns the count.
    pub fn apply_pending(
        &mut self,
        plugin: &mut crate::Vst3Instance,
    ) -> Result<usize, PluginError> {
        let changes = self.drain_changes();
        let count = changes.len();
        for (id, value) in changes {
            plugin.set_parameter(id, value)?;
        }
        Ok(count)
    }

    /// Display text for one parameter.
    pub fn value_text(&self, index: usize) -> String {
        let Some(parameter) = self.parameters.get(index) else {
            return String::new();
        };
        if parameter.units.is_empty() {
            format!("{:.2}", parameter.value)
        } else {
            format!("{:.2} {}", parameter.value, parameter.units)
        }
    }
}

#[cfg(windows)]
mod native {
    use std::ffi::c_void;
    use std::ptr;

    use super::GenericEditor;
    use crate::PluginError;

    type Hwnd = *mut c_void;
    type Hinstance = *mut c_void;
    type Hdc = *mut c_void;
    type Hbrush = *mut c_void;
    type Hfont = *mut c_void;
    type Hgdiobj = *mut c_void;

    const WM_DESTROY: u32 = 0x0002;
    const WM_PAINT: u32 = 0x000F;
    const WM_CLOSE: u32 = 0x0010;
    const WM_ERASEBKGND: u32 = 0x0014;
    const WM_KEYDOWN: u32 = 0x0100;
    const WM_LBUTTONDOWN: u32 = 0x0201;
    const WM_LBUTTONUP: u32 = 0x0202;
    const WM_MOUSEMOVE: u32 = 0x0200;
    const WM_MOUSEWHEEL: u32 = 0x020A;
    const GWLP_USERDATA: i32 = -21;
    const SW_SHOW: i32 = 5;
    const CW_USEDEFAULT: i32 = i32::MIN;
    const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
    const ROW_HEIGHT: i32 = 34;
    const LIST_TOP: i32 = 56;
    const BAR_LEFT: i32 = 250;
    const VALUE_WIDTH: i32 = 120;
    const VK_ESCAPE: usize = 0x1B;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: Hwnd,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
        private: u32,
    }

    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct PaintStruct {
        hdc: Hdc,
        erase: i32,
        paint: Rect,
        restore: i32,
        inc_update: i32,
        reserved: [u8; 32],
    }

    #[repr(C)]
    struct WndClassW {
        style: u32,
        wnd_proc: Option<unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize>,
        class_extra: i32,
        window_extra: i32,
        instance: Hinstance,
        icon: *mut c_void,
        cursor: *mut c_void,
        background: Hbrush,
        menu_name: *const u16,
        class_name: *const u16,
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(class: *const WndClassW) -> u16;
        fn CreateWindowExW(
            ex_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: Hwnd,
            menu: *mut c_void,
            instance: Hinstance,
            param: *mut c_void,
        ) -> Hwnd;
        fn DefWindowProcW(hwnd: Hwnd, message: u32, wparam: usize, lparam: isize) -> isize;
        fn ShowWindow(hwnd: Hwnd, command: i32) -> i32;
        fn UpdateWindow(hwnd: Hwnd) -> i32;
        fn GetMessageW(message: *mut Msg, hwnd: Hwnd, min: u32, max: u32) -> i32;
        fn TranslateMessage(message: *const Msg) -> i32;
        fn DispatchMessageW(message: *const Msg) -> isize;
        fn DestroyWindow(hwnd: Hwnd) -> i32;
        fn PostQuitMessage(code: i32);
        fn PostMessageW(hwnd: Hwnd, message: u32, wparam: usize, lparam: isize) -> i32;
        fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
        fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
        fn InvalidateRect(hwnd: Hwnd, rect: *const Rect, erase: i32) -> i32;
        fn GetClientRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
        fn BeginPaint(hwnd: Hwnd, paint: *mut PaintStruct) -> Hdc;
        fn EndPaint(hwnd: Hwnd, paint: *const PaintStruct) -> i32;
        fn FillRect(hdc: Hdc, rect: *const Rect, brush: Hbrush) -> i32;
        fn DrawTextW(hdc: Hdc, text: *const u16, length: i32, rect: *mut Rect, format: u32) -> i32;
        fn SetBkMode(hdc: Hdc, mode: i32) -> i32;
        fn SetTextColor(hdc: Hdc, color: u32) -> u32;
        fn SelectObject(hdc: Hdc, object: Hgdiobj) -> Hgdiobj;
        fn DeleteObject(object: Hgdiobj) -> i32;
        fn SetCapture(hwnd: Hwnd) -> Hwnd;
        fn ReleaseCapture() -> i32;
        fn IsWindow(hwnd: Hwnd) -> i32;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn CreateSolidBrush(color: u32) -> Hbrush;
        fn CreateFontW(
            height: i32,
            width: i32,
            escapement: i32,
            orientation: i32,
            weight: i32,
            italic: u32,
            underline: u32,
            strike_out: u32,
            charset: u32,
            out_precision: u32,
            clip_precision: u32,
            quality: u32,
            pitch: u32,
            face: *const u16,
        ) -> Hfont;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> Hinstance;
        fn GetLastError() -> u32;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn color(r: u8, g: u8, b: u8) -> u32 {
        u32::from(r) | (u32::from(g) << 8) | (u32::from(b) << 16)
    }

    struct WindowState {
        editor: GenericEditor,
        plugin: Option<crate::Vst3Instance>,
        title: String,
        scroll: i32,
        drag: Option<usize>,
        open: bool,
    }

    /// A real Win32 window that draws the generic parameter rows.
    pub struct GenericEditorWindow {
        hwnd: Hwnd,
        state: Box<WindowState>,
    }

    impl GenericEditorWindow {
        /// Register the class and open the window on the calling UI thread.
        pub fn open(editor: GenericEditor) -> Result<Self, PluginError> {
            Self::open_with(editor, None)
        }

        /// Open the editor with a live instance. Parameter edits are written to
        /// the instance when the mouse is released.
        pub fn open_live(
            editor: GenericEditor,
            plugin: crate::Vst3Instance,
        ) -> Result<Self, PluginError> {
            Self::open_with(editor, Some(plugin))
        }

        fn open_with(
            editor: GenericEditor,
            plugin: Option<crate::Vst3Instance>,
        ) -> Result<Self, PluginError> {
            if editor.is_empty() {
                return Err(PluginError::Editor("plugin has no parameters".into()));
            }
            let state = Box::new(WindowState {
                title: format!("{} - RustDAW Generic Editor", editor.plugin()),
                editor,
                plugin,
                scroll: 0,
                drag: None,
                open: true,
            });
            let instance = unsafe { GetModuleHandleW(ptr::null()) };
            if instance.is_null() {
                return Err(PluginError::Editor("no module handle".into()));
            }
            let class_name = wide("RustDAWGenericEditor");
            let class = WndClassW {
                style: 0x0003,
                wnd_proc: Some(window_proc),
                class_extra: 0,
                window_extra: 0,
                instance,
                icon: ptr::null_mut(),
                cursor: ptr::null_mut(),
                background: ptr::null_mut(),
                menu_name: ptr::null(),
                class_name: class_name.as_ptr(),
            };
            let registered = unsafe { RegisterClassW(&class) };
            if registered == 0 {
                let error = unsafe { GetLastError() };
                if error != 1410 {
                    return Err(PluginError::Editor(format!(
                        "RegisterClassW failed with {error}"
                    )));
                }
            }
            let title = wide(&state.title);
            let pointer = (&*state as *const WindowState).cast_mut().cast::<c_void>();
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    title.as_ptr(),
                    WS_OVERLAPPEDWINDOW,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    760,
                    560,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    instance,
                    pointer,
                )
            };
            if hwnd.is_null() {
                return Err(PluginError::Editor(format!(
                    "CreateWindowExW failed with {}",
                    unsafe { GetLastError() }
                )));
            }
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer as isize);
                ShowWindow(hwnd, SW_SHOW);
                UpdateWindow(hwnd);
            }
            Ok(Self { hwnd, state })
        }

        /// Native window handle.
        pub fn hwnd(&self) -> u64 {
            self.hwnd as usize as u64
        }

        /// The editor state.
        pub fn editor(&self) -> &GenericEditor {
            &self.state.editor
        }

        /// The editor state, for applying queued parameter changes.
        pub fn editor_mut(&mut self) -> &mut GenericEditor {
            &mut self.state.editor
        }

        /// The live instance when the window was opened with one.
        pub fn plugin(&self) -> Option<&crate::Vst3Instance> {
            self.state.plugin.as_ref()
        }

        /// True until the window is destroyed.
        pub fn is_open(&self) -> bool {
            self.state.open
        }

        /// Ask the window to close.
        pub fn close(&self) {
            if !self.hwnd.is_null() {
                unsafe {
                    PostMessageW(self.hwnd, WM_CLOSE, 0, 0);
                }
            }
        }

        /// Run the Windows message loop until the window closes.
        pub fn run(&mut self) {
            let mut message = Msg {
                hwnd: ptr::null_mut(),
                message: 0,
                wparam: 0,
                lparam: 0,
                time: 0,
                pt: Point { x: 0, y: 0 },
                private: 0,
            };
            loop {
                let result = unsafe { GetMessageW(&mut message, ptr::null_mut(), 0, 0) };
                if result <= 0 {
                    break;
                }
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            self.state.open = false;
        }
    }

    impl Drop for GenericEditorWindow {
        fn drop(&mut self) {
            if !self.hwnd.is_null() && unsafe { IsWindow(self.hwnd) } != 0 {
                unsafe {
                    DestroyWindow(self.hwnd);
                }
            }
        }
    }

    fn text(hdc: Hdc, value: &str, mut rect: Rect, flags: u32, rgb: u32) {
        let buffer = wide(value);
        unsafe {
            SetTextColor(hdc, rgb);
            DrawTextW(hdc, buffer.as_ptr(), -1, &mut rect, flags);
        }
    }

    fn row_at(state: &WindowState, x: i32, width: i32, y: i32) -> Option<(usize, f64)> {
        if y < LIST_TOP || x < BAR_LEFT || x > width - VALUE_WIDTH {
            return None;
        }
        let index = ((y - LIST_TOP + state.scroll) / ROW_HEIGHT) as usize;
        if index >= state.editor.len() {
            return None;
        }
        let bar_width = (width - VALUE_WIDTH - BAR_LEFT).max(1);
        let value = f64::from((x - BAR_LEFT).clamp(0, bar_width)) / f64::from(bar_width);
        Some((index, value))
    }

    fn paint(hwnd: Hwnd, state: &mut WindowState) {
        let mut paint = PaintStruct {
            hdc: ptr::null_mut(),
            erase: 0,
            paint: Rect {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
            restore: 0,
            inc_update: 0,
            reserved: [0; 32],
        };
        let hdc = unsafe { BeginPaint(hwnd, &mut paint) };
        if hdc.is_null() {
            return;
        }
        let mut client = Rect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        unsafe {
            GetClientRect(hwnd, &mut client);
        }
        let width = client.right.max(1);
        let height = client.bottom.max(1);
        let background = unsafe { CreateSolidBrush(color(246, 247, 249)) };
        let header = Rect {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        unsafe {
            FillRect(hdc, &header, background);
            DeleteObject(background);
            SetBkMode(hdc, 1);
        }
        let face = wide("Segoe UI");
        let font = unsafe { CreateFontW(-16, 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 5, 0, face.as_ptr()) };
        let previous = unsafe { SelectObject(hdc, font) };
        text(
            hdc,
            &state.title,
            Rect {
                left: 16,
                top: 14,
                right: width - 16,
                bottom: 40,
            },
            0x0020,
            color(30, 34, 40),
        );
        text(
            hdc,
            "Generic host editor - drag a bar to change the parameter",
            Rect {
                left: 16,
                top: 36,
                right: width - 16,
                bottom: 54,
            },
            0x0020,
            color(95, 103, 115),
        );
        let bar_width = (width - VALUE_WIDTH - BAR_LEFT).max(1);
        for (index, parameter) in state.editor.parameters().iter().enumerate() {
            let top = LIST_TOP + index as i32 * ROW_HEIGHT - state.scroll;
            if top + ROW_HEIGHT < LIST_TOP || top > height {
                continue;
            }
            text(
                hdc,
                &parameter.name,
                Rect {
                    left: 16,
                    top,
                    right: BAR_LEFT - 8,
                    bottom: top + ROW_HEIGHT,
                },
                0x0024,
                color(40, 44, 50),
            );
            let base = unsafe { CreateSolidBrush(color(218, 222, 228)) };
            let bar = Rect {
                left: BAR_LEFT,
                top: top + 9,
                right: BAR_LEFT + bar_width,
                bottom: top + 25,
            };
            unsafe {
                FillRect(hdc, &bar, base);
                DeleteObject(base);
            }
            let filled = (bar_width as f64 * parameter.value).round() as i32;
            if filled > 0 {
                let accent = unsafe { CreateSolidBrush(color(62, 118, 210)) };
                let fill = Rect {
                    left: BAR_LEFT,
                    top: top + 9,
                    right: BAR_LEFT + filled,
                    bottom: top + 25,
                };
                unsafe {
                    FillRect(hdc, &fill, accent);
                    DeleteObject(accent);
                }
            }
            let value = state.editor.value_text(index);
            text(
                hdc,
                &value,
                Rect {
                    left: width - VALUE_WIDTH + 4,
                    top,
                    right: width - 8,
                    bottom: top + ROW_HEIGHT,
                },
                0x0024,
                color(70, 76, 86),
            );
        }
        unsafe {
            SelectObject(hdc, previous);
            DeleteObject(font);
            EndPaint(hwnd, &paint);
        }
    }

    unsafe extern "system" fn window_proc(
        hwnd: Hwnd,
        message: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut WindowState;
        if pointer.is_null() {
            return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
        }
        let state = unsafe { &mut *pointer };
        match message {
            WM_DESTROY => {
                state.open = false;
                unsafe { PostQuitMessage(0) };
                0
            }
            WM_CLOSE => {
                unsafe {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_PAINT => {
                paint(hwnd, state);
                0
            }
            WM_ERASEBKGND => 1,
            WM_KEYDOWN if wparam == VK_ESCAPE => {
                unsafe {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_MOUSEWHEEL => {
                let mut client = Rect {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                unsafe { GetClientRect(hwnd, &mut client) };
                let delta = ((wparam >> 16) as u16 as i16) as i32;
                let max_scroll =
                    (state.editor.len() as i32 * ROW_HEIGHT - (client.bottom - LIST_TOP)).max(0);
                state.scroll = (state.scroll - delta / 120 * 3 * ROW_HEIGHT).clamp(0, max_scroll);
                unsafe { InvalidateRect(hwnd, ptr::null(), 1) };
                0
            }
            WM_LBUTTONDOWN => {
                let x = lparam as u16 as i32;
                let y = ((lparam >> 16) as u16) as i32;
                let mut client = Rect {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                unsafe { GetClientRect(hwnd, &mut client) };
                if let Some((index, value)) = row_at(state, x, client.right, y) {
                    if state.editor.set_value(index, value).is_ok() {
                        state.drag = Some(index);
                        unsafe {
                            SetCapture(hwnd);
                            InvalidateRect(hwnd, ptr::null(), 1);
                        }
                    }
                }
                0
            }
            WM_MOUSEMOVE if state.drag.is_some() => {
                let x = lparam as u16 as i32;
                let mut client = Rect {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                unsafe { GetClientRect(hwnd, &mut client) };
                if let Some(index) = state.drag {
                    let bar_width = (client.right - VALUE_WIDTH - BAR_LEFT).max(1);
                    let value =
                        f64::from((x - BAR_LEFT).clamp(0, bar_width)) / f64::from(bar_width);
                    if state.editor.set_value(index, value).is_ok() {
                        unsafe { InvalidateRect(hwnd, ptr::null(), 1) };
                    }
                }
                0
            }
            WM_LBUTTONUP => {
                state.drag = None;
                if let Some(plugin) = state.plugin.as_mut() {
                    if state.editor.apply_pending(plugin).is_ok() {
                        state.editor.refresh(plugin);
                    }
                }
                unsafe {
                    ReleaseCapture();
                    InvalidateRect(hwnd, ptr::null(), 1);
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }
}

#[cfg(windows)]
pub use native::GenericEditorWindow;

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
