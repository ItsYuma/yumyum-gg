//! Win32 transparent click-through overlay helpers.
//!
//! Styles and show/move calls never activate the window, so League of Legends
//! keeps keyboard focus.

#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{GetLastError, HWND, SetLastError},
    UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOPMOST, LWA_ALPHA, SW_HIDE, SW_SHOWNOACTIVATE,
        SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
        SWP_NOSIZE, SWP_SHOWWINDOW, SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos,
        ShowWindow, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_EX_TRANSPARENT,
    },
};

/// Applies layered, click-through, no-activate extended styles and pins the
/// window topmost without focusing it.
///
/// Uses `GetWindowLongPtrW` / `SetWindowLongPtrW` (`GWL_EXSTYLE`) for
/// `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW |
/// WS_EX_TOPMOST`, then `SetWindowPos` with `SWP_NOACTIVATE` so League keeps
/// focus. Returns false when `hwnd` is not a live window.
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
        SetWindowPos(hwnd_of(hwnd), HWND_TOPMOST, x, y, w, h, flags);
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
        let extras =
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST;
        let style = current | extras as isize;
        SetLastError(0);
        if SetWindowLongPtrW(window, GWL_EXSTYLE, style) == 0 && GetLastError() != 0 {
            return false;
        }
        // Ensure a newly layered DirectComposition window is never stuck at alpha 0.
        let _ = SetLayeredWindowAttributes(window, 0, 255, LWA_ALPHA);
        let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED;
        SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, flags) != 0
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
