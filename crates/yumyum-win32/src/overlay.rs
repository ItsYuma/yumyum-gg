//! Win32 transparent click-through overlay helpers.
//!
//! Styles and show/move calls never activate the window, so League of Legends
//! keeps keyboard focus.

#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{GetLastError, HWND, SetLastError},
    Graphics::Dwm::{
        DWMNCRP_DISABLED, DWMSBT_NONE, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
        DWMWA_NCRENDERING_POLICY, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_TRANSITIONS_FORCEDISABLED,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
    },
    UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOPMOST, SW_HIDE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED,
        SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW,
        SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
    },
};

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleA(module_name: *const u8) -> *mut core::ffi::c_void;
    fn GetProcAddress(
        module: *mut core::ffi::c_void,
        proc_name: *const u8,
    ) -> *mut core::ffi::c_void;
}

#[cfg(windows)]
#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    data: *mut core::ffi::c_void,
    size: usize,
}

#[cfg(windows)]
#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

/// Applies click-through, no-activate extended styles and pins the window
/// topmost without focusing it.
///
/// Cross-process click-through on Windows requires both `WS_EX_LAYERED` and
/// `WS_EX_TRANSPARENT` (`WS_EX_TRANSPARENT` alone only skips hit-testing among
/// sibling windows on the same thread, so clicks would still be swallowed
/// instead of reaching League of Legends). `SetLayeredWindowAttributes` is
/// intentionally not called: GPUI creates the window with
/// `WS_EX_NOREDIRECTIONBITMAP` and a `DXGI_ALPHA_MODE_PREMULTIPLIED`
/// DirectComposition swapchain, so per-pixel alpha works directly while
/// `WS_EX_LAYERED | WS_EX_TRANSPARENT` makes every pixel click-through.
/// Returns false when `hwnd` is not a live window.
pub fn apply_click_through_overlay_styles(hwnd: isize) -> bool {
    #[cfg(windows)]
    {
        return apply_click_through_overlay_styles_win32(hwnd);
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
        false
    }
}

/// Repositions the overlay above the game without activating it.
///
/// `SetWindowPos` uses `HWND_TOPMOST` with `SWP_NOACTIVATE | SWP_NOOWNERZORDER`
/// plus `SWP_SHOWWINDOW` or `SWP_HIDEWINDOW`.
pub fn set_overlay_rect(hwnd: isize, x: i32, y: i32, w: i32, h: i32, visible: bool) {
    #[cfg(windows)]
    unsafe {
        let flags = SWP_NOACTIVATE
            | SWP_NOOWNERZORDER
            | if visible {
                SWP_SHOWWINDOW
            } else {
                SWP_HIDEWINDOW
            };
        let window = hwnd_of(hwnd);
        SetWindowPos(window, HWND_TOPMOST, x, y, w, h, flags);
        if hwnd != 0 {
            make_client_fully_transparent(window);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, x, y, w, h, visible);
    }
}

/// Shows the overlay with `SW_SHOWNOACTIVATE`, or hides it with `SW_HIDE`.
///
/// `SW_SHOW` is intentionally unused: it can take foreground from League.
pub fn set_overlay_visible(hwnd: isize, visible: bool) {
    #[cfg(windows)]
    unsafe {
        let command = if visible { SW_SHOWNOACTIVATE } else { SW_HIDE };
        ShowWindow(hwnd_of(hwnd), command);
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, visible);
    }
}

#[cfg(windows)]
fn apply_click_through_overlay_styles_win32(hwnd: isize) -> bool {
    if hwnd == 0 {
        return false;
    }
    unsafe {
        let window = hwnd_of(hwnd);
        SetLastError(0);
        let current = GetWindowLongPtrW(window, GWL_EXSTYLE);
        if current == 0 && GetLastError() != 0 {
            return false;
        }
        let extras = WS_EX_LAYERED
            | WS_EX_TRANSPARENT
            | WS_EX_NOACTIVATE
            | WS_EX_TOOLWINDOW
            | WS_EX_TOPMOST;
        let style = current | extras as isize;
        SetLastError(0);
        if SetWindowLongPtrW(window, GWL_EXSTYLE, style) == 0 && GetLastError() != 0 {
            return false;
        }
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        let positioned = SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, flags) != 0;
        make_client_fully_transparent(window);
        positioned
    }
}

