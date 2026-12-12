//! Native VST3 editor window.
//!
//! VST3 exposes the vendor editor through `IPlugView`. The host creates a
//! parent `HWND`, calls `isPlatformTypeSupported("HWND")`, then `attached` with
//! that handle. The plugin creates its own child window and draws its own
//! controls. The host reads the preferred size from `getSize`, resizes the
//! parent client area, and gives the view an `IPlugFrame` so the plugin can ask
//! for a resize.
//!
//! This module is Windows-only. It keeps every Win32 call at this boundary.

#[cfg(windows)]
mod native {
    use std::ffi::c_void;
    use std::ptr;
    use std::time::{Duration, Instant};

    use super::super::gui::EditorSize;
    use super::super::vst3::{PluginView, Vst3Instance};
    use crate::PluginError;

    type Hwnd = *mut c_void;
    type Hinstance = *mut c_void;
    type Hbrush = *mut c_void;
    type Hmenu = *mut c_void;

    const WM_DESTROY: u32 = 0x0002;
    const WM_SIZE: u32 = 0x0005;
    const WM_CLOSE: u32 = 0x0010;
    const WM_ERASEBKGND: u32 = 0x0014;
    const WM_SETFOCUS: u32 = 0x0007;
    const WM_KILLFOCUS: u32 = 0x0008;
    const GWLP_USERDATA: i32 = -21;
    const GW_CHILD: u32 = 5;
    const SW_SHOW: i32 = 5;
    const CW_USEDEFAULT: i32 = i32::MIN;
    const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const PM_REMOVE: u32 = 0x0001;
    const COLOR_WINDOW: i32 = 5;
    const MAX_VIEW_SIDE: i32 = 8_192;
    const K_RESULT_OK: i32 = 0;
    const K_INVALID_ARGUMENT: i32 = 2;

    const IID_PLUG_FRAME: [u8; 16] = [
        0x01, 0xAF, 0x7F, 0x36, 0xA9, 0xAF, 0x93, 0x46, 0x8D, 0x4D, 0xA2, 0xA0, 0xED, 0x08, 0x82,
        0xA3,
    ];
    const IID_FUNKNOWN: [u8; 16] = [
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xC0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x46,
    ];

