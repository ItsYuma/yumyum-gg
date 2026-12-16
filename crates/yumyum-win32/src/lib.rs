//! Windows platform integration for YumYum.gg.
//!
//! Transparent click-through overlays, League window tracking, and global
//! hotkeys via `windows-sys` only. Non-Windows targets compile the same API
//! as no-ops so the crate stays portable.

mod dialog;
mod hotkeys;
mod league_window;
mod overlay;

pub use dialog::{open_draft_matrix_file, show_error_dialog};
pub use hotkeys::{
    HotkeyHandle, HotkeyWake, chord_to_win32, publish_live_chord, spawn_hotkey_listener,
    spawn_hotkey_listener_with,
};
pub use league_window::{
    TrackerHandle, find_league_game_window, is_league_window_topmost, spawn_league_window_tracker,
};
pub use overlay::{
    apply_click_through_overlay_styles, reassert_overlay_topmost, set_overlay_rect,
    set_overlay_visible,
};