/// Drops the Win11 non-client frame, system backdrop, border, and accent veil
/// so unpainted DirectComposition pixels composite as fully transparent.
///
/// `DwmExtendFrameIntoClientArea(..., {-1, -1, -1, -1})` must NOT be called
/// here: on Windows 11 with dark mode and `DWMSBT_NONE` / `ACCENT_DISABLED`,
/// extending the frame causes DWM to fill the entire client rect with its
/// opaque dark-mode frame color (`#2B2B2B`). With `WS_EX_NOREDIRECTIONBITMAP`
/// and a premultiplied DirectComposition swapchain, per-pixel alpha works
/// directly without extending the DWM frame.
#[cfg(windows)]
fn make_client_fully_transparent(window: HWND) {
    unsafe {
        let ncrp = DWMNCRP_DISABLED;
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_NCRENDERING_POLICY as u32,
            &ncrp as *const _ as *const _,
            std::mem::size_of_val(&ncrp) as u32,
        );
        let backdrop = DWMSBT_NONE;
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_SYSTEMBACKDROP_TYPE as u32,
            &backdrop as *const _ as *const _,
            std::mem::size_of_val(&backdrop) as u32,
        );
        let border = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_BORDER_COLOR as u32,
            &border as *const _ as *const _,
            std::mem::size_of_val(&border) as u32,
        );
        let corners = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_WINDOW_CORNER_PREFERENCE as u32,
            &corners as *const _ as *const _,
            std::mem::size_of_val(&corners) as u32,
        );
        let transitions_disabled = 1i32;
        let _ = DwmSetWindowAttribute(
            window,
            DWMWA_TRANSITIONS_FORCEDISABLED as u32,
            &transitions_disabled as *const _ as *const _,
            std::mem::size_of_val(&transitions_disabled) as u32,
        );
        disable_accent_veil(window);
    }
}

/// `ACCENT_ENABLE_TRANSPARENTGRADIENT` (the GPUI transparent-window policy)
/// still composites a faint rectangle on current Windows 11 builds.
#[cfg(windows)]
fn disable_accent_veil(window: HWND) {
    const WCA_ACCENT_POLICY: u32 = 19;
    const ACCENT_DISABLED: u32 = 0;

    unsafe {
        let user32 = GetModuleHandleA(b"user32.dll\0".as_ptr());
        if user32.is_null() {
            return;
        }
        let proc = GetProcAddress(user32, b"SetWindowCompositionAttribute\0".as_ptr());
        if proc.is_null() {
            return;
        }
        let set: unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> i32 =
            std::mem::transmute(proc);
        let mut policy = AccentPolicy {
            state: ACCENT_DISABLED,
            flags: 0,
            gradient_color: 0,
            animation_id: 0,
        };
        let mut data = WindowCompositionAttribData {
            attrib: WCA_ACCENT_POLICY,
            data: (&mut policy as *mut AccentPolicy).cast(),
            size: std::mem::size_of::<AccentPolicy>(),
        };
        let _ = set(window, &mut data);
    }
}

#[cfg(windows)]
fn hwnd_of(hwnd: isize) -> HWND {
    hwnd as HWND
}

#[cfg(test)]
mod tests {
    use super::{apply_click_through_overlay_styles, set_overlay_rect, set_overlay_visible};

    #[test]
    fn null_hwnd_overlay_helpers_do_not_panic() {
        assert!(!apply_click_through_overlay_styles(0));
        set_overlay_rect(0, 10, 20, 1920, 1080, true);
        set_overlay_rect(0, 0, 0, 0, 0, false);
        set_overlay_visible(0, true);
        set_overlay_visible(0, false);
    }

    /// Referenced so the Win32 entry points are part of the test binary.
    #[cfg(windows)]
    #[test]
    fn cfg_windows_overlay_symbols_compile() {
        let _apply: fn(isize) -> bool = apply_click_through_overlay_styles;
        let _move: fn(isize, i32, i32, i32, i32, bool) = set_overlay_rect;
        let _show: fn(isize, bool) = set_overlay_visible;
        assert!(!apply_click_through_overlay_styles(0));
    }
}
