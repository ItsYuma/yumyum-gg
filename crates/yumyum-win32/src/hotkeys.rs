//! Global hotkeys and Tab-hold sampling on a dedicated thread.
//!
//! `RegisterHotKey` covers the toggle chords. Tab is observed with
//! `GetAsyncKeyState` so the game still receives the scoreboard key.
//! The thread blocks in `MsgWaitForMultipleObjects` (no spin). It wakes every
//! 16ms only while League is focused and hold-tab is enabled.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
#[cfg(windows)]
use std::time::Instant;

use yumyum_core::{AppHotkey, HotkeyChord};

const MOD_ALT_BIT: u32 = 0x0001;
const MOD_CONTROL_BIT: u32 = 0x0002;
const MOD_SHIFT_BIT: u32 = 0x0004;
const MOD_NOREPEAT_BIT: u32 = 0x4000;

/// Maps a chord to `(modifiers | MOD_NOREPEAT, virtual key)`.
pub fn chord_to_win32(chord: &HotkeyChord) -> (u32, u32) {
    let mut modifiers = MOD_NOREPEAT_BIT;
    if chord.alt {
        modifiers |= MOD_ALT_BIT;
    }
    if chord.ctrl {
        modifiers |= MOD_CONTROL_BIT;
    }
    if chord.shift {
        modifiers |= MOD_SHIFT_BIT;
    }
    let vk = u32::from(u8::try_from(chord.key.to_ascii_uppercase()).unwrap_or(b'L'));
    (modifiers, vk)
}

#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{FALSE, GetLastError, POINT, WAIT_FAILED, WAIT_TIMEOUT},
    System::Threading::{GetCurrentThreadId, INFINITE},
    UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
            UnregisterHotKey, VK_TAB,
        },
        WindowsAndMessaging::{
            MSG, MsgWaitForMultipleObjects, PM_NOREMOVE, PM_REMOVE, PeekMessageW,
            PostThreadMessageW, QS_ALLINPUT, WM_HOTKEY, WM_NULL, WM_QUIT, WM_USER,
        },
    },
};

#[cfg(windows)]
const HOTKEY_GOLD: i32 = 1;
#[cfg(windows)]
const HOTKEY_BUILD: i32 = 2;
#[cfg(windows)]
const HOTKEY_MAIN: i32 = 3;
#[cfg(windows)]
const HOTKEY_LIVE: i32 = 4;
const TAB_POLL_MS: u32 = 16;
/// Win32 `INFINITE` wait. Sampling uses [`TAB_POLL_MS`] instead.
const IDLE_WAIT_MS: u32 = 0xFFFF_FFFF;

#[cfg(windows)]
const _: () = assert!(IDLE_WAIT_MS == INFINITE);

struct ListenerState {
    stop: AtomicBool,
    thread_id: AtomicU32,
}

/// Stops the hotkey thread on [`stop`](HotkeyHandle::stop) or drop.
///
/// The handle is `Sync`, so [`notify`](HotkeyHandle::notify) can run from the
/// thread that flips `is_league_focused` or `hold_enabled`.
#[must_use = "dropping the handle unregisters hotkeys and joins the listener"]
#[derive(Clone)]
pub struct HotkeyWake {
    state: Arc<ListenerState>,
    thread: thread::Thread,
}

impl HotkeyWake {
    pub fn notify(&self) {
        if self.state.stop.load(Ordering::Acquire) {
            return;
        }
        let tid = self.state.thread_id.load(Ordering::Acquire);
        #[cfg(windows)]
        if tid != 0 && !self.state.stop.load(Ordering::Acquire) {
            unsafe {
                PostThreadMessageW(tid, WM_NULL, 0, 0);
            }
        }
        #[cfg(not(windows))]
        let _ = tid;
        self.thread.unpark();
    }
}

pub struct HotkeyHandle {
    state: Arc<ListenerState>,
    thread: Mutex<Option<JoinHandle<()>>>,
    wake: HotkeyWake,
}

impl HotkeyHandle {
    /// Wakes an idle listener so it re-reads the focus and hold flags.
    ///
    /// While tab sampling is off the thread waits with `INFINITE` (~0% CPU).
    /// Call this after storing either flag. A registered hotkey also wakes it.
    pub fn notify(&self) {
        self.wake.notify();
    }

