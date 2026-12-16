//! League of Legends game-window tracker.
//!
//! Polls with `FindWindowW` on a dedicated thread. The callback runs only when
//! the rect actually changes, so a missing or idle game costs ~0% CPU.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use yumyum_core::LeagueWindowRect;

#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    UI::WindowsAndMessaging::{
        FindWindowW, GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, IsIconic,
        IsWindowVisible, WS_EX_TOPMOST,
    },
};

/// Sleep while no game window is open.
const POLL_WHEN_ABSENT_MS: u64 = 500;
/// Sleep while a usable game window exists.
const POLL_WHEN_PRESENT_MS: u64 = 250;
#[cfg_attr(not(windows), allow(dead_code))]
const MIN_EDGE: i32 = 200;

#[cfg(windows)]
const fn utf16<const N: usize>(ascii: &[u8; N]) -> [u16; N] {
    let mut out = [0u16; N];
    let mut index = 0;
    while index < N {
        out[index] = ascii[index] as u16;
        index += 1;
    }
    out
}

#[cfg(windows)]
static RIOT_CLASS: [u16; b"RiotWindowClass\0".len()] = utf16(b"RiotWindowClass\0");

#[cfg(windows)]
static LEAGUE_TITLE: [u16; b"League of Legends (TM) Client\0".len()] =
    utf16(b"League of Legends (TM) Client\0");

/// Stops the tracker thread on [`stop`](TrackerHandle::stop) or drop.
#[must_use = "dropping the handle stops the league window tracker"]
pub struct TrackerHandle {
    cancel: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl TrackerHandle {
    /// Signals the tracker thread and joins it.
    ///
    /// Safe to call more than once. Do not call it from the `on_change`
    /// callback; that callback runs on this thread.
    pub fn stop(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            handle.thread().unpark();
            let _ = handle.join();
        }
    }
}

