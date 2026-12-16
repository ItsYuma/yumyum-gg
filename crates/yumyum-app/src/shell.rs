//! Desktop window lifecycle.
//!
//! The main window is a normal GPUI surface. The overlay windows are borderless
//! popups: click-through, non-activating, and repositioned only when the League
//! window rect or HUD calibration changes. Entering a match drops the main window
//! so its GPU surface goes away; End of Game, a return to idle, or Ctrl+Shift+Y
//! brings it back.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::Duration;

use gpui::{
    App, Bounds, Context, Entity, Global, Point, Subscription, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, prelude::*, px, size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use yumyum_core::GameflowPhase;
use yumyum_win32::{
    HotkeyHandle, TrackerHandle, apply_click_through_overlay_styles, is_league_window_topmost,
    reassert_overlay_topmost, set_overlay_rect, set_overlay_visible,
};

use crate::overlay_layout::{OverlayCalibration, OverlayFrame, overlay_frames};
use crate::state::{AppEvent, AppState, should_hibernate, should_restore_main};
use crate::ui::{
    BENCHMARK_OVERLAY_HEIGHT, BENCHMARK_OVERLAY_WIDTH, BUILD_OVERLAY_HEIGHT, BUILD_OVERLAY_WIDTH,
    BenchmarkOverlayView, BuildOverlayView, GOLD_BASE_HEIGHT, GOLD_BASE_WIDTH, GoldDiffOverlayView,
    LIVE_OVERLAY_HEIGHT, LIVE_OVERLAY_WIDTH, LiveOverlayView, MainWindowView, SKILL_OVERLAY_HEIGHT,
    SKILL_OVERLAY_WIDTH, SkillUpOverlayView, TRINKET_OVERLAY_HEIGHT, TRINKET_OVERLAY_WIDTH,
    TrinketOverlayView,
};

struct ShellKeepAlive(Entity<AppShell>);

impl Global for ShellKeepAlive {}

pub(crate) struct PlatformIo {
    pub hotkeys: HotkeyHandle,
    pub tracker: TrackerHandle,
    pub is_league_focused: Arc<AtomicBool>,
    pub hold_enabled: Arc<AtomicBool>,
}

pub(crate) struct LaunchArgs {
    pub deps: crate::state::AppDeps,
    pub events: tokio::sync::mpsc::Receiver<AppEvent>,
    pub runtime_events: tokio::sync::mpsc::Receiver<yumyum_core::AppRuntimeEvent>,
    pub platform: PlatformIo,
}

pub(crate) fn launch(args: LaunchArgs) {
    gpui_platform::application()
        .with_assets(crate::assets::Assets)
        .run(move |cx| {
            cx.set_window_appearance(Some(gpui::WindowAppearance::Dark));
            let mono_family = if cx
                .text_system()
                .all_font_names()
                .iter()
                .any(|name| name == "Cascadia Mono")
            {
                "Cascadia Mono"
            } else {
                "Consolas"
            };
            crate::theme::set_mono_font(mono_family);
            let LaunchArgs {
                deps,
                events,
                runtime_events,
                platform,
            } = args;
            let state = cx.new(|_| AppState::new(deps));
            let shell = cx.new({
                let state = state.clone();
                move |cx| AppShell::new(state, platform, events, runtime_events, cx)
            });
            state.update(cx, |app, cx| {
                app.check_for_updates(true, cx);
                app.boot_draft_matrix(cx);
            });
            cx.set_global(ShellKeepAlive(shell.clone()));
            let _kept = cx.global::<ShellKeepAlive>().0.entity_id();
        });
}

struct AppShell {
    state: Entity<AppState>,
    main_window: MainWindowState<WindowHandle<MainWindowView>>,
    #[allow(dead_code)]
    hotkeys: HotkeyHandle,
    #[allow(dead_code)]
    tracker: TrackerHandle,
    is_league_focused: Arc<AtomicBool>,
    hold_enabled: Arc<AtomicBool>,
    suppress_quit: Arc<AtomicBool>,
    gold_hwnd: Arc<AtomicIsize>,
    build_hwnd: Arc<AtomicIsize>,
    skill_hwnd: Arc<AtomicIsize>,
    trinket_hwnd: Arc<AtomicIsize>,
    benchmark_hwnd: Arc<AtomicIsize>,
    live_hwnd: Arc<AtomicIsize>,
    overlay_sync: OverlaySyncState,
    /// True while the detached topmost re-assert task is still running.
    /// Only that task clears it, so repeated syncs do not spawn another.
    overlay_topmost_timer_armed: bool,
    seen_phase: GameflowPhase,
    seen_toggle: u64,
    seen_hibernate: u64,
    #[allow(dead_code)]
    subscription: Option<Subscription>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RectKey {
    anchor_left: i32,
    anchor_top: i32,
    anchor_width: i32,
    anchor_height: i32,
    anchor_foreground: bool,
    has_anchor: bool,
    gold_hwnd: isize,
    build_hwnd: isize,
    skill_hwnd: isize,
    trinket_hwnd: isize,
    benchmark_hwnd: isize,
    live_hwnd: isize,
    live_scale_bits: u32,
    scoreboard_scale_bits: u32,
    scoreboard_offset_x: i32,
    scoreboard_offset_y: i32,
    skill_bar_offset_x: i32,
    skill_bar_offset_y: i32,
    skill_bar_scale_bits: u32,
}

impl AppShell {
    fn new(
        state: Entity<AppState>,
        platform: PlatformIo,
        events: tokio::sync::mpsc::Receiver<AppEvent>,
        runtime_events: tokio::sync::mpsc::Receiver<yumyum_core::AppRuntimeEvent>,
        cx: &mut Context<Self>,
    ) -> Self {
        let seen_phase = state.read(cx).gameflow_phase;
        let seen_toggle = state.read(cx).main_toggle_generation();
        let seen_hibernate = state.read(cx).hibernate_request();
        let mut shell = Self {
            state: state.clone(),
            main_window: MainWindowState::Closed(CloseReason::UserClosed),
            hotkeys: platform.hotkeys,
            tracker: platform.tracker,
            is_league_focused: platform.is_league_focused,
            hold_enabled: platform.hold_enabled,
            suppress_quit: Arc::new(AtomicBool::new(false)),
            gold_hwnd: Arc::new(AtomicIsize::new(0)),
            build_hwnd: Arc::new(AtomicIsize::new(0)),
            skill_hwnd: Arc::new(AtomicIsize::new(0)),
            trinket_hwnd: Arc::new(AtomicIsize::new(0)),
            benchmark_hwnd: Arc::new(AtomicIsize::new(0)),
            live_hwnd: Arc::new(AtomicIsize::new(0)),
            overlay_sync: OverlaySyncState::Unpositioned,
            overlay_topmost_timer_armed: false,
            seen_phase,
            seen_toggle,
            seen_hibernate,
            subscription: None,
        };
        shell.open_main(cx);
        shell.open_overlays(cx);
        shell.subscription = Some(cx.observe(&state, |this, _, cx| {
            this.on_state_notified(cx);
        }));
        shell.spawn_event_loop(events, runtime_events, cx);
        shell
    }

    fn spawn_event_loop(
        &self,
        mut events: tokio::sync::mpsc::Receiver<AppEvent>,
        mut runtime_events: tokio::sync::mpsc::Receiver<yumyum_core::AppRuntimeEvent>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            loop {
                tokio::select! {
                    biased;
                    maybe = runtime_events.recv() => {
                        let Some(event) = maybe else { break };
                        if this
                            .update(cx, |shell, cx| {
                                shell.on_event(AppEvent::Runtime(event), cx);
                            })
                            .is_err()
                        {
                            break;
                        }
                    }
                    maybe = events.recv() => {
                        let Some(event) = maybe else { break };
                        if this.update(cx, |shell, cx| shell.on_event(event, cx)).is_err() {
                            break;
                        }
                    }
                }
            }
        })
        .detach();
    }

    fn on_event(&mut self, event: AppEvent, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.apply(event, cx));
    }

    fn on_state_notified(&mut self, cx: &mut Context<Self>) {
        let snapshot = {
            let state = self.state.read(cx);
            (
                state.gameflow_phase,
                state.config.hibernate_main_window_in_game,
                state.main_toggle_generation(),
                state.hibernate_request(),
                state.league_is_foreground(),
                state.hold_tab_sampling(),
            )
        };
        let (phase, hibernate_enabled, toggle, hibernate_request, focused, hold) = snapshot;
        if toggle != self.seen_toggle {
            self.seen_toggle = toggle;
            self.toggle_main(cx);
        }
        if hibernate_request != self.seen_hibernate {
            self.seen_hibernate = hibernate_request;
            if phase == GameflowPhase::InProgress && hibernate_enabled {
                self.close_main(cx, true);
            }
        }
        if phase != self.seen_phase {
            let previous = self.seen_phase;
            self.seen_phase = phase;
            match main_phase_action(
                phase,
                previous,
                hibernate_enabled,
                self.main_window.is_hibernated(),
            ) {
                MainPhaseAction::Hibernate => {
                    tracing::info!("hibernating the main window for the match");
                    self.close_main(cx, true);
                }
                MainPhaseAction::Restore => {
                    tracing::info!("restoring the main window");
                    self.open_main(cx);
                }
                MainPhaseAction::Ignore => {}
            }
        }
        self.poke_hotkeys(focused, hold);
        self.sync_overlays(cx);
    }

    fn poke_hotkeys(&self, focused: bool, hold: bool) {
        let focus_changed = self.is_league_focused.swap(focused, Ordering::Relaxed) != focused;
        let hold_changed = self.hold_enabled.swap(hold, Ordering::Relaxed) != hold;
        if focus_changed || hold_changed {
            self.hotkeys.notify();
        }
    }

    fn toggle_main(&mut self, cx: &mut Context<Self>) {
        match self.main_window.toggle_decision() {
            ToggleDecision::Close => {
                let hibernate = {
                    let state = self.state.read(cx);
                    state.gameflow_phase == GameflowPhase::InProgress
                        && state.config.hibernate_main_window_in_game
                };
                self.close_main(cx, hibernate);
            }
            ToggleDecision::Open => self.open_main(cx),
        }
    }

    fn open_main(&mut self, cx: &mut Context<Self>) {
        if !self.main_window.request_open() {
            return;
        }
        let suppress = Arc::new(AtomicBool::new(false));
        self.suppress_quit = Arc::clone(&suppress);
        let state = self.state.clone();
        let options = main_window_options(cx);
        let opened = cx.open_window(options, move |window, cx| {
            bind_main_close(window, cx, suppress);
            cx.new(|cx| MainWindowView::new(state, cx))
        });
        cx.spawn(async move |this, async_cx| {
            let result = opened.await;
            this.update(async_cx, |shell, cx| {
                match result {
                    Ok(handle) => match shell.main_window.on_open_succeeded(handle) {
                        OpenOutcome::Activate => cx.activate(true),
                        OpenOutcome::CloseImmediately(handle) => {
                            shell.suppress_quit.store(true, Ordering::Relaxed);
                            shell.remove_main_window(cx, handle);
                        }
                    },
                    Err(err) => {
                        tracing::error!("main window failed to open: {err:#}");
                        shell.main_window.on_open_failed();
                    }
                }
                shell.sync_overlays(cx);
            })
            .ok();
        })
        .detach();
    }

    fn close_main(&mut self, cx: &mut Context<Self>, hibernate: bool) {
        let reason = if hibernate {
            CloseReason::Hibernated
        } else {
            CloseReason::UserClosed
        };
        self.suppress_quit.store(true, Ordering::Relaxed);
        if let Some(handle) = self.main_window.request_close(reason) {
            self.remove_main_window(cx, handle);
        }
    }

    fn remove_main_window(&self, cx: &mut Context<Self>, handle: WindowHandle<MainWindowView>) {
        if let Err(err) = handle.update(cx, |_, window, _| window.remove_window()) {
            tracing::debug!("main window was already closed: {err:#}");
        }
    }

    fn open_overlays(&mut self, cx: &mut Context<Self>) {
        let state = self.state.clone();
        let gold_hwnd = Arc::clone(&self.gold_hwnd);
        self.open_overlay_window(
            cx,
            overlay_options(px(80.), px(64.), GOLD_BASE_WIDTH, GOLD_BASE_HEIGHT),
            move |window, cx| {
                capture_overlay_hwnd(window, &gold_hwnd);
                cx.new(|cx| GoldDiffOverlayView::new(state, cx))
            },
        );
        let state = self.state.clone();
        let build_hwnd = Arc::clone(&self.build_hwnd);
        self.open_overlay_window(
            cx,
            overlay_options(px(80.), px(16.), BUILD_OVERLAY_WIDTH, BUILD_OVERLAY_HEIGHT),
            move |window, cx| {
                capture_overlay_hwnd(window, &build_hwnd);
                cx.new(|cx| BuildOverlayView::new(state, cx))
            },
        );
        let state = self.state.clone();
        let skill_hwnd = Arc::clone(&self.skill_hwnd);
        self.open_overlay_window(
            cx,
            overlay_options(px(80.), px(16.), SKILL_OVERLAY_WIDTH, SKILL_OVERLAY_HEIGHT),
            move |window, cx| {
                capture_overlay_hwnd(window, &skill_hwnd);
                cx.new(|cx| SkillUpOverlayView::new(state, cx))
            },
        );
        let state = self.state.clone();
        let trinket_hwnd = Arc::clone(&self.trinket_hwnd);
        self.open_overlay_window(
            cx,
            overlay_options(
                px(80.),
                px(16.),
                TRINKET_OVERLAY_WIDTH,
                TRINKET_OVERLAY_HEIGHT,
            ),
            move |window, cx| {
                capture_overlay_hwnd(window, &trinket_hwnd);
                cx.new(|cx| TrinketOverlayView::new(state, cx))
            },
        );
        let state = self.state.clone();
        let benchmark_hwnd = Arc::clone(&self.benchmark_hwnd);
        self.open_overlay_window(
            cx,
            overlay_options(
                px(80.),
                px(16.),
                BENCHMARK_OVERLAY_WIDTH,
                BENCHMARK_OVERLAY_HEIGHT,
            ),
            move |window, cx| {
                capture_overlay_hwnd(window, &benchmark_hwnd);
                cx.new(|cx| BenchmarkOverlayView::new(state, cx))
            },
        );
        let state = self.state.clone();
        let live_hwnd = Arc::clone(&self.live_hwnd);
        self.open_overlay_window(
            cx,
            overlay_options(px(200.), px(120.), LIVE_OVERLAY_WIDTH, LIVE_OVERLAY_HEIGHT),
            move |window, cx| {
                capture_overlay_hwnd(window, &live_hwnd);
                cx.new(|cx| LiveOverlayView::new(state, cx))
            },
        );
    }

    fn open_overlay_window<V>(
        &mut self,
        cx: &mut Context<Self>,
        options: WindowOptions,
        build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
    ) where
        V: 'static + gpui::Render,
    {
        let opened = cx.open_window(options, build);
        let hwnds = self.overlay_hwnds();
        cx.spawn(async move |this, async_cx| {
            if let Err(err) = opened.await {
                tracing::error!("overlay window failed to open: {err:#}");
            }
            // Apply Win32 extended styles outside any `App` RefCell borrow so
            // synchronous `WM_MOVE`/`WM_SIZE`/`WM_PAINT` callbacks never collide.
            for slot in &hwnds {
                let hwnd = slot.load(Ordering::Acquire);
                if hwnd != 0 {
                    apply_click_through_overlay_styles(hwnd);
                }
            }
            this.update(async_cx, |shell, cx| shell.sync_overlays(cx))
                .ok();
        })
        .detach();
    }

    fn overlay_hwnds(&self) -> Vec<Arc<AtomicIsize>> {
        vec![
            Arc::clone(&self.gold_hwnd),
            Arc::clone(&self.build_hwnd),
            Arc::clone(&self.skill_hwnd),
            Arc::clone(&self.trinket_hwnd),
            Arc::clone(&self.benchmark_hwnd),
            Arc::clone(&self.live_hwnd),
        ]
    }

    fn sync_overlays(&mut self, cx: &mut Context<Self>) {
        let (plan, cal) = {
            let state = self.state.read(cx);
            let cal = OverlayCalibration {
                scoreboard_scale: state.config.scoreboard_scale,
                scoreboard_offset_x: state.config.scoreboard_offset_x,
                scoreboard_offset_y: state.config.scoreboard_offset_y,
                skill_bar_offset_x: state.config.skill_bar_offset_x,
                skill_bar_offset_y: state.config.skill_bar_offset_y,
                skill_bar_scale: state.config.skill_bar_scale,
                live_overlay_scale: state.config.live_overlay_scale,
            };
            (state.overlay_plan(), cal)
        };
        let hwnds = [
            self.gold_hwnd.load(Ordering::Acquire),
            self.build_hwnd.load(Ordering::Acquire),
            self.skill_hwnd.load(Ordering::Acquire),
            self.trinket_hwnd.load(Ordering::Acquire),
            self.benchmark_hwnd.load(Ordering::Acquire),
            self.live_hwnd.load(Ordering::Acquire),
        ];
        let key = rect_key(plan.anchor, hwnds, &cal);
        let built = plan.anchor.map(|rect| overlay_frames(rect, &cal));
        let frames = [
            built.map(|frame| frame.gold),
            built.map(|frame| frame.build),
            built.map(|frame| frame.skill),
            built.map(|frame| frame.trinket),
            built.map(|frame| frame.benchmark),
            built.map(|frame| frame.live),
        ];
        let wants = [
            plan.gold_show,
            plan.build_show,
            plan.skill_show,
            plan.trinket_show,
            plan.benchmark_show,
            plan.live_show,
        ];
        let ops = self
            .overlay_sync
            .sync(key, plan.anchor.is_some(), hwnds, wants, frames);
        if !ops.is_empty() {
            // Execute Win32 SetWindowPos / ShowWindow outside any mutable `App`
            // borrow so synchronous WndProc callbacks do not re-enter RefCell.
            cx.spawn(async move |_, _| {
                for op in ops {
                    op.run();
                }
            })
            .detach();
        }
        self.ensure_overlay_topmost_timer(cx);
    }

    /// Arms one slow timer while any overlay HWND is visible.
    ///
    /// The task sleeps [`OVERLAY_TOPMOST_REASSERT_INTERVAL`], then re-reads
    /// visibility. An empty set clears the armed flag and returns before any
    /// Win32 call. Otherwise League's topmost bit is read outside the `App`
    /// borrow, and each visible HWND is re-pinned without being shown or focused.
    fn ensure_overlay_topmost_timer(&mut self, cx: &mut Context<Self>) {
        let any_visible = !self.overlay_sync.visible_hwnds().is_empty();
        if !arm_overlay_topmost_timer(any_visible, self.overlay_topmost_timer_armed) {
            return;
        }
        self.overlay_topmost_timer_armed = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(OVERLAY_TOPMOST_REASSERT_INTERVAL)
                    .await;
                let hwnds = match this.update(cx, |shell, _| {
                    let hwnds = shell.overlay_sync.visible_hwnds();
                    if hwnds.is_empty() {
                        shell.overlay_topmost_timer_armed = false;
                    }
                    hwnds
                }) {
                    Ok(hwnds) => hwnds,
                    Err(_) => break,
                };
                // Nothing visible: exit before FindWindow / SetWindowPos.
                if hwnds.is_empty() {
                    break;
                }
                // League's topmost bit is read off the GPUI borrow taken above.
                if overlay_topmost_should_reassert(&hwnds, is_league_window_topmost()) {
                    for hwnd in hwnds {
                        reassert_overlay_topmost(hwnd);
                    }
                }
            }
        })
        .detach();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Win32OverlayOp {
    SetRect {
        hwnd: isize,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        visible: bool,
    },
    SetVisible {
        hwnd: isize,
        visible: bool,
    },
}