    pub fn wake(&self) -> HotkeyWake {
        self.wake.clone()
    }

    /// Unregisters hotkeys, posts `WM_QUIT`, and joins the listener.
    ///
    /// Safe to call more than once. Do not call it from `on_hotkey`; that
    /// callback runs on this thread.
    pub fn stop(&self) {
        self.state.stop.store(true, Ordering::Release);
        if self.thread.lock().unwrap().is_none() {
            return;
        }
        #[cfg(windows)]
        self.signal_quit();
        let handle = self.thread.lock().unwrap().take();
        if let Some(handle) = handle {
            handle.thread().unpark();
            let _ = handle.join();
        }
        self.state.thread_id.store(0, Ordering::Release);
    }

    #[cfg(windows)]
    fn signal_quit(&self) {
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            let tid = self.state.thread_id.load(Ordering::Acquire);
            if tid != 0 {
                unsafe {
                    PostThreadMessageW(tid, WM_QUIT, 0, 0);
                }
                return;
            }
            let finished = self
                .thread
                .lock()
                .unwrap()
                .as_ref()
                .is_none_or(|handle| handle.is_finished());
            if finished || Instant::now() >= deadline {
                return;
            }
            thread::sleep(Duration::from_millis(1));
        }
    }
}

impl Drop for HotkeyHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Registers `Ctrl+G`, `Ctrl+K`, `Ctrl+Shift+Y`, and the Live overlay chord.
///
/// The live chord defaults to `Ctrl+Shift+L`. Replace the mutex value and call
/// [`HotkeyHandle::notify`] to re-register it. `Alt+X` is rejected before it
/// is stored. After storing focus or hold flags, call [`HotkeyHandle::notify`]
/// so an idle listener (blocked with `INFINITE`) wakes and starts the 16ms cadence.
pub fn spawn_hotkey_listener(
    is_league_focused: Arc<AtomicBool>,
    hold_enabled: Arc<AtomicBool>,
    on_hotkey: impl Fn(AppHotkey) + Send + 'static,
) -> HotkeyHandle {
    spawn_hotkey_listener_with(
        is_league_focused,
        hold_enabled,
        Arc::new(Mutex::new(HotkeyChord::default())),
        on_hotkey,
    )
}

/// Same as [`spawn_hotkey_listener`] with a shared Live overlay chord.
pub fn spawn_hotkey_listener_with(
    is_league_focused: Arc<AtomicBool>,
    hold_enabled: Arc<AtomicBool>,
    live_chord: Arc<Mutex<HotkeyChord>>,
    on_hotkey: impl Fn(AppHotkey) + Send + 'static,
) -> HotkeyHandle {
    let state = Arc::new(ListenerState {
        stop: AtomicBool::new(false),
        thread_id: AtomicU32::new(0),
    });
    let state_thread = Arc::clone(&state);
    let thread = thread::Builder::new()
        .name("yumyum-hotkeys".to_owned())
        .spawn(move || {
            run_listener(
                state_thread,
                is_league_focused,
                hold_enabled,
                live_chord,
                on_hotkey,
            )
        })
        .expect("spawn hotkey listener");
    let wake = HotkeyWake {
        state: Arc::clone(&state),
        thread: thread.thread().clone(),
    };
    HotkeyHandle {
        state,
        thread: Mutex::new(Some(thread)),
        wake,
    }
}

/// Stores a validated chord where the listener will read it on the next wake.
pub fn publish_live_chord(
    slot: &Mutex<HotkeyChord>,
    chord: HotkeyChord,
) -> Result<HotkeyChord, yumyum_core::HotkeyReject> {
    let chord = chord.validate()?;
    *slot.lock().unwrap_or_else(|error| error.into_inner()) = chord.clone();
    Ok(chord)
}

