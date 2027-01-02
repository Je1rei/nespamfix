use tray_icon::{
    Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
    menu::{Menu, MenuEvent, MenuItem},
};
use windows_sys::Win32::UI::WindowsAndMessaging::*;
pub struct Tray {
    icon: TrayIcon,
    native: bool,
    hwnd: usize,
    dns: MenuItem,
}
#[derive(PartialEq)]
pub enum Action {
    Open,
    Popup(i32, i32),
    Exit,
    Vpn,
    Dns,
    Idle,
}
impl Tray {
    pub fn new(dns_enabled: bool) -> Option<Self> {
        let icon = Icon::from_resource(1, Some((32, 32))).ok()?;
        let menu = Menu::new();
        let dns = MenuItem::with_id("dns", "Серверы DNS", dns_enabled, None);
        for (key, name) in [
            ("open", "Открыть Nespamfix"),
            ("vpn", "Серверы VPN"),
            ("exit", "Выйти"),
        ] {
            if key == "exit" {
                menu.append(&dns).ok()?;
            }
            menu.append(&MenuItem::with_id(key, name, true, None))
                .ok()?;
        }
        let icon = TrayIconBuilder::new()
            .with_tooltip("Nespamfix · Rust 406")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_menu_on_right_click(false)
            .build()
            .ok()?;
        Some(Self {
            icon,
            native: false,
            hwnd: 0,
            dns,
        })
    }
    pub fn dns_enabled(&self, on: bool) {
        self.dns.set_enabled(on)
    }
    fn is_main(h: windows_sys::Win32::Foundation::HWND) -> bool {
        let mut title = [0u16; 80];
        // SAFETY: GetWindowTextW is bounded by the local UTF-16 array.
        let n = unsafe { GetWindowTextW(h, title.as_mut_ptr(), title.len() as i32) };
        n > 0 && String::from_utf16_lossy(&title[..n as usize]) == "Nespamfix · Rust 406"
    }
    pub fn remember_main(&mut self, w: &gpui::Window) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = HasWindowHandle::window_handle(w)
            && let RawWindowHandle::Win32(win) = handle.as_raw()
        {
            self.hwnd = win.hwnd.get() as usize;
        }
    }
    pub fn hide_on_login(&mut self) -> bool {
        // Windows may give focus to another application while services start.
        // Never hide that foreground window. Only use our live GPUI main HWND.
        if self.hwnd == 0 {
            return self.hide();
        }
        let h = self.hwnd as _;
        let mut pid = 0;
        unsafe {
            if GetWindowThreadProcessId(h, &mut pid) == 0
                || pid != std::process::id()
                || !Self::is_main(h)
            {
                return false;
            }
            ShowWindow(h, SW_HIDE);
            IsWindowVisible(h) == 0
        }
    }
    pub fn hide(&mut self) -> bool {
        // Only a click on this program's own foreground window can park it.
        unsafe {
            let h = GetForegroundWindow();
            let mut pid = 0;
            if h.is_null()
                || GetWindowThreadProcessId(h, &mut pid) == 0
                || pid != std::process::id()
                || !Self::is_main(h)
            {
                return false;
            }
            self.hwnd = h as usize;
            ShowWindow(h, SW_HIDE);
            true
        }
    }
    /// Remember the client HWND while it is active, including before the first
    /// close-to-tray. Sampling connection tables is only useful for a visible view.
    pub fn parked(&self) -> bool {
        if self.hwnd == 0 {
            return false;
        }
        let h = self.hwnd as _;
        // SAFETY: visibility queries do not dereference the opaque HWND.
        unsafe { IsWindowVisible(h) == 0 || IsIconic(h) != 0 }
    }
    pub fn poll(&mut self, requested: bool) -> Action {
        if self.hwnd == 0 {
            // SAFETY: Only remember our own main window. The tray may also
            // receive focus in a settings popup or a separate dialog.
            unsafe {
                let h = GetForegroundWindow();
                let mut pid = 0;
                if !h.is_null()
                    && GetWindowThreadProcessId(h, &mut pid) != 0
                    && pid == std::process::id()
                    && Self::is_main(h)
                {
                    self.hwnd = h as usize;
                }
            }
        }
        let mut next = if requested {
            Action::Open
        } else {
            Action::Idle
        };
        while let Ok(event) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Right,
                button_state: MouseButtonState::Up,
                position,
                ..
            } = &event
                && !self.native
                && !requested
            {
                next = Action::Popup(position.x.round() as i32, position.y.round() as i32);
            } else if matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
            ) {
                next = Action::Open
            }
        }
        if let Ok(event) = MenuEvent::receiver().try_recv() {
            next = match event.id.as_ref() {
                "exit" => Action::Exit,
                "vpn" => Action::Vpn,
                "dns" => Action::Dns,
                _ => Action::Open,
            };
        }
        if matches!(next, Action::Open | Action::Vpn | Action::Dns) {
            self.reveal()
        }
        next
    }
    pub fn fallback(&mut self) {
        self.native = true;
        self.icon.set_show_menu_on_right_click(true);
    }
    pub fn reveal(&self) {
        if self.hwnd != 0 {
            unsafe {
                ShowWindow(self.hwnd as _, SW_RESTORE);
                SetForegroundWindow(self.hwnd as _);
            }
        }
    }
}