impl Win32OverlayOp {
    fn run(self) {
        match self {
            Self::SetRect {
                hwnd,
                x,
                y,
                width,
                height,
                visible,
            } => {
                apply_click_through_overlay_styles(hwnd);
                set_overlay_rect(hwnd, x, y, width, height, visible);
            }
            Self::SetVisible { hwnd, visible } => {
                apply_click_through_overlay_styles(hwnd);
                set_overlay_visible(hwnd, visible);
            }
        }
    }
}

fn rect_key(
    anchor: Option<yumyum_core::LeagueWindowRect>,
    hwnds: [isize; 6],
    cal: &OverlayCalibration,
) -> RectKey {
    let [
        gold_hwnd,
        build_hwnd,
        skill_hwnd,
        trinket_hwnd,
        benchmark_hwnd,
        live_hwnd,
    ] = hwnds;
    let scoreboard_scale_bits = cal.scoreboard_scale.to_bits();
    let skill_bar_scale_bits = cal.skill_bar_scale.to_bits();
    let live_scale_bits = cal.live_overlay_scale.to_bits();
    let base = RectKey {
        anchor_left: 0,
        anchor_top: 0,
        anchor_width: 0,
        anchor_height: 0,
        anchor_foreground: false,
        has_anchor: false,
        gold_hwnd,
        build_hwnd,
        skill_hwnd,
        trinket_hwnd,
        benchmark_hwnd,
        live_hwnd,
        live_scale_bits,
        scoreboard_scale_bits,
        scoreboard_offset_x: cal.scoreboard_offset_x,
        scoreboard_offset_y: cal.scoreboard_offset_y,
        skill_bar_offset_x: cal.skill_bar_offset_x,
        skill_bar_offset_y: cal.skill_bar_offset_y,
        skill_bar_scale_bits,
    };
    match anchor {
        Some(rect) => RectKey {
            anchor_left: rect.left,
            anchor_top: rect.top,
            anchor_width: rect.width,
            anchor_height: rect.height,
            anchor_foreground: rect.is_foreground,
            has_anchor: true,
            ..base
        },
        None => base,
    }
}