#[cfg(windows)]
fn run_listener<F>(
    state: Arc<ListenerState>,
    is_league_focused: Arc<AtomicBool>,
    hold_enabled: Arc<AtomicBool>,
    live_chord: Arc<Mutex<HotkeyChord>>,
    on_hotkey: F,
) where
    F: Fn(AppHotkey) + Send + 'static,
{
    publish_thread_queue(&state);
    if state.stop.load(Ordering::Acquire) {
        return;
    }
    let _registered = RegisteredHotkeys::install();
    if state.stop.load(Ordering::Acquire) {
        return;
    }

    let mut tab = TabKeyState::default();
    let mut live = HoldKeyState::default();
    let mut registered_live = HotkeyChord::default();
    sync_live_hotkey(&live_chord, &mut registered_live);
    loop {
        if state.stop.load(Ordering::Acquire) {
            break;
        }
        sync_live_hotkey(&live_chord, &mut registered_live);
        let sample_tab =
            is_league_focused.load(Ordering::Relaxed) && hold_enabled.load(Ordering::Relaxed);
        // Idle: block until a hotkey, notify, or WM_QUIT. No timer, no spin.
        // Sampling: TAB_POLL_MS while Tab hold is active, or while the live chord is down.
        let wait = ListenerWaitMode::from_flags(sample_tab, live.is_held());
        let timeout = wait.timeout_ms();
        let wake =
            unsafe { MsgWaitForMultipleObjects(0, std::ptr::null(), FALSE, timeout, QS_ALLINPUT) };
        if state.stop.load(Ordering::Acquire) {
            break;
        }

        let mut quit = false;
        let mut drained = false;
        if wake != WAIT_TIMEOUT && wake != WAIT_FAILED {
            let outcome = drain_messages(&on_hotkey, &mut live);
            quit = outcome.quit;
            drained = outcome.drained;
        }
        if live.is_held() {
            let chord = live_chord.lock().unwrap().clone();
            if let Some(edge) = live.poll_release(chord_held(&chord)) {
                on_hotkey(edge);
            }
        }
        if quit || state.stop.load(Ordering::Acquire) {
            break;
        }
        // A wake mask with no queued message must not tight-loop.
        if wake == WAIT_FAILED || (wake != WAIT_TIMEOUT && !drained) {
            thread::sleep(Duration::from_millis(15));
        }

        sample_tab_edge(&is_league_focused, &hold_enabled, &mut tab, &on_hotkey);
    }
}

#[cfg(not(windows))]
fn run_listener<F>(
    state: Arc<ListenerState>,
    _is_league_focused: Arc<AtomicBool>,
    _hold_enabled: Arc<AtomicBool>,
    _live_chord: Arc<Mutex<HotkeyChord>>,
    _on_hotkey: F,
) where
    F: Fn(AppHotkey) + Send + 'static,
{
    while !state.stop.load(Ordering::Acquire) {
        thread::park_timeout(Duration::from_millis(500));
    }
}

#[cfg(windows)]
fn publish_thread_queue(state: &ListenerState) {
    unsafe {
        // PeekMessage creates this thread's queue before any other thread posts.
        let mut msg = empty_msg();
        PeekMessageW(
            &mut msg,
            std::ptr::null_mut(),
            WM_USER,
            WM_USER,
            PM_NOREMOVE,
        );
        state
            .thread_id
            .store(GetCurrentThreadId(), Ordering::Release);
    }
}

#[cfg(windows)]
struct Drain {
    quit: bool,
    drained: bool,
}

#[cfg(windows)]
fn drain_messages(on_hotkey: &impl Fn(AppHotkey), live: &mut HoldKeyState) -> Drain {
    let mut quit = false;
    let mut drained = false;
    loop {
        let mut msg = empty_msg();
        if unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) } == 0 {
            break;
        }
        drained = true;
        match msg.message {
            WM_QUIT => quit = true,
            WM_HOTKEY if msg.wParam as i32 == HOTKEY_LIVE => {
                if let Some(edge) = live.press() {
                    on_hotkey(edge);
                }
            }
            WM_HOTKEY => dispatch_hotkey(msg.wParam, on_hotkey),
            _ => {}
        }
    }
    Drain { quit, drained }
}