    type QueryInterface =
        unsafe extern "system" fn(*mut c_void, *const u8, *mut *mut c_void) -> i32;
    type AddRef = unsafe extern "system" fn(*mut c_void) -> u32;
    type Release = unsafe extern "system" fn(*mut c_void) -> u32;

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
            menu: Hmenu,
            instance: Hinstance,
            param: *mut c_void,
        ) -> Hwnd;
        fn DefWindowProcW(hwnd: Hwnd, message: u32, wparam: usize, lparam: isize) -> isize;
        fn ShowWindow(hwnd: Hwnd, command: i32) -> i32;
        fn UpdateWindow(hwnd: Hwnd) -> i32;
        fn GetMessageW(message: *mut Msg, hwnd: Hwnd, min: u32, max: u32) -> i32;
        fn PeekMessageW(message: *mut Msg, hwnd: Hwnd, min: u32, max: u32, remove: u32) -> i32;
        fn TranslateMessage(message: *const Msg) -> i32;
        fn DispatchMessageW(message: *const Msg) -> isize;
        fn DestroyWindow(hwnd: Hwnd) -> i32;
        fn PostMessageW(hwnd: Hwnd, message: u32, wparam: usize, lparam: isize) -> i32;
        fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
        fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
        fn GetClientRect(hwnd: Hwnd, rect: *mut Rect) -> i32;
        fn AdjustWindowRectEx(rect: *mut Rect, style: u32, menu: i32, ex_style: u32) -> i32;
        fn SetWindowPos(
            hwnd: Hwnd,
            insert_after: Hwnd,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            flags: u32,
        ) -> i32;
        fn GetWindow(hwnd: Hwnd, command: u32) -> Hwnd;
        fn GetClassNameW(hwnd: Hwnd, buffer: *mut u16, size: i32) -> i32;
        fn IsWindow(hwnd: Hwnd) -> i32;
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(name: *const u16) -> Hinstance;
        fn GetLastError() -> u32;
        fn Sleep(milliseconds: u32);
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// A parent `HWND` sized to a client area.
    fn outer_size(size: EditorSize) -> (i32, i32) {
        let mut rect = Rect {
            left: 0,
            top: 0,
            right: size.width as i32,
            bottom: size.height as i32,
        };
        unsafe {
            AdjustWindowRectEx(&mut rect, WS_OVERLAPPEDWINDOW, 0, 0);
        }
        (rect.right - rect.left, rect.bottom - rect.top)
    }

    #[repr(C)]
    struct FrameVtbl {
        query_interface: QueryInterface,
        add_ref: AddRef,
        release: Release,
        resize_view: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut Rect) -> i32,
    }

    /// Host `IPlugFrame` that lets the plugin resize its parent window.
    #[repr(C)]
    struct HostFrame {
        vtbl: *const FrameVtbl,
        view: *mut c_void,
        hwnd: Hwnd,
        resizing: bool,
    }

    static FRAME_VTBL: FrameVtbl = FrameVtbl {
        query_interface: frame_query_interface,
        add_ref: frame_add_ref,
        release: frame_release,
        resize_view: frame_resize_view,
    };

    unsafe extern "system" fn frame_query_interface(
        object: *mut c_void,
        iid: *const u8,
        out: *mut *mut c_void,
    ) -> i32 {
        if object.is_null() || iid.is_null() || out.is_null() {
            return K_INVALID_ARGUMENT;
        }
        let iid = unsafe { std::slice::from_raw_parts(iid, 16) };
        if iid == IID_PLUG_FRAME || iid == IID_FUNKNOWN {
            unsafe { *out = object };
            K_RESULT_OK
        } else {
            unsafe { *out = ptr::null_mut() };
            -1
        }
    }

    unsafe extern "system" fn frame_add_ref(_object: *mut c_void) -> u32 {
        1
    }

    unsafe extern "system" fn frame_release(_object: *mut c_void) -> u32 {
        1
    }

    unsafe extern "system" fn frame_resize_view(
        object: *mut c_void,
        view: *mut c_void,
        rect: *mut Rect,
    ) -> i32 {
        if object.is_null() || rect.is_null() {
            return K_INVALID_ARGUMENT;
        }
        let frame = unsafe { &mut *object.cast::<HostFrame>() };
        if frame.resizing || frame.hwnd.is_null() {
            return K_RESULT_OK;
        }
        let rect_value = unsafe { &*rect };
        let width = rect_value.right - rect_value.left;
        let height = rect_value.bottom - rect_value.top;
        if !(1..=MAX_VIEW_SIDE).contains(&width) || !(1..=MAX_VIEW_SIDE).contains(&height) {
            return K_INVALID_ARGUMENT;
        }
        frame.resizing = true;
        let (outer_width, outer_height) = outer_size(EditorSize {
            width: width as u32,
            height: height as u32,
        });
        unsafe {
            SetWindowPos(
                frame.hwnd,
                ptr::null_mut(),
                0,
                0,
                outer_width,
                outer_height,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        // The SDK asks the host to call `onSize` after `resizeView`.
        let view = if view.is_null() { frame.view } else { view };
        if !view.is_null() {
            let table = unsafe { view.cast::<*const PlugViewVtbl>().read() };
            if !table.is_null() {
                unsafe {
                    ((*table).on_size)(view, rect);
                }
            }
        }
        frame.resizing = false;
        K_RESULT_OK
    }

    #[repr(C)]
    #[allow(dead_code)]
    struct PlugViewVtbl {
        query_interface: QueryInterface,
        add_ref: AddRef,
        release: Release,
        is_platform_type_supported: unsafe extern "system" fn(*mut c_void, *const u8) -> i32,
        attached: unsafe extern "system" fn(*mut c_void, *mut c_void, *const u8) -> i32,
        removed: unsafe extern "system" fn(*mut c_void) -> i32,
        on_wheel: unsafe extern "system" fn(*mut c_void, f32) -> i32,
        on_key_down: unsafe extern "system" fn(*mut c_void, u16, i16, i16) -> i32,
        on_key_up: unsafe extern "system" fn(*mut c_void, u16, i16, i16) -> i32,
        get_size: unsafe extern "system" fn(*mut c_void, *mut Rect) -> i32,
        on_size: unsafe extern "system" fn(*mut c_void, *mut Rect) -> i32,
        on_focus: unsafe extern "system" fn(*mut c_void, u8) -> i32,
        set_frame: unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32,
        can_resize: unsafe extern "system" fn(*mut c_void) -> i32,
        check_size_constraint: unsafe extern "system" fn(*mut c_void, *mut Rect) -> i32,
    }

    struct WindowState {
        hwnd: Hwnd,
        view: PluginView,
        frame: Box<HostFrame>,
        open: bool,
    }

    /// A native parent window with the vendor plugin editor attached.
    pub struct Vst3EditorWindow {
        hwnd: Hwnd,
        state: Box<WindowState>,
    }

    impl Vst3EditorWindow {
        /// Create the vendor view, open a parent window and attach the view.
        /// The `Vst3Instance` must outlive the window.
        pub fn open(instance: &Vst3Instance) -> Result<Self, PluginError> {
            Self::open_titled(instance, "RustDAW VST3 editor")
        }

        /// Open the vendor view with a window title.
        pub fn open_titled(
            instance: &Vst3Instance,
            window_title: &str,
        ) -> Result<Self, PluginError> {
            let mut view = instance.create_editor_view()?;
            let preferred = view.size()?;
            let raw_view = view.as_ptr();
            let frame = Box::new(HostFrame {
                vtbl: &FRAME_VTBL,
                view: raw_view,
                hwnd: ptr::null_mut(),
                resizing: false,
            });
            let frame_pointer = (&*frame as *const HostFrame).cast_mut().cast::<c_void>();
            // SAFETY: the frame lives in the boxed state and the view outlives
            // it in the same state.
            unsafe {
                view.set_frame(frame_pointer)?;
            }
            let mut state = Box::new(WindowState {
                hwnd: ptr::null_mut(),
                view,
                frame,
                open: true,
            });

            let instance_handle = unsafe { GetModuleHandleW(ptr::null()) };
            if instance_handle.is_null() {
                return Err(PluginError::Editor("no module handle".into()));
            }
            let class_name = wide("RustDAWVst3Editor");
            let class = WndClassW {
                style: 0x0002 | 0x0001,
                wnd_proc: Some(window_proc),
                class_extra: 0,
                window_extra: 0,
                instance: instance_handle,
                icon: ptr::null_mut(),
                cursor: ptr::null_mut(),
                background: (COLOR_WINDOW + 1) as usize as Hbrush,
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
            let title = wide(window_title);
            let (width, height) = outer_size(preferred);
            let state_pointer = (&*state as *const WindowState).cast_mut().cast::<c_void>();
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class_name.as_ptr(),
                    title.as_ptr(),
                    WS_OVERLAPPEDWINDOW,
                    CW_USEDEFAULT,
                    CW_USEDEFAULT,
                    width,
                    height,
                    ptr::null_mut(),
                    ptr::null_mut(),
                    instance_handle,
                    state_pointer,
                )
            };
            if hwnd.is_null() {
                return Err(PluginError::Editor(format!(
                    "CreateWindowExW failed with {}",
                    unsafe { GetLastError() }
                )));
            }
            state.hwnd = hwnd;
            state.frame.hwnd = hwnd;
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_pointer as isize);
            }
            let attached = match state.view.attach(hwnd as usize as u64) {
                Ok(size) => size,
                Err(error) => {
                    unsafe {
                        DestroyWindow(hwnd);
                    }
                    return Err(error);
                }
            };
            if attached != preferred {
                let (width, height) = outer_size(attached);
                unsafe {
                    SetWindowPos(
                        hwnd,
                        ptr::null_mut(),
                        0,
                        0,
                        width,
                        height,
                        SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            unsafe {
                ShowWindow(hwnd, SW_SHOW);
                UpdateWindow(hwnd);
            }
            Ok(Self { hwnd, state })
        }

        /// Parent window handle.
        pub fn hwnd(&self) -> u64 {
            self.hwnd as usize as u64
        }

        /// Preferred plugin view size.
        pub fn size(&self) -> Result<EditorSize, PluginError> {
            self.state.view.size()
        }

        /// True while the window is open.
        pub fn is_open(&self) -> bool {
            self.state.open
        }

        /// First child window, which the plugin creates under the parent.
        pub fn child_hwnd(&self) -> Option<u64> {
            let child = unsafe { GetWindow(self.hwnd, GW_CHILD) };
            if child.is_null() {
                None
            } else {
                Some(child as usize as u64)
            }
        }

        /// Window class of the first child, for tests that verify the vendor
        /// view created its own controls instead of drawing into the parent.
        pub fn child_class(&self) -> Option<String> {
            let child = unsafe { GetWindow(self.hwnd, GW_CHILD) };
            if child.is_null() {
                return None;
            }
            let mut buffer = [0_u16; 256];
            let length = unsafe { GetClassNameW(child, buffer.as_mut_ptr(), buffer.len() as i32) };
            if length <= 0 {
                return None;
            }
            Some(String::from_utf16_lossy(&buffer[..length as usize]))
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
            let _ = self.state.view.removed();
        }

        /// Dispatch every pending message once. The editor calls this from
        /// its frame loop, so the vendor window stays responsive.
        pub fn pump_pending(&mut self) {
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
                let result = unsafe { PeekMessageW(&mut message, self.hwnd, 0, 0, PM_REMOVE) };
                if result == 0 {
                    break;
                }
                unsafe {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
        }

        /// Dispatch pending messages for this window for a short time. The
        /// tests use it so a plugin can finish creating its child controls.
        pub fn pump(&mut self, duration: Duration) {
            let deadline = Instant::now() + duration;
            let mut message = Msg {
                hwnd: ptr::null_mut(),
                message: 0,
                wparam: 0,
                lparam: 0,
                time: 0,
                pt: Point { x: 0, y: 0 },
                private: 0,
            };
            while Instant::now() < deadline {
                let mut handled = false;
                loop {
                    let result = unsafe { PeekMessageW(&mut message, self.hwnd, 0, 0, PM_REMOVE) };
                    if result == 0 {
                        break;
                    }
                    handled = true;
                    unsafe {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
                if !handled {
                    unsafe { Sleep(5) };
                }
            }
        }
    }

    impl Drop for Vst3EditorWindow {
        fn drop(&mut self) {
            let _ = self.state.view.removed();
            if !self.hwnd.is_null() && unsafe { IsWindow(self.hwnd) } != 0 {
                unsafe {
                    DestroyWindow(self.hwnd);
                }
            }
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
                // The editor window shares the host thread. Posting WM_QUIT
                // here would stop the eframe event loop with the plugin.
                0
            }
            WM_CLOSE => {
                unsafe {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_ERASEBKGND => 1,
            WM_SIZE => {
                if state.view.is_attached() && !state.frame.resizing {
                    let mut client = Rect {
                        left: 0,
                        top: 0,
                        right: 0,
                        bottom: 0,
                    };
                    unsafe {
                        GetClientRect(hwnd, &mut client);
                    }
                    let width = client.right - client.left;
                    let height = client.bottom - client.top;
                    if width > 0 && height > 0 {
                        if let Ok(size) = EditorSize::new(width as u32, height as u32) {
                            state.frame.resizing = true;
                            let _ = state.view.on_size(size);
                            state.frame.resizing = false;
                        }
                    }
                }
                0
            }
            WM_SETFOCUS => {
                if state.view.is_attached() {
                    let object = state.view.as_ptr();
                    let table = unsafe { object.cast::<*const PlugViewVtbl>().read() };
                    if !table.is_null() {
                        unsafe {
                            ((*table).on_focus)(object, 1);
                        }
                    }
                }
                0
            }
            WM_KILLFOCUS => {
                if state.view.is_attached() {
                    let object = state.view.as_ptr();
                    let table = unsafe { object.cast::<*const PlugViewVtbl>().read() };
                    if !table.is_null() {
                        unsafe {
                            ((*table).on_focus)(object, 0);
                        }
                    }
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }

    /// A vendor editor window and the plugin instance that owns its view.
    /// The window field drops before the instance, so the view is removed
    /// before the controller is released.
    pub struct Vst3EditorHost {
        window: Vst3EditorWindow,
        _instance: Vst3Instance,
    }

    impl Vst3EditorHost {
        /// Load a VST3 and open its vendor view in a floating window.
        pub fn open(path: &std::path::Path, name: &str) -> Result<Self, PluginError> {
            let instance = Vst3Instance::load_with(path, 48_000.0, 1_024)?;
            let window =
                Vst3EditorWindow::open_titled(&instance, &format!("{name} - RustDAW VST3 editor"))?;
            Ok(Self {
                window,
                _instance: instance,
            })
        }

        /// The parent window handle.
        pub fn hwnd(&self) -> u64 {
            self.window.hwnd()
        }

        /// Plugin view size.
        pub fn size(&self) -> Result<EditorSize, PluginError> {
            self.window.size()
        }

        /// True while the window exists.
        pub fn is_open(&self) -> bool {
            self.window.is_open()
        }

        /// First child window created by the plugin.
        pub fn child_hwnd(&self) -> Option<u64> {
            self.window.child_hwnd()
        }

        /// Window class of the first child.
        pub fn child_class(&self) -> Option<String> {
            self.window.child_class()
        }

        /// Dispatch pending messages once.
        pub fn pump_pending(&mut self) {
            self.window.pump_pending();
        }

        /// Dispatch messages for a short time.
        pub fn pump(&mut self, duration: Duration) {
            self.window.pump(duration);
        }

        /// Ask the window to close.
        pub fn close(&self) {
            self.window.close();
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn the_window_frame_adds_to_the_client_size() {
            let client = EditorSize::new(640, 480).unwrap();
            let (width, height) = outer_size(client);
            assert!(width > 640);
            assert!(height > 480);
        }

        #[test]
        #[ignore = "opens the real Surge XT vendor editor window"]
        fn host_keeps_the_surge_xt_editor_open() {
            let path = std::path::Path::new(
                r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
            );
            if !path.exists() {
                eprintln!("Surge XT is not installed; skipping");
                return;
            }
            let mut host = Vst3EditorHost::open(path, "Surge XT Effects")
                .expect("the owned vendor editor opens");
            host.pump(Duration::from_millis(400));
            assert!(host.is_open());
            assert!(host.hwnd() != 0);
            assert!(host.child_hwnd().is_some());
            eprintln!(
                "owned Surge XT editor {:?} child {:?}",
                host.size(),
                host.child_class()
            );
            host.close();
        }

        #[test]
        #[ignore = "opens the real Surge XT vendor editor window"]
        fn surge_xt_attaches_its_vendor_editor() {
            let path = std::path::Path::new(
                r"C:\Program Files\Common Files\VST3\Surge Synth Team\Surge XT Effects.vst3",
            );
            if !path.exists() {
                eprintln!("Surge XT is not installed; skipping");
                return;
            }
            let instance = Vst3Instance::load(path).expect("Surge XT loads");
            let mut window = Vst3EditorWindow::open(&instance).expect("the vendor view opens");
            let size = window.size().expect("the view reports a size");
            assert!(size.width >= 100, "view width {}", size.width);
            assert!(size.height >= 100, "view height {}", size.height);
            window.pump(Duration::from_millis(400));
            assert!(
                window.child_hwnd().is_some(),
                "the plugin created no child window for its editor"
            );
            let class = window.child_class().expect("the child has a class name");
            assert_ne!(class, "RustDAWVst3Editor", "the child is the host parent");
            eprintln!(
                "Surge XT editor view is {}x{}, child class {class}",
                size.width, size.height
            );
            window.close();
        }
    }
}

#[cfg(windows)]
pub use native::{Vst3EditorHost, Vst3EditorWindow};