impl RectKey {
    fn overlay_hwnds(&self) -> [isize; OVERLAY_SURFACES] {
        [
            self.gold_hwnd,
            self.build_hwnd,
            self.skill_hwnd,
            self.trinket_hwnd,
            self.benchmark_hwnd,
            self.live_hwnd,
        ]
    }
}

fn main_window_options(cx: &App) -> WindowOptions {
    let explicit = crate::live_demo::live_demo().and_then(|launch| launch.window);
    let (width, height) = explicit.unwrap_or((1360.0, 860.0));
    let window_bounds = if explicit.is_some() {
        WindowBounds::Windowed(Bounds::new(
            gpui::point(px(0.), px(0.)),
            size(px(width), px(height)),
        ))
    } else {
        WindowBounds::centered(None, size(px(1360.), px(860.)), cx)
    };
    WindowOptions {
        window_bounds: Some(window_bounds),
        titlebar: Some(gpui::TitlebarOptions {
            title: Some("YumBao".into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        focus: true,
        show: true,
        kind: WindowKind::Normal,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        window_min_size: Some(size(px(1020.), px(660.))),
        ..WindowOptions::default()
    }
}

fn overlay_options(
    x: impl Into<gpui::Pixels>,
    y: impl Into<gpui::Pixels>,
    width: f32,
    height: f32,
) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin: Point {
                x: x.into(),
                y: y.into(),
            },
            size: size(px(width), px(height)),
        })),
        titlebar: None,
        focus: false,
        show: false,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        inactive_frame_interval: None,
        low_power_frame_interval: None,
        thermal_frame_interval: None,
        ..WindowOptions::default()
    }
}