#[cfg(windows)]
fn sync_live_hotkey(config: &Mutex<HotkeyChord>, registered: &mut HotkeyChord) {
    let next = config.lock().unwrap().clone();
    if next == *registered {
        return;
    }
    unsafe {
        UnregisterHotKey(std::ptr::null_mut(), HOTKEY_LIVE);
    }
    let (modifiers, vk) = chord_to_win32(&next);
    register(HOTKEY_LIVE, modifiers, vk, &next.display());
    *registered = next;
}

#[cfg(windows)]
fn chord_held(chord: &HotkeyChord) -> bool {
    let (_modifiers, vk) = chord_to_win32(chord);
    let key_down = unsafe { GetAsyncKeyState(vk as i32) } < 0;
    let ctrl_ok = !chord.ctrl || unsafe { GetAsyncKeyState(0x11) } < 0;
    let shift_ok = !chord.shift || unsafe { GetAsyncKeyState(0x10) } < 0;
    let alt_ok = !chord.alt || unsafe { GetAsyncKeyState(0x12) } < 0;
    key_down && ctrl_ok && shift_ok && alt_ok
}

#[cfg(windows)]
fn dispatch_hotkey(id: usize, on_hotkey: &impl Fn(AppHotkey)) {
    let hotkey = match id as i32 {
        HOTKEY_GOLD => AppHotkey::ToggleGoldDiff,
        HOTKEY_BUILD => AppHotkey::ToggleBuildOverlay,
        HOTKEY_MAIN => AppHotkey::ToggleMainWindow,
        _ => return,
    };
    on_hotkey(hotkey);
}

#[cfg(windows)]
fn sample_tab_edge(
    is_league_focused: &AtomicBool,
    hold_enabled: &AtomicBool,
    tab: &mut TabKeyState,
    on_hotkey: &impl Fn(AppHotkey),
) {
    let sampling_enabled =
        is_league_focused.load(Ordering::Relaxed) && hold_enabled.load(Ordering::Relaxed);
    let raw_key_down = sampling_enabled && unsafe { GetAsyncKeyState(i32::from(VK_TAB)) } < 0;
    if let Some(edge) = tab.step(sampling_enabled, raw_key_down) {
        on_hotkey(edge);
    }
}

#[cfg(windows)]
fn empty_msg() -> MSG {
    MSG {
        hwnd: std::ptr::null_mut(),
        message: 0,
        wParam: 0,
        lParam: 0,
        time: 0,
        pt: POINT { x: 0, y: 0 },
    }
}

#[cfg(windows)]
struct RegisteredHotkeys;

#[cfg(windows)]
impl RegisteredHotkeys {
    fn install() -> Self {
        // MOD_NOREPEAT: holding the chord must not toggle every repeat.
        // Tab is not registered; GetAsyncKeyState leaves it for the game.
        register(
            HOTKEY_GOLD,
            MOD_CONTROL | MOD_NOREPEAT,
            u32::from(b'G'),
            "Ctrl+G",
        );
        register(
            HOTKEY_BUILD,
            MOD_CONTROL | MOD_NOREPEAT,
            u32::from(b'K'),
            "Ctrl+K",
        );
        register(
            HOTKEY_MAIN,
            MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
            u32::from(b'Y'),
            "Ctrl+Shift+Y",
        );
        register(
            HOTKEY_LIVE,
            MOD_CONTROL | MOD_SHIFT | MOD_NOREPEAT,
            u32::from(b'L'),
            "Ctrl+Shift+L",
        );
        Self
    }
}

#[cfg(windows)]
impl Drop for RegisteredHotkeys {
    fn drop(&mut self) {
        unsafe {
            UnregisterHotKey(std::ptr::null_mut(), HOTKEY_GOLD);
            UnregisterHotKey(std::ptr::null_mut(), HOTKEY_BUILD);
            UnregisterHotKey(std::ptr::null_mut(), HOTKEY_MAIN);
            UnregisterHotKey(std::ptr::null_mut(), HOTKEY_LIVE);
        }
    }
}