impl Drop for TrackerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Locates the League game window, ignoring minimized and tiny windows.
///
/// Tries class `"RiotWindowClass"` with title `"League of Legends (TM) Client"`,
/// then class alone so localized clients still match. Returns `None` when the
/// window is missing, hidden, minimized, or not larger than 200×200.
pub fn find_league_game_window() -> Option<LeagueWindowRect> {
    #[cfg(windows)]
    {
        find_league_game_window_win32()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Whether the League game window is visible, restored, and `WS_EX_TOPMOST`.
///
/// Borderless windowed League carries that extended style. A missing, hidden,
/// minimized, or ordinary windowed client returns false. This only reads the
/// window style; it does not activate or focus the game.
pub fn is_league_window_topmost() -> bool {
    #[cfg(windows)]
    {
        is_league_window_topmost_win32()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Style-bit half of [`is_league_window_topmost`], with no Win32 calls.
///
/// `topmost_flag` is `WS_EX_TOPMOST` (`0x00000008`). The window must exist, be
/// visible, and not be iconic.
fn league_window_is_topmost(
    present: bool,
    visible: bool,
    iconic: bool,
    exstyle: isize,
    topmost_flag: u32,
) -> bool {
    present && visible && !iconic && ((exstyle as u32) & topmost_flag) != 0
}

/// Polls the League window on a dedicated thread.
///
/// Sleeps 500ms when no usable window exists and 250ms when one does.
/// `on_change` runs only when the `Option<LeagueWindowRect>` value changes
/// (including the first sample). `park_timeout` is that sleep, and [`stop`](TrackerHandle::stop)
/// unparks it so shutdown does not wait out the interval.
pub fn spawn_league_window_tracker(
    on_change: impl Fn(Option<LeagueWindowRect>) + Send + 'static,
) -> TrackerHandle {
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_thread = Arc::clone(&cancel);
    let thread = thread::Builder::new()
        .name("yumyum-league-tracker".to_owned())
        .spawn(move || tracker_loop(cancel_thread, on_change))
        .expect("spawn league window tracker");
    TrackerHandle {
        cancel,
        thread: Some(thread),
    }
}

fn tracker_loop(cancel: Arc<AtomicBool>, on_change: impl Fn(Option<LeagueWindowRect>)) {
    let mut sample = TrackerSampleState::default();
    while !cancel.load(Ordering::Acquire) {
        let current = find_league_game_window();
        if sample.observe(current) {
            on_change(current);
        }
        if cancel.load(Ordering::Acquire) {
            break;
        }
        thread::park_timeout(sample.poll_interval());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TrackerSampleState {
    #[default]
    Unprimed,
    Absent,
    Present(LeagueWindowRect),
}

impl TrackerSampleState {
    /// Returns whether `current` differs from the last observation.
    /// The first sample is always a change, including `Unprimed` to `Absent`.
    fn observe(&mut self, current: Option<LeagueWindowRect>) -> bool {
        let next = match current {
            Some(rect) => Self::Present(rect),
            None => Self::Absent,
        };
        if *self == next {
            false
        } else {
            *self = next;
            true
        }
    }

    fn poll_interval(&self) -> Duration {
        match self {
            Self::Present(_) => Duration::from_millis(POLL_WHEN_PRESENT_MS),
            Self::Unprimed | Self::Absent => Duration::from_millis(POLL_WHEN_ABSENT_MS),
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn usable_league_rect(
    visible: bool,
    iconic: bool,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    is_foreground: bool,
) -> Option<LeagueWindowRect> {
    if !visible || iconic {
        return None;
    }
    let width = right.saturating_sub(left);
    let height = bottom.saturating_sub(top);
    if width <= MIN_EDGE || height <= MIN_EDGE {
        return None;
    }
    Some(LeagueWindowRect {
        left,
        top,
        width,
        height,
        is_foreground,
    })
}

#[cfg(windows)]
fn find_league_game_window_win32() -> Option<LeagueWindowRect> {
    unsafe {
        let hwnd = find_league_hwnd();
        if hwnd.is_null() {
            return None;
        }
        let visible = IsWindowVisible(hwnd) != 0;
        let iconic = IsIconic(hwnd) != 0;
        if !visible || iconic {
            return None;
        }
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return None;
        }
        let is_foreground = GetForegroundWindow() == hwnd;
        usable_league_rect(
            true,
            false,
            rect.left,
            rect.top,
            rect.right,
            rect.bottom,
            is_foreground,
        )
    }
}

#[cfg(windows)]
fn is_league_window_topmost_win32() -> bool {
    unsafe {
        let hwnd = find_league_hwnd();
        if hwnd.is_null() {
            return league_window_is_topmost(false, false, false, 0, WS_EX_TOPMOST);
        }
        league_window_is_topmost(
            true,
            IsWindowVisible(hwnd) != 0,
            IsIconic(hwnd) != 0,
            GetWindowLongPtrW(hwnd, GWL_EXSTYLE),
            WS_EX_TOPMOST,
        )
    }
}

#[cfg(windows)]
fn find_league_hwnd() -> HWND {
    unsafe {
        let titled = FindWindowW(RIOT_CLASS.as_ptr(), LEAGUE_TITLE.as_ptr());
        if !titled.is_null() {
            return titled;
        }
        // Localized clients keep RiotWindowClass but translate the title.
        FindWindowW(RIOT_CLASS.as_ptr(), std::ptr::null())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use yumyum_core::LeagueWindowRect;

    use super::{
        POLL_WHEN_ABSENT_MS, POLL_WHEN_PRESENT_MS, TrackerSampleState, find_league_game_window,
        is_league_window_topmost, league_window_is_topmost, spawn_league_window_tracker,
        usable_league_rect,
    };

    struct ThreadExit(Arc<AtomicBool>);

    impl Drop for ThreadExit {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    #[test]
    fn league_window_is_topmost_requires_a_visible_restored_window_with_the_style_bit() {
        const TOPMOST: u32 = 0x0000_0008;
        const LAYERED: isize = 0x0008_0000;

        assert!(league_window_is_topmost(
            true,
            true,
            false,
            TOPMOST as isize,
            TOPMOST
        ));
        assert!(league_window_is_topmost(
            true,
            true,
            false,
            LAYERED | TOPMOST as isize,
            TOPMOST
        ));
        assert!(!league_window_is_topmost(
            false,
            true,
            false,
            TOPMOST as isize,
            TOPMOST
        ));
        assert!(!league_window_is_topmost(
            true,
            false,
            false,
            TOPMOST as isize,
            TOPMOST
        ));
        assert!(!league_window_is_topmost(
            true,
            true,
            true,
            TOPMOST as isize,
            TOPMOST
        ));
        assert!(!league_window_is_topmost(true, true, false, 0, TOPMOST));
        assert!(!league_window_is_topmost(
            true, true, false, LAYERED, TOPMOST
        ));
        assert!(!league_window_is_topmost(
            true,
            true,
            false,
            TOPMOST as isize,
            0
        ));
    }

    #[cfg(windows)]
    #[test]
    fn windows_topmost_flag_matches_the_style_bit() {
        use windows_sys::Win32::UI::WindowsAndMessaging::WS_EX_TOPMOST;

        assert_eq!(WS_EX_TOPMOST, 0x0000_0008);
        assert!(league_window_is_topmost(
            true,
            true,
            false,
            WS_EX_TOPMOST as isize,
            WS_EX_TOPMOST,
        ));
    }

    #[test]
    fn is_league_window_topmost_handles_absent_window() {
        let topmost = is_league_window_topmost();
        if find_league_game_window().is_none() {
            assert!(
                !topmost,
                "a missing, hidden, or minimized League window is not topmost"
            );
        }
    }

    #[test]
    fn find_league_game_window_handles_absent_window() {
        match find_league_game_window() {
            None => {}
            Some(rect) => {
                assert!(rect.width > 200, "width {}", rect.width);
                assert!(rect.height > 200, "height {}", rect.height);
            }
        }
    }

    #[test]
    fn usable_league_rect_rejects_hidden_minimized_and_tiny_windows() {
        assert!(usable_league_rect(false, false, 0, 0, 800, 600, false).is_none());
        assert!(usable_league_rect(true, true, 0, 0, 800, 600, false).is_none());
        assert!(usable_league_rect(true, false, 0, 0, 200, 600, false).is_none());
        assert!(usable_league_rect(true, false, 0, 0, 800, 200, true).is_none());
        assert!(usable_league_rect(true, false, 10, 20, 210, 220, false).is_none());

        let rect = usable_league_rect(true, false, 10, 20, 211, 221, true).unwrap();
        assert_eq!(
            rect,
            LeagueWindowRect {
                left: 10,
                top: 20,
                width: 201,
                height: 201,
                is_foreground: true,
            }
        );

        let offscreen = usable_league_rect(true, false, -1920, 0, -100, 1080, false).unwrap();
        assert_eq!(offscreen.left, -1920);
        assert_eq!(offscreen.width, 1820);
        assert!(!offscreen.is_foreground);
    }

    #[test]
    fn samples_emit_only_when_the_rect_changes() {
        let mut sample = TrackerSampleState::default();
        assert_eq!(sample, TrackerSampleState::Unprimed);
        assert_eq!(
            sample.poll_interval(),
            Duration::from_millis(POLL_WHEN_ABSENT_MS)
        );
        assert!(sample.observe(None));
        assert_eq!(sample, TrackerSampleState::Absent);
        assert!(!sample.observe(None));
        assert_eq!(
            sample.poll_interval(),
            Duration::from_millis(POLL_WHEN_ABSENT_MS)
        );

        let visible = LeagueWindowRect {
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
            is_foreground: false,
        };
        assert!(sample.observe(Some(visible)));
        assert_eq!(sample, TrackerSampleState::Present(visible));
        assert_eq!(
            sample.poll_interval(),
            Duration::from_millis(POLL_WHEN_PRESENT_MS)
        );
        assert!(!sample.observe(Some(visible)));

        let focused = LeagueWindowRect {
            is_foreground: true,
            ..visible
        };
        assert!(sample.observe(Some(focused)));
        assert_eq!(sample, TrackerSampleState::Present(focused));
        assert_eq!(
            sample.poll_interval(),
            Duration::from_millis(POLL_WHEN_PRESENT_MS)
        );
        assert!(sample.observe(None));
        assert_eq!(sample, TrackerSampleState::Absent);
        assert!(!sample.observe(None));

        let mut unprimed = TrackerSampleState::Unprimed;
        assert!(unprimed.observe(Some(visible)));
        assert_eq!(unprimed, TrackerSampleState::Present(visible));
        assert_eq!(
            unprimed.poll_interval(),
            Duration::from_millis(POLL_WHEN_PRESENT_MS)
        );
    }

    #[test]
    fn tracker_publishes_initial_sample_and_joins_on_stop() {
        let (tx, rx) = mpsc::channel();
        let exited = Arc::new(AtomicBool::new(false));
        let flag = ThreadExit(Arc::clone(&exited));
        let mut handle = spawn_league_window_tracker(move |rect| {
            let _hold = &flag;
            let _ = tx.send(rect);
        });

        let sample = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("tracker publishes an initial sample");
        if let Some(rect) = sample {
            assert!(rect.width > 200);
            assert!(rect.height > 200);
        }

        let started = Instant::now();
        handle.stop();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(
            exited.load(Ordering::Acquire),
            "tracker thread still running after stop"
        );
        handle.stop();
    }

    #[test]
    fn tracker_drop_during_startup_joins_the_thread() {
        let exited = Arc::new(AtomicBool::new(false));
        let flag = ThreadExit(Arc::clone(&exited));
        let handle = spawn_league_window_tracker(move |_rect| {
            let _hold = &flag;
        });
        drop(handle);
        assert!(
            exited.load(Ordering::Acquire),
            "tracker thread leaked after drop"
        );
    }
}
