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
        GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOPMOST, SW_HIDE, SWP_FRAMECHANGED, SWP_HIDEWINDOW,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW,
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
        apply_click_through_overlay_styles_win32(hwnd)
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

/// Shows the overlay above other topmost windows without activating it, or hides it.
///
/// Showing uses `SetWindowPos` with `HWND_TOPMOST` and
/// `SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER`.
/// `ShowWindow(SW_SHOWNOACTIVATE)` leaves z-order alone, so a visibility-only show
/// (the hold overlay, or any overlay whose rect did not change) can stay behind
/// borderless League. Hiding uses `ShowWindow(SW_HIDE)`. A null `hwnd` does nothing.
/// The show path also reapplies a fully transparent client so DWM does not veil
/// the overlay when it becomes visible again.
pub fn set_overlay_visible(hwnd: isize, visible: bool) {
    #[cfg(windows)]
    unsafe {
        if hwnd == 0 {
            return;
        }
        let window = hwnd_of(hwnd);
        if visible {
            SetWindowPos(window, HWND_TOPMOST, 0, 0, 0, 0, overlay_show_pos_flags());
            make_client_fully_transparent(window);
        } else {
            ShowWindow(window, SW_HIDE);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, visible);
    }
}

/// Re-asserts `HWND_TOPMOST` on an already-visible overlay.
///
/// Uses `SetWindowPos` with
/// `SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER` and without
/// `SWP_SHOWWINDOW`, so a hidden overlay stays hidden and League keeps focus.
/// A null `hwnd` does nothing.
pub fn reassert_overlay_topmost(hwnd: isize) {
    #[cfg(windows)]
    unsafe {
        if hwnd == 0 {
            return;
        }
        SetWindowPos(
            hwnd_of(hwnd),
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            overlay_reassert_pos_flags(),
        );
    }
    #[cfg(not(windows))]
    {
        let _ = hwnd;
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
        let user32 = GetModuleHandleA(c"user32.dll".as_ptr().cast());
        if user32.is_null() {
            return;
        }
        let proc = GetProcAddress(user32, c"SetWindowCompositionAttribute".as_ptr().cast());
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

/// Show flags: topmost, visible, no focus, no move, no resize, owner z-order unchanged.
#[cfg(windows)]
fn overlay_show_pos_flags() -> u32 {
    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW | SWP_NOOWNERZORDER
}

/// Z-order-only flags. `SWP_SHOWWINDOW` is omitted so hidden overlays stay hidden.
#[cfg(windows)]
fn overlay_reassert_pos_flags() -> u32 {
    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER
}

#[cfg(test)]
mod tests {
    use super::{
        apply_click_through_overlay_styles, reassert_overlay_topmost, set_overlay_rect,
        set_overlay_visible,
    };

    #[test]
    fn null_hwnd_overlay_helpers_do_not_panic() {
        assert!(!apply_click_through_overlay_styles(0));
        set_overlay_rect(0, 10, 20, 1920, 1080, true);
        set_overlay_rect(0, 0, 0, 0, 0, false);
        set_overlay_visible(0, true);
        set_overlay_visible(0, false);
        reassert_overlay_topmost(0);
    }

    /// Referenced so the Win32 entry points are part of the test binary.
    #[cfg(windows)]
    #[test]
    fn cfg_windows_overlay_symbols_compile() {
        let _apply: fn(isize) -> bool = apply_click_through_overlay_styles;
        let _move: fn(isize, i32, i32, i32, i32, bool) = set_overlay_rect;
        let _show: fn(isize, bool) = set_overlay_visible;
        let _reassert: fn(isize) = reassert_overlay_topmost;
        assert!(!apply_click_through_overlay_styles(0));
    }

    #[cfg(windows)]
    #[test]
    fn show_and_reassert_flags_never_activate_move_or_resize() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
            SWP_SHOWWINDOW,
        };

        let show = super::overlay_show_pos_flags();
        let reassert = super::overlay_reassert_pos_flags();
        for flags in [show, reassert] {
            assert_ne!(flags & SWP_NOACTIVATE, 0);
            assert_ne!(flags & SWP_NOMOVE, 0);
            assert_ne!(flags & SWP_NOSIZE, 0);
            assert_ne!(flags & SWP_NOOWNERZORDER, 0);
            assert_eq!(flags & SWP_HIDEWINDOW, 0);
        }
        assert_ne!(show & SWP_SHOWWINDOW, 0);
        assert_eq!(reassert & SWP_SHOWWINDOW, 0);
    }
}