#[cfg(windows)]
fn register(id: i32, modifiers: u32, vk: u32, chord: &str) {
    unsafe {
        if RegisterHotKey(std::ptr::null_mut(), id, modifiers, vk) == 0 {
            let error = GetLastError();
            tracing::warn!(id, error, chord, "RegisterHotKey failed");
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TabKeyState {
    #[default]
    Released,
    Held,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl TabKeyState {
    fn step(&mut self, sampling_enabled: bool, raw_key_down: bool) -> Option<AppHotkey> {
        if !sampling_enabled {
            return match self {
                Self::Held => {
                    *self = Self::Released;
                    Some(AppHotkey::HoldTabUp)
                }
                Self::Released => None,
            };
        }
        let was_held = matches!(*self, Self::Held);
        let edge = tab_transition(was_held, raw_key_down);
        if edge.is_some() {
            *self = if raw_key_down {
                Self::Held
            } else {
                Self::Released
            };
        }
        edge
    }
}

/// Live overlay chord. Down arrives from `WM_HOTKEY`; up is polled because
/// `RegisterHotKey` does not report key release.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum HoldKeyState {
    #[default]
    Released,
    Held,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl HoldKeyState {
    fn is_held(self) -> bool {
        matches!(self, Self::Held)
    }

    fn press(&mut self) -> Option<AppHotkey> {
        match self {
            Self::Released => {
                *self = Self::Held;
                Some(AppHotkey::LiveOverlayDown)
            }
            Self::Held => None,
        }
    }

    fn poll_release(&mut self, still_down: bool) -> Option<AppHotkey> {
        match (*self, still_down) {
            (Self::Held, false) => {
                *self = Self::Released;
                Some(AppHotkey::LiveOverlayUp)
            }
            (Self::Released, _) | (Self::Held, true) => None,
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ListenerWaitMode {
    Idle,
    /// 16ms poll while Tab sampling is on, or while the live chord is held.
    Sampling,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl ListenerWaitMode {
    fn from_flags(sample_tab: bool, live_held: bool) -> Self {
        if sample_tab || live_held {
            Self::Sampling
        } else {
            Self::Idle
        }
    }

    fn timeout_ms(self) -> u32 {
        match self {
            Self::Sampling => TAB_POLL_MS,
            Self::Idle => IDLE_WAIT_MS,
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn tab_transition(was_down: bool, is_down: bool) -> Option<AppHotkey> {
    match (was_down, is_down) {
        (false, true) => Some(AppHotkey::HoldTabDown),
        (true, false) => Some(AppHotkey::HoldTabUp),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use yumyum_core::AppHotkey;

    use super::{
        HoldKeyState, IDLE_WAIT_MS, ListenerWaitMode, TAB_POLL_MS, TabKeyState,
        spawn_hotkey_listener, tab_transition,
    };

    struct ThreadExit(Arc<AtomicBool>);

    impl Drop for ThreadExit {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    fn hotkey_test_lock() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn tab_transitions_are_edges_only() {
        assert_eq!(tab_transition(false, false), None);
        assert_eq!(tab_transition(true, true), None);
        assert_eq!(tab_transition(false, true), Some(AppHotkey::HoldTabDown));
        assert_eq!(tab_transition(true, false), Some(AppHotkey::HoldTabUp));
    }

    #[test]
    fn rebound_chord_passes_through_the_shared_slot() {
        let slot = Mutex::new(yumyum_core::HotkeyChord::default());
        let stored = super::publish_live_chord(
            &slot,
            yumyum_core::HotkeyChord {
                ctrl: true,
                shift: false,
                alt: true,
                key: 'p',
            },
        )
        .expect("chord");
        let (modifiers, vk) = super::chord_to_win32(&stored);
        let (defaults, _) = super::chord_to_win32(&yumyum_core::HotkeyChord::default());
        assert_ne!(modifiers, defaults);
        assert_eq!(vk, u32::from(b'P'));
        assert_ne!(modifiers & 0x0001, 0);
        assert_eq!(modifiers & 0x0004, 0);
        assert_eq!(slot.lock().unwrap().key, 'P');
    }

    #[test]
    fn ctrl_shift_l_maps_to_the_win32_chord() {
        let (modifiers, vk) = super::chord_to_win32(&yumyum_core::HotkeyChord::default());
        assert_eq!(vk, u32::from(b'L'));
        assert_ne!(modifiers & 0x0002, 0);
        assert_ne!(modifiers & 0x0004, 0);
        assert_eq!(modifiers & 0x0001, 0);
        assert_ne!(modifiers & 0x4000, 0);
    }

    #[test]
    fn tab_key_state_emits_edges_and_releases_when_sampling_stops() {
        let mut tab = TabKeyState::default();
        assert_eq!(tab, TabKeyState::Released);
        assert_eq!(tab.step(true, false), None);
        assert_eq!(tab, TabKeyState::Released);
        assert_eq!(tab.step(true, true), Some(AppHotkey::HoldTabDown));
        assert_eq!(tab, TabKeyState::Held);
        assert_eq!(tab.step(true, true), None);
        assert_eq!(tab.step(true, false), Some(AppHotkey::HoldTabUp));
        assert_eq!(tab, TabKeyState::Released);
        assert_eq!(tab.step(true, false), None);

        assert_eq!(tab.step(true, true), Some(AppHotkey::HoldTabDown));
        assert_eq!(tab.step(false, true), Some(AppHotkey::HoldTabUp));
        assert_eq!(tab, TabKeyState::Released);
        assert_eq!(tab.step(false, true), None);
        assert_eq!(tab.step(false, false), None);
    }

    #[test]
    fn live_hold_key_presses_once_and_releases_when_the_chord_lifts() {
        let mut live = HoldKeyState::default();
        assert_eq!(live, HoldKeyState::Released);
        assert!(!live.is_held());
        assert_eq!(live.press(), Some(AppHotkey::LiveOverlayDown));
        assert!(live.is_held());
        assert_eq!(live.press(), None);
        assert_eq!(live.poll_release(true), None);
        assert!(live.is_held());
        assert_eq!(live.poll_release(false), Some(AppHotkey::LiveOverlayUp));
        assert_eq!(live, HoldKeyState::Released);
        assert_eq!(live.poll_release(false), None);
    }

    #[test]
    fn listener_waits_forever_until_tab_sampling_or_the_live_chord_is_held() {
        assert_eq!(
            ListenerWaitMode::from_flags(false, false),
            ListenerWaitMode::Idle
        );
        assert_eq!(ListenerWaitMode::Idle.timeout_ms(), IDLE_WAIT_MS);
        assert_eq!(
            ListenerWaitMode::from_flags(true, false),
            ListenerWaitMode::Sampling
        );
        assert_eq!(
            ListenerWaitMode::from_flags(false, true),
            ListenerWaitMode::Sampling
        );
        assert_eq!(
            ListenerWaitMode::from_flags(true, true),
            ListenerWaitMode::Sampling
        );
        assert_eq!(ListenerWaitMode::Sampling.timeout_ms(), TAB_POLL_MS);
    }

    #[test]
    fn hotkey_listener_samples_tab_poll_then_joins() {
        let _lock = hotkey_test_lock();
        let exited = Arc::new(AtomicBool::new(false));
        let flag = ThreadExit(Arc::clone(&exited));
        let focused = Arc::new(AtomicBool::new(true));
        let hold = Arc::new(AtomicBool::new(true));
        let handle =
            spawn_hotkey_listener(Arc::clone(&focused), Arc::clone(&hold), move |_hotkey| {
                let _hold_flag = &flag;
            });

        // Both flags start true, so the listener is on the 16ms tab cadence.
        thread_sleep_ms(90);
        focused.store(false, Ordering::Relaxed);
        hold.store(false, Ordering::Relaxed);
        handle.notify();

        let started = Instant::now();
        handle.stop();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(
            exited.load(Ordering::Acquire),
            "hotkey thread still running after stop"
        );
        handle.stop();
    }

    #[test]
    fn hotkey_listener_drop_during_startup_joins_the_thread() {
        let _lock = hotkey_test_lock();
        let exited = Arc::new(AtomicBool::new(false));
        let flag = ThreadExit(Arc::clone(&exited));
        let handle = spawn_hotkey_listener(
            Arc::new(AtomicBool::new(false)),
            Arc::new(AtomicBool::new(false)),
            move |_hotkey| {
                let _hold_flag = &flag;
            },
        );
        drop(handle);
        assert!(
            exited.load(Ordering::Acquire),
            "hotkey thread leaked after drop"
        );
    }

    fn thread_sleep_ms(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }
}