fn bind_main_close(window: &mut Window, cx: &mut App, suppress: Arc<AtomicBool>) {
    window.on_window_should_close(cx, move |_window, cx| {
        if suppress.load(Ordering::Relaxed) {
            true
        } else {
            cx.quit();
            true
        }
    });
}

fn capture_overlay_hwnd(window: &Window, hwnd_slot: &AtomicIsize) {
    // `Window::window_handle` is GPUI's `AnyWindowHandle`. The Win32 HWND comes
    // from the `HasWindowHandle` impl on the same window.
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    if let RawWindowHandle::Win32(win32) = handle.as_raw() {
        hwnd_slot.store(win32.hwnd.get(), Ordering::Release);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CloseReason {
    UserClosed,
    Hibernated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingOpenGoal {
    KeepOpen,
    CloseOnReady(CloseReason),
}

#[derive(Debug, PartialEq, Eq)]
enum MainWindowState<H> {
    Closed(CloseReason),
    Opening { goal: PendingOpenGoal },
    Open(H),
}

#[derive(Debug, PartialEq, Eq)]
enum OpenOutcome<H> {
    Activate,
    CloseImmediately(H),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToggleDecision {
    Close,
    Open,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MainPhaseAction {
    Hibernate,
    Restore,
    Ignore,
}

impl<H> MainWindowState<H> {
    /// `true` when the caller should spawn a window.
    ///
    /// A close that is already in flight is flipped back to [`PendingOpenGoal::KeepOpen`]
    /// without a second spawn.
    fn request_open(&mut self) -> bool {
        match self {
            Self::Closed(_) => {
                *self = Self::Opening {
                    goal: PendingOpenGoal::KeepOpen,
                };
                true
            }
            Self::Opening {
                goal: goal @ PendingOpenGoal::CloseOnReady(_),
            } => {
                *goal = PendingOpenGoal::KeepOpen;
                false
            }
            Self::Opening {
                goal: PendingOpenGoal::KeepOpen,
            }
            | Self::Open(_) => false,
        }
    }

    /// Returns the handle the caller must close, when a live window exists.
    fn request_close(&mut self, reason: CloseReason) -> Option<H> {
        match std::mem::replace(self, Self::Closed(reason)) {
            Self::Open(handle) => Some(handle),
            Self::Opening { .. } => {
                *self = Self::Opening {
                    goal: PendingOpenGoal::CloseOnReady(reason),
                };
                None
            }
            Self::Closed(_) => None,
        }
    }

    fn on_open_succeeded(&mut self, handle: H) -> OpenOutcome<H> {
        let goal = match self {
            Self::Opening { goal } => *goal,
            Self::Closed(_) | Self::Open(_) => return OpenOutcome::CloseImmediately(handle),
        };
        match goal {
            PendingOpenGoal::KeepOpen => {
                *self = Self::Open(handle);
                OpenOutcome::Activate
            }
            PendingOpenGoal::CloseOnReady(reason) => {
                *self = Self::Closed(reason);
                OpenOutcome::CloseImmediately(handle)
            }
        }
    }

    fn on_open_failed(&mut self) {
        let reason = match self {
            Self::Opening {
                goal: PendingOpenGoal::CloseOnReady(reason),
            } => *reason,
            Self::Opening {
                goal: PendingOpenGoal::KeepOpen,
            } => CloseReason::UserClosed,
            Self::Closed(_) | Self::Open(_) => return,
        };
        *self = Self::Closed(reason);
    }

    fn is_hibernated(&self) -> bool {
        matches!(
            self,
            Self::Closed(CloseReason::Hibernated)
                | Self::Opening {
                    goal: PendingOpenGoal::CloseOnReady(CloseReason::Hibernated),
                }
        )
    }

    fn is_open_or_opening(&self) -> bool {
        matches!(self, Self::Open(_) | Self::Opening { .. })
    }

    fn toggle_decision(&self) -> ToggleDecision {
        if self.is_open_or_opening() {
            ToggleDecision::Close
        } else {
            ToggleDecision::Open
        }
    }
}

fn main_phase_action(
    phase: GameflowPhase,
    previous: GameflowPhase,
    hibernate_enabled: bool,
    hibernated: bool,
) -> MainPhaseAction {
    if should_hibernate(phase, previous, hibernate_enabled) {
        MainPhaseAction::Hibernate
    } else if should_restore_main(phase) && hibernated {
        MainPhaseAction::Restore
    } else {
        MainPhaseAction::Ignore
    }
}

/// Gold, build, skill, trinket, benchmark, and the live roster overlay.
const OVERLAY_SURFACES: usize = 6;

/// How often visible overlays re-assert `HWND_TOPMOST` while League itself is topmost.
const OVERLAY_TOPMOST_REASSERT_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OverlaySyncState {
    Unpositioned,
    Positioned {
        key: RectKey,
        visible: [bool; OVERLAY_SURFACES],
    },
}

impl OverlaySyncState {
    fn sync(
        &mut self,
        key: RectKey,
        anchored: bool,
        hwnds: [isize; OVERLAY_SURFACES],
        wants: [bool; OVERLAY_SURFACES],
        frames: [Option<OverlayFrame>; OVERLAY_SURFACES],
    ) -> Vec<Win32OverlayOp> {
        match *self {
            Self::Positioned {
                key: current,
                visible,
            } if current == key && anchored => {
                let ops = diff_overlay_visibility(visible, hwnds, wants);
                *self = Self::Positioned {
                    key,
                    visible: wants,
                };
                ops
            }
            Self::Positioned { key: current, .. } if current == key => Vec::new(),
            Self::Unpositioned | Self::Positioned { .. } => {
                let ops = place_overlays(hwnds, wants, frames);
                *self = Self::Positioned {
                    key,
                    visible: wants.map(|want| anchored && want),
                };
                ops
            }
        }
    }

    fn visible_hwnds(&self) -> Vec<isize> {
        match *self {
            Self::Unpositioned => Vec::new(),
            Self::Positioned { key, visible } => {
                visible_overlay_hwnds(visible, key.overlay_hwnds())
            }
        }
    }
}

fn diff_overlay_visibility(
    shown: [bool; OVERLAY_SURFACES],
    hwnds: [isize; OVERLAY_SURFACES],
    wants: [bool; OVERLAY_SURFACES],
) -> Vec<Win32OverlayOp> {
    let mut ops = Vec::new();
    for ((hwnd, was_visible), want) in hwnds.into_iter().zip(shown).zip(wants) {
        if hwnd != 0 && was_visible != want {
            ops.push(Win32OverlayOp::SetVisible {
                hwnd,
                visible: want,
            });
        }
    }
    ops
}

/// Start the slow timer only on the rising edge of "an overlay HWND is visible".
///
/// An already-armed task is left alone so repeated syncs do not spawn duplicates.
/// Hiding does not clear the flag here; the live task does that when it wakes and
/// sees no HWND, and that wake does no Win32 work.
fn arm_overlay_topmost_timer(any_visible_hwnd: bool, already_armed: bool) -> bool {
    any_visible_hwnd && !already_armed
}

/// Visible, non-zero overlay HWNDs in surface order.
fn visible_overlay_hwnds(
    visible: [bool; OVERLAY_SURFACES],
    hwnds: [isize; OVERLAY_SURFACES],
) -> Vec<isize> {
    let mut out = Vec::new();
    for (shown, hwnd) in visible.into_iter().zip(hwnds) {
        if shown && hwnd != 0 {
            out.push(hwnd);
        }
    }
    out
}

/// A tick re-asserts z-order only when something is visible and League itself is topmost.
fn overlay_topmost_should_reassert(visible_hwnds: &[isize], league_window_topmost: bool) -> bool {
    !visible_hwnds.is_empty() && league_window_topmost
}

fn place_overlays(
    hwnds: [isize; OVERLAY_SURFACES],
    wants: [bool; OVERLAY_SURFACES],
    frames: [Option<OverlayFrame>; OVERLAY_SURFACES],
) -> Vec<Win32OverlayOp> {
    let mut ops = Vec::new();
    for ((hwnd, frame), want) in hwnds.into_iter().zip(frames).zip(wants) {
        if hwnd == 0 {
            continue;
        }
        ops.push(match frame {
            Some(placed) => Win32OverlayOp::SetRect {
                hwnd,
                x: placed.x,
                y: placed.y,
                width: placed.width,
                height: placed.height,
                visible: want,
            },
            None => Win32OverlayOp::SetVisible {
                hwnd,
                visible: false,
            },
        });
    }
    ops
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closed() -> MainWindowState<u32> {
        MainWindowState::Closed(CloseReason::UserClosed)
    }

    fn anchor_at(left: i32) -> yumyum_core::LeagueWindowRect {
        yumyum_core::LeagueWindowRect {
            left,
            top: 20,
            width: 1920,
            height: 1080,
            is_foreground: true,
        }
    }

    fn frame(x: i32) -> OverlayFrame {
        OverlayFrame {
            x,
            y: 8,
            width: 40,
            height: 24,
        }
    }

    fn frames(xs: [i32; OVERLAY_SURFACES]) -> [Option<OverlayFrame>; OVERLAY_SURFACES] {
        [
            Some(frame(xs[0])),
            Some(frame(xs[1])),
            Some(frame(xs[2])),
            Some(frame(xs[3])),
            Some(frame(xs[4])),
            Some(frame(xs[5])),
        ]
    }

    #[test]
    fn main_window_opens_closes_and_opens_again() {
        let mut state = closed();
        assert_eq!(state.toggle_decision(), ToggleDecision::Open);
        assert!(state.request_open());
        assert!(!state.request_open());
        assert_eq!(
            state,
            MainWindowState::Opening {
                goal: PendingOpenGoal::KeepOpen,
            }
        );
        assert_eq!(state.on_open_succeeded(7), OpenOutcome::Activate);
        assert_eq!(state, MainWindowState::Open(7));
        assert_eq!(state.toggle_decision(), ToggleDecision::Close);
        assert!(!state.is_hibernated());

        assert_eq!(state.request_close(CloseReason::UserClosed), Some(7));
        assert_eq!(state, MainWindowState::Closed(CloseReason::UserClosed));
        assert_eq!(state.toggle_decision(), ToggleDecision::Open);
        assert!(!state.is_open_or_opening());

        assert!(state.request_open());
        assert_eq!(state.on_open_succeeded(8), OpenOutcome::Activate);
        assert_eq!(state, MainWindowState::Open(8));
    }

    #[test]
    fn close_while_opening_covers_user_close_and_hibernate() {
        let mut state = closed();
        assert!(state.request_open());
        assert_eq!(state.request_close(CloseReason::UserClosed), None);
        assert!(state.is_open_or_opening());
        assert!(!state.is_hibernated());
        assert_eq!(
            state,
            MainWindowState::Opening {
                goal: PendingOpenGoal::CloseOnReady(CloseReason::UserClosed),
            }
        );
        assert_eq!(state.on_open_succeeded(1), OpenOutcome::CloseImmediately(1));
        assert_eq!(state, MainWindowState::Closed(CloseReason::UserClosed));

        assert!(state.request_open());
        assert_eq!(state.request_close(CloseReason::Hibernated), None);
        assert!(state.is_hibernated());
        assert_eq!(state.toggle_decision(), ToggleDecision::Close);
        state.on_open_failed();
        assert_eq!(state, MainWindowState::Closed(CloseReason::Hibernated));
        assert!(state.is_hibernated());
        assert!(!state.is_open_or_opening());
    }

    #[test]
    fn reopen_while_close_is_in_flight_keeps_the_pending_window() {
        let mut state = closed();
        assert!(state.request_open());
        assert_eq!(state.request_close(CloseReason::Hibernated), None);
        assert!(state.is_hibernated());
        assert!(!state.request_open());
        assert!(!state.is_hibernated());
        assert_eq!(
            state,
            MainWindowState::Opening {
                goal: PendingOpenGoal::KeepOpen,
            }
        );
        assert_eq!(state.on_open_succeeded(4), OpenOutcome::Activate);
        assert_eq!(state, MainWindowState::Open(4));
    }

    #[test]
    fn open_failure_settles_to_closed() {
        let mut state = closed();
        assert!(state.request_open());
        state.on_open_failed();
        assert_eq!(state, MainWindowState::Closed(CloseReason::UserClosed));
        assert!(!state.is_hibernated());

        let mut stray = MainWindowState::Open(3);
        assert_eq!(stray.on_open_succeeded(9), OpenOutcome::CloseImmediately(9));
        assert_eq!(stray, MainWindowState::Open(3));
        stray.on_open_failed();
        assert_eq!(stray, MainWindowState::Open(3));
    }

    #[test]
    fn hibernate_restores_on_end_of_game_and_idle() {
        let mut state = closed();
        assert!(state.request_open());
        assert_eq!(state.on_open_succeeded(1), OpenOutcome::Activate);
        assert_eq!(
            main_phase_action(
                GameflowPhase::InProgress,
                GameflowPhase::GameStart,
                true,
                state.is_hibernated(),
            ),
            MainPhaseAction::Hibernate
        );
        assert_eq!(state.request_close(CloseReason::Hibernated), Some(1));
        assert!(state.is_hibernated());

        assert_eq!(
            main_phase_action(
                GameflowPhase::EndOfGame,
                GameflowPhase::WaitingForStats,
                true,
                state.is_hibernated(),
            ),
            MainPhaseAction::Restore
        );
        assert_eq!(
            main_phase_action(
                GameflowPhase::None,
                GameflowPhase::EndOfGame,
                true,
                state.is_hibernated(),
            ),
            MainPhaseAction::Restore
        );
        assert_eq!(
            main_phase_action(
                GameflowPhase::EndOfGame,
                GameflowPhase::InProgress,
                true,
                false,
            ),
            MainPhaseAction::Ignore
        );
        assert_eq!(
            main_phase_action(
                GameflowPhase::WaitingForStats,
                GameflowPhase::InProgress,
                true,
                true,
            ),
            MainPhaseAction::Ignore
        );
        assert_eq!(
            main_phase_action(
                GameflowPhase::InProgress,
                GameflowPhase::InProgress,
                true,
                false,
            ),
            MainPhaseAction::Ignore
        );
        assert_eq!(
            main_phase_action(
                GameflowPhase::InProgress,
                GameflowPhase::Lobby,
                false,
                false,
            ),
            MainPhaseAction::Ignore
        );

        assert!(state.request_open());
        assert!(!state.is_hibernated());
        assert_eq!(state.on_open_succeeded(2), OpenOutcome::Activate);

        assert_eq!(state.request_close(CloseReason::UserClosed), Some(2));
        assert_eq!(state.request_close(CloseReason::Hibernated), None);
        assert!(state.is_hibernated());
        assert_eq!(state.toggle_decision(), ToggleDecision::Open);
    }

    #[test]
    fn toggle_closes_an_open_or_opening_window_and_opens_a_closed_one() {
        let mut state = closed();
        assert_eq!(state.toggle_decision(), ToggleDecision::Open);
        assert!(state.request_open());
        assert_eq!(state.toggle_decision(), ToggleDecision::Close);
        assert_eq!(state.request_close(CloseReason::UserClosed), None);
        assert_eq!(state.toggle_decision(), ToggleDecision::Close);
        assert_eq!(state.on_open_succeeded(9), OpenOutcome::CloseImmediately(9));
        assert_eq!(state.toggle_decision(), ToggleDecision::Open);

        assert!(state.request_open());
        assert_eq!(state.on_open_succeeded(3), OpenOutcome::Activate);
        assert_eq!(state.toggle_decision(), ToggleDecision::Close);
        assert_eq!(state.request_close(CloseReason::Hibernated), Some(3));
        assert_eq!(state.toggle_decision(), ToggleDecision::Open);
    }

    #[test]
    fn overlay_sync_places_on_first_anchor_and_skips_missing_hwnds() {
        let hwnds = [0, 2, 0, 4, 0, 8];
        let wants = [true, false, true, true, false, true];
        let key = rect_key(Some(anchor_at(10)), hwnds, &OverlayCalibration::default());
        let mut sync = OverlaySyncState::Unpositioned;
        let ops = sync.sync(key, true, hwnds, wants, frames([1, 2, 3, 4, 5, 6]));
        assert_eq!(
            ops,
            vec![
                Win32OverlayOp::SetRect {
                    hwnd: 2,
                    x: 2,
                    y: 8,
                    width: 40,
                    height: 24,
                    visible: false,
                },
                Win32OverlayOp::SetRect {
                    hwnd: 4,
                    x: 4,
                    y: 8,
                    width: 40,
                    height: 24,
                    visible: true,
                },
                Win32OverlayOp::SetRect {
                    hwnd: 8,
                    x: 6,
                    y: 8,
                    width: 40,
                    height: 24,
                    visible: true,
                },
            ]
        );
        assert_eq!(
            sync,
            OverlaySyncState::Positioned {
                key,
                visible: wants,
            }
        );
    }

    #[test]
    fn overlay_sync_visibility_only_diff_keeps_the_rect() {
        let hwnds = [1, 2, 3, 4, 5, 0];
        let key = rect_key(Some(anchor_at(10)), hwnds, &OverlayCalibration::default());
        let mut sync = OverlaySyncState::Unpositioned;
        let initial = [true, false, true, false, true, false];
        let _ = sync.sync(key, true, hwnds, initial, frames([1, 2, 3, 4, 5, 6]));

        let wants = [false, false, true, true, true, false];
        let ops = sync.sync(key, true, hwnds, wants, frames([9, 9, 9, 9, 9, 9]));
        assert_eq!(
            ops,
            vec![
                Win32OverlayOp::SetVisible {
                    hwnd: 1,
                    visible: false,
                },
                Win32OverlayOp::SetVisible {
                    hwnd: 4,
                    visible: true,
                },
            ]
        );
        assert_eq!(
            sync,
            OverlaySyncState::Positioned {
                key,
                visible: wants,
            }
        );

        let zero_hwnds = [0, 2, 3, 4, 5, 0];
        let next = [true, false, true, false, true, false];
        let ops = sync.sync(key, true, zero_hwnds, next, frames([1, 2, 3, 4, 5, 6]));
        assert_eq!(
            ops,
            vec![Win32OverlayOp::SetVisible {
                hwnd: 4,
                visible: false,
            }]
        );
        assert_eq!(sync, OverlaySyncState::Positioned { key, visible: next });
    }

    #[test]
    fn overlay_sync_hides_when_the_anchor_is_lost_and_stays_idle() {
        let hwnds = [1, 2, 3, 4, 5, 0];
        let cal = OverlayCalibration::default();
        let key = rect_key(Some(anchor_at(10)), hwnds, &cal);
        let mut sync = OverlaySyncState::Unpositioned;
        let wants = [true, true, false, true, false, false];
        let _ = sync.sync(key, true, hwnds, wants, frames([1, 2, 3, 4, 5, 6]));

        let lost = rect_key(None, hwnds, &cal);
        let ops = sync.sync(lost, false, hwnds, wants, [None; OVERLAY_SURFACES]);
        assert_eq!(
            ops,
            vec![
                Win32OverlayOp::SetVisible {
                    hwnd: 1,
                    visible: false,
                },
                Win32OverlayOp::SetVisible {
                    hwnd: 2,
                    visible: false,
                },
                Win32OverlayOp::SetVisible {
                    hwnd: 3,
                    visible: false,
                },
                Win32OverlayOp::SetVisible {
                    hwnd: 4,
                    visible: false,
                },
                Win32OverlayOp::SetVisible {
                    hwnd: 5,
                    visible: false,
                },
            ]
        );
        assert_eq!(
            sync,
            OverlaySyncState::Positioned {
                key: lost,
                visible: [false; OVERLAY_SURFACES],
            }
        );

        let again = sync.sync(lost, false, hwnds, wants, [None; OVERLAY_SURFACES]);
        assert!(again.is_empty());
        assert_eq!(
            sync,
            OverlaySyncState::Positioned {
                key: lost,
                visible: [false; OVERLAY_SURFACES],
            }
        );
    }

    #[test]
    fn overlay_sync_recalibrates_when_the_position_key_changes() {
        let hwnds = [5, 6, 7, 8, 9, 0];
        let wants = [true, false, true, false, true, false];
        let mut cal = OverlayCalibration::default();
        let key = rect_key(Some(anchor_at(0)), hwnds, &cal);
        let mut sync = OverlaySyncState::Unpositioned;
        let _ = sync.sync(key, true, hwnds, wants, frames([1, 2, 3, 4, 5, 6]));

        cal.scoreboard_offset_x = 14;
        let recalibrated = rect_key(Some(anchor_at(0)), hwnds, &cal);
        assert_ne!(key, recalibrated);
        let ops = sync.sync(
            recalibrated,
            true,
            hwnds,
            wants,
            frames([11, 12, 13, 14, 15, 16]),
        );
        assert_eq!(
            ops,
            vec![
                Win32OverlayOp::SetRect {
                    hwnd: 5,
                    x: 11,
                    y: 8,
                    width: 40,
                    height: 24,
                    visible: true,
                },
                Win32OverlayOp::SetRect {
                    hwnd: 6,
                    x: 12,
                    y: 8,
                    width: 40,
                    height: 24,
                    visible: false,
                },
                Win32OverlayOp::SetRect {
                    hwnd: 7,
                    x: 13,
                    y: 8,
                    width: 40,
                    height: 24,
                    visible: true,
                },
                Win32OverlayOp::SetRect {
                    hwnd: 8,
                    x: 14,
                    y: 8,
                    width: 40,
                    height: 24,
                    visible: false,
                },
                Win32OverlayOp::SetRect {
                    hwnd: 9,
                    x: 15,
                    y: 8,
                    width: 40,
                    height: 24,
                    visible: true,
                },
            ]
        );
        assert_eq!(
            sync,
            OverlaySyncState::Positioned {
                key: recalibrated,
                visible: wants,
            }
        );
    }

    #[test]
    fn overlay_topmost_timer_arms_once_and_reasserts_only_while_league_is_topmost() {
        assert_eq!(
            OVERLAY_TOPMOST_REASSERT_INTERVAL,
            std::time::Duration::from_secs(2)
        );

        let mut armed = false;
        let start = arm_overlay_topmost_timer(false, armed);
        assert!(!start);
        armed |= start;

        let shown = visible_overlay_hwnds(
            [true, false, true, true, false, false],
            [0, 12, 13, 0, 15, 16],
        );
        assert_eq!(shown, vec![13]);
        assert!(visible_overlay_hwnds([true; OVERLAY_SURFACES], [0; OVERLAY_SURFACES]).is_empty());
        assert_eq!(
            visible_overlay_hwnds([true; OVERLAY_SURFACES], [1, 2, 3, 4, 5, 6]),
            vec![1, 2, 3, 4, 5, 6]
        );

        let start = arm_overlay_topmost_timer(!shown.is_empty(), armed);
        assert!(start);
        armed |= start;
        assert!(!arm_overlay_topmost_timer(true, armed));
        // Hiding does not disarm from the sync side. The live task still owns the flag.
        assert!(!arm_overlay_topmost_timer(false, armed));

        assert!(!overlay_topmost_should_reassert(&[], true));
        assert!(!overlay_topmost_should_reassert(&shown, false));
        assert!(overlay_topmost_should_reassert(&shown, true));

        let hwnds = [0, 2, 3, 4, 0, 8];
        let wants = [true, true, false, true, true, false];
        let cal = OverlayCalibration::default();
        let key = rect_key(Some(anchor_at(10)), hwnds, &cal);
        let mut sync = OverlaySyncState::Unpositioned;
        assert!(sync.visible_hwnds().is_empty());
        assert!(!arm_overlay_topmost_timer(
            !sync.visible_hwnds().is_empty(),
            false
        ));
        let _ = sync.sync(key, true, hwnds, wants, frames([1, 2, 3, 4, 5, 6]));
        assert_eq!(sync.visible_hwnds(), vec![2, 4]);
        assert!(arm_overlay_topmost_timer(
            !sync.visible_hwnds().is_empty(),
            false
        ));
        assert!(!arm_overlay_topmost_timer(
            !sync.visible_hwnds().is_empty(),
            true
        ));

        let hidden = [false; OVERLAY_SURFACES];
        let _ = sync.sync(key, true, hwnds, hidden, frames([1, 2, 3, 4, 5, 6]));
        assert!(sync.visible_hwnds().is_empty());
        assert!(!overlay_topmost_should_reassert(
            &sync.visible_hwnds(),
            true
        ));

        let lost = rect_key(None, hwnds, &cal);
        let mut placed = OverlaySyncState::Unpositioned;
        let _ = placed.sync(key, true, hwnds, wants, frames([1, 2, 3, 4, 5, 6]));
        let _ = placed.sync(lost, false, hwnds, wants, [None; OVERLAY_SURFACES]);
        assert!(placed.visible_hwnds().is_empty());
        assert!(!overlay_topmost_should_reassert(
            &placed.visible_hwnds(),
            true
        ));
    }
}
