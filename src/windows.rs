use std::{ffi::c_void, mem::size_of};

use anyhow::{Context, Result, anyhow};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute},
        Graphics::Gdi::MapWindowPoints,
        UI::WindowsAndMessaging::{
            BringWindowToTop, EnumWindows, FindWindowExW, FindWindowW, GWL_STYLE, GetParent,
            GetWindowLongPtrW, GetWindowRect, HWND_TOP, SEND_MESSAGE_TIMEOUT_FLAGS, SMTO_NORMAL,
            SW_RESTORE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW,
            SendMessageTimeoutW, SendMessageW, SetForegroundWindow, SetParent, SetWindowLongPtrW,
            SetWindowPos, ShowWindow, WM_CANCELMODE, WS_CHILD, WS_POPUP,
        },
    },
    core::{BOOL, w},
};

pub fn hwnd_from_handle(handle: &impl HasWindowHandle) -> Result<HWND> {
    match handle.window_handle()?.as_raw() {
        RawWindowHandle::Win32(window) => Ok(HWND(window.hwnd.get() as *mut c_void)),
        _ => Err(anyhow!("the current window is not a Win32 window")),
    }
}

pub fn round_window_corners(hwnd: HWND) {
    let preference = DWMWCP_ROUND;
    // Windows 10 does not expose this attribute. Ignoring the error gives it a
    // normal square fallback while Windows 11 receives native rounded corners.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &preference as *const _ as *const c_void,
            size_of_val(&preference) as u32,
        );
    }
}

pub fn focus_window(hwnd: HWND) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = BringWindowToTop(hwnd);
        let _ = SetForegroundWindow(hwnd);
    }
}

pub struct DesktopHost {
    hwnd: HWND,
    original_style: isize,
    desktop_parent: Option<HWND>,
    pinned: bool,
}

impl DesktopHost {
    pub fn new(hwnd: HWND) -> Self {
        let original_style = unsafe { GetWindowLongPtrW(hwnd, GWL_STYLE) };
        Self {
            hwnd,
            original_style,
            desktop_parent: None,
            pinned: false,
        }
    }

    pub fn is_pinned(&self) -> bool {
        self.pinned
    }

    pub fn set_pinned(&mut self, pinned: bool) -> Result<()> {
        if self.pinned == pinned {
            return Ok(());
        }

        if pinned {
            self.attach_to_desktop()?;
        } else {
            self.detach_from_desktop()?;
        }
        self.pinned = pinned;
        Ok(())
    }

    fn attach_to_desktop(&mut self) -> Result<()> {
        let desktop = find_desktop_host()?;
        let mut rect = RECT::default();
        unsafe { GetWindowRect(self.hwnd, &mut rect)? };

        // A child window is positioned in its parent's client coordinates,
        // while GetWindowRect returns screen coordinates. The old code passed
        // screen coordinates through unchanged, which could move the widget
        // outside the desktop host on multi-monitor and scaled displays.
        let mut origin = [POINT {
            x: rect.left,
            y: rect.top,
        }];
        unsafe {
            MapWindowPoints(None, Some(desktop), &mut origin);
        }

        let style = (self.original_style as u32 | WS_CHILD.0) & !WS_POPUP.0;
        unsafe {
            // End a winit system move loop immediately. Without this, a drag
            // started just before clicking Pin may remain active briefly even
            // though the window has already been attached to the desktop.
            let _ = SendMessageW(self.hwnd, WM_CANCELMODE, None, None);
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, style as isize);
            if let Err(error) = SetParent(self.hwnd, Some(desktop)) {
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, self.original_style);
                return Err(error).context("unable to attach the window to the desktop host");
            }
            if let Err(error) = SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                origin[0].x,
                origin[0].y,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            ) {
                let _ = SetParent(self.hwnd, None);
                SetWindowLongPtrW(self.hwnd, GWL_STYLE, self.original_style);
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOP),
                    rect.left,
                    rect.top,
                    rect.right - rect.left,
                    rect.bottom - rect.top,
                    SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW,
                );
                return Err(error)
                    .context("the window was attached but could not be positioned visibly");
            }
            let _ = BringWindowToTop(self.hwnd);
        }
        self.desktop_parent = Some(desktop);
        Ok(())
    }

    fn detach_from_desktop(&mut self) -> Result<()> {
        let mut rect = RECT::default();
        unsafe { GetWindowRect(self.hwnd, &mut rect)? };
        unsafe {
            SetParent(self.hwnd, None).context("unable to detach the window from the desktop")?;
            SetWindowLongPtrW(self.hwnd, GWL_STYLE, self.original_style);
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )?;
        }
        self.desktop_parent = None;
        Ok(())
    }

    /// Reattach after Explorer or the window backend has recreated the
    /// hierarchy. A delayed first call also avoids winit resetting SetParent
    /// during its own startup configuration.
    pub fn ensure_attached(&mut self) -> Result<()> {
        if !self.pinned {
            return Ok(());
        }
        let attached = self.desktop_parent.is_some_and(|expected| unsafe {
            GetParent(self.hwnd).is_ok_and(|actual| actual == expected)
        });
        if !attached {
            self.pinned = false;
            self.desktop_parent = None;
            self.set_pinned(true)?;
        }
        self.show();
        Ok(())
    }

    /// Make a pinned widget visible again without changing its desktop
    /// attachment. This is used when the tray icon opens the application.
    pub fn show(&self) {
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = BringWindowToTop(self.hwnd);
        }
    }

    /// Explorer may recreate the WorkerW desktop host. Calling this after the
    /// shell restarts reattaches the widget without changing user state.
    pub fn refresh_desktop_attachment(&mut self) -> Result<()> {
        if !self.pinned {
            return Ok(());
        }
        self.pinned = false;
        self.desktop_parent = None;
        self.set_pinned(true)
    }
}

impl Drop for DesktopHost {
    fn drop(&mut self) {
        if self.pinned {
            let _ = self.detach_from_desktop();
        }
    }
}

fn find_desktop_host() -> Result<HWND> {
    unsafe {
        let progman =
            FindWindowW(w!("Progman"), None).context("Windows desktop window was not found")?;
        let mut result = 0usize;
        let _ = SendMessageTimeoutW(
            progman,
            0x052C,
            WPARAM(0),
            LPARAM(0),
            SEND_MESSAGE_TIMEOUT_FLAGS(SMTO_NORMAL.0),
            1_000,
            Some(&mut result),
        );

        let mut host = HWND::default();
        let host_pointer = &mut host as *mut HWND;
        let _ = EnumWindows(Some(find_desktop_view_host), LPARAM(host_pointer as isize));

        if !host.0.is_null() {
            Ok(host)
        } else {
            // Some Explorer versions keep SHELLDLL_DefView directly under
            // Progman. It remains a valid desktop parent in that layout.
            Ok(progman)
        }
    }
}

unsafe extern "system" fn find_desktop_view_host(top_level: HWND, parameter: LPARAM) -> BOOL {
    unsafe {
        if FindWindowExW(Some(top_level), None, w!("SHELLDLL_DefView"), None).is_ok() {
            let destination = parameter.0 as *mut HWND;
            if !destination.is_null() {
                // Attach to the host that owns the desktop icon view. The
                // commonly used *next* WorkerW is a wallpaper layer and may
                // sit behind the wallpaper on recent Windows 11 builds.
                *destination = top_level;
            }
            return BOOL(0);
        }
    }
    BOOL(1)
}

const _: () = assert!(size_of::<isize>() == size_of::<*mut c_void>());