/// GPUI's Windows DisplayId is the HMONITOR. Use the actual display width to
/// convert the physical click using that monitor's scale, even left of the primary.
pub fn monitor_at(x: i32, y: i32) -> Option<(u64, f32)> {
    use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::*};
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: MonitorFromPoint returns a borrowed handle, info is sized and writable.
    unsafe {
        let h = MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTONEAREST);
        if h.is_null() || GetMonitorInfoW(h, &mut info) == 0 {
            return None;
        }
        let width = info.rcMonitor.right - info.rcMonitor.left;
        (width > 0).then_some((h as u64, width as f32))
    }
}

pub struct Instance(std::os::windows::io::OwnedHandle);
impl Instance {
    pub fn first(announce: bool) -> Option<Self> {
        use std::os::windows::io::FromRawHandle;
        use windows_sys::Win32::{
            Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
            System::Threading::{CreateEventW, SetEvent},
        };
        // A session-local event. The test binary never tries to signal the WPF app.
        let edition;
        let name = if let Some(dir)=crate::classic::root(){
            edition=format!("Local\\NespamfixEdition-{}\0",crate::classic::sha(dir.to_string_lossy().as_bytes())).encode_utf16().collect::<Vec<_>>();
            edition.as_ptr()
        } else if crate::updates::isolated_guest() {
            windows_sys::core::w!("Local\\NespamfixRust406_InspectUpdates")
        } else {
            windows_sys::core::w!("Local\\NespamfixRust402_Restore")
        };
        unsafe {
            let handle = CreateEventW(std::ptr::null(), 0, 0, name);
            let error = GetLastError();
            if handle.is_null() {
                return None;
            }
            let instance = Self(std::os::windows::io::OwnedHandle::from_raw_handle(handle));
            if error == ERROR_ALREADY_EXISTS {
                if announce {
                    SetEvent(handle);
                }
                return None;
            }
            Some(instance)
        }
    }
    pub fn requested(&self) -> bool {
        use std::os::windows::io::AsRawHandle;
        unsafe {
            windows_sys::Win32::System::Threading::WaitForSingleObject(self.0.as_raw_handle(), 0)
                == 0
        }
    }
}

/// Only reposition the current Rust process's own foreground window.
pub fn center_current() {
    unsafe {
        let hwnd = GetForegroundWindow();
        let mut pid = 0;
        if hwnd.is_null()
            || GetWindowThreadProcessId(hwnd, &mut pid) == 0
            || pid != std::process::id()
        {
            return;
        }
        let mut r = windows_sys::Win32::Foundation::RECT::default();
        if GetWindowRect(hwnd, &mut r) == 0 {
            return;
        }
        let x = (GetSystemMetrics(SM_CXSCREEN) - r.right + r.left) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - r.bottom + r.top) / 2;
        SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            x.max(0),
            y.max(0),
            0,
            0,
            SWP_NOZORDER | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Win32 creates some fixed WS_POPUP dialogs without the frame offsets
/// on the first placement. Measure post-creation client pixels instead of
/// guessing a caption height (it varies with DPI and Windows settings).
pub fn fit_dialog(title: &str, width: i32, height: i32) {
    let _ = fit_owned(title, Some((width, height)), None);
}
pub fn move_popup(top: i32) -> bool {
    fit_owned("Nespamfix · меню", None, Some(top))
}
fn fit_owned(title: &str, dimensions: Option<(i32, i32)>, top: Option<i32>) -> bool {
    use windows_sys::Win32::Foundation::RECT;
    // SAFETY: only the foreground window with this process ID and the
    // requested tool title can be resized, on the window's own UI thread.
    unsafe {
        let h = GetForegroundWindow();
        let mut pid = 0;
        if h.is_null()
            || GetWindowThreadProcessId(h, &mut pid) == 0
            || pid != std::process::id()
            || IsIconic(h) != 0
        {
            return false;
        }
        let mut label = [0u16; 128];
        let n = GetWindowTextW(h, label.as_mut_ptr(), label.len() as i32);
        if n <= 0 || String::from_utf16_lossy(&label[..n as usize]) != title {
            return false;
        }
        let mut outer = RECT::default();
        let mut client = RECT::default();
        if GetWindowRect(h, &mut outer) == 0 || GetClientRect(h, &mut client) == 0 {
            return false;
        }
        if let Some(y) = top {
            return SetWindowPos(
                h,
                std::ptr::null_mut(),
                outer.left,
                y,
                0,
                0,
                SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOSIZE,
            ) != 0;
        }
        let Some((width, height)) = dimensions else {
            return false;
        };
        let dx = width - (client.right - client.left);
        let dy = height - (client.bottom - client.top);
        if dx == 0 && dy == 0 {
            return true;
        }
        if dx.abs() > 190 || dy.abs() > 244 {
            return false;
        }
        SetWindowPos(
            h,
            std::ptr::null_mut(),
            outer.left - dx / 2,
            outer.top - dy / 2,
            outer.right - outer.left + dx,
            outer.bottom - outer.top + dy,
            SWP_NOZORDER | SWP_NOACTIVATE,
        ) != 0
    }
}
