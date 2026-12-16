//! Desktop window lifecycle.
//!
//! The main window is a normal GPUI surface. The overlay windows are borderless
//! popups: click-through, non-activating, and repositioned only when the League
//! window rect or HUD calibration changes. Entering a match drops the main window
//! so its GPU surface goes away; End of Game, a return to idle, or Ctrl+Shift+Y
//! brings it back.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

use gpui::{
    App, Bounds, Context, Entity, Global, Point, Subscription, Window, WindowBackgroundAppearance,
    WindowBounds, WindowHandle, WindowKind, WindowOptions, prelude::*, px, size,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use yumyum_core::GameflowPhase;
use yumyum_win32::{
    HotkeyHandle, TrackerHandle, apply_click_through_overlay_styles, set_overlay_rect,
    set_overlay_visible,
};

use crate::overlay_layout::{OverlayCalibration, overlay_frames};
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
    main_window: Option<WindowHandle<MainWindowView>>,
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
    rect_key: Option<RectKey>,
    gold_shown: bool,
    build_shown: bool,
    skill_shown: bool,
    trinket_shown: bool,
    benchmark_shown: bool,
    live_shown: bool,
    opening_main: bool,
    want_main: bool,
    hibernated: bool,
    seen_phase: GameflowPhase,
    seen_toggle: u64,
    seen_hibernate: u64,
    #[allow(dead_code)]
    subscription: Option<Subscription>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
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
            main_window: None,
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
            rect_key: None,
            gold_shown: false,
            build_shown: false,
            skill_shown: false,
            trinket_shown: false,
            benchmark_shown: false,
            live_shown: false,
            opening_main: false,
            want_main: false,
            hibernated: false,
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
            if should_hibernate(phase, previous, hibernate_enabled) {
                tracing::info!("hibernating the main window for the match");
                self.close_main(cx, true);
            } else if should_restore_main(phase) && self.hibernated {
                tracing::info!("restoring the main window");
                self.hibernated = false;
                self.open_main(cx);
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
        if self.main_window.is_some() || self.opening_main {
            let (in_game, enabled) = {
                let state = self.state.read(cx);
                (
                    state.gameflow_phase == GameflowPhase::InProgress,
                    state.config.hibernate_main_window_in_game,
                )
            };
            self.close_main(cx, in_game && enabled);
        } else {
            self.open_main(cx);
        }
    }

    fn open_main(&mut self, cx: &mut Context<Self>) {
        self.want_main = true;
        self.hibernated = false;
        if self.main_window.is_some() || self.opening_main {
            return;
        }
        self.opening_main = true;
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
                shell.opening_main = false;
                match result {
                    Ok(handle) => {
                        shell.main_window = Some(handle);
                        if shell.want_main {
                            cx.activate(true);
                        } else {
                            let hibernate = shell.hibernated;
                            shell.close_main(cx, hibernate);
                        }
                    }
                    Err(err) => tracing::error!("main window failed to open: {err:#}"),
                }
                shell.sync_overlays(cx);
            })
            .ok();
        })
        .detach();
    }

    fn close_main(&mut self, cx: &mut Context<Self>, hibernate: bool) {
        self.want_main = false;
        self.hibernated = hibernate;
        self.suppress_quit.store(true, Ordering::Relaxed);
        if let Some(handle) = self.main_window.take()
            && let Err(err) = handle.update(cx, |_, window, _| window.remove_window())
        {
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
        let gold_hwnd = self.gold_hwnd.load(Ordering::Acquire);
        let build_hwnd = self.build_hwnd.load(Ordering::Acquire);
        let skill_hwnd = self.skill_hwnd.load(Ordering::Acquire);
        let trinket_hwnd = self.trinket_hwnd.load(Ordering::Acquire);
        let benchmark_hwnd = self.benchmark_hwnd.load(Ordering::Acquire);
        let live_hwnd = self.live_hwnd.load(Ordering::Acquire);
        let key = rect_key(
            plan.anchor,
            [
                gold_hwnd,
                build_hwnd,
                skill_hwnd,
                trinket_hwnd,
                benchmark_hwnd,
                live_hwnd,
            ],
            &cal,
        );
        let mut ops: Vec<Win32OverlayOp> = Vec::new();
        let frames = plan.anchor.map(|rect| overlay_frames(rect, &cal));
        let surfaces = [
            (gold_hwnd, plan.gold_show, frames.map(|frame| frame.gold)),
            (build_hwnd, plan.build_show, frames.map(|frame| frame.build)),
            (skill_hwnd, plan.skill_show, frames.map(|frame| frame.skill)),
            (
                trinket_hwnd,
                plan.trinket_show,
                frames.map(|frame| frame.trinket),
            ),
            (
                benchmark_hwnd,
                plan.benchmark_show,
                frames.map(|frame| frame.benchmark),
            ),
            (live_hwnd, plan.live_show, frames.map(|frame| frame.live)),
        ];
        let shown = [
            self.gold_shown,
            self.build_shown,
            self.skill_shown,
            self.trinket_shown,
            self.benchmark_shown,
            self.live_shown,
        ];
        if self.rect_key != Some(key) {
            self.rect_key = Some(key);
            for (hwnd, visible, frame) in surfaces {
                if hwnd == 0 {
                    continue;
                }
                match frame {
                    Some(frame) => ops.push(Win32OverlayOp::SetRect {
                        hwnd,
                        x: frame.x,
                        y: frame.y,
                        width: frame.width,
                        height: frame.height,
                        visible,
                    }),
                    None => ops.push(Win32OverlayOp::SetVisible {
                        hwnd,
                        visible: false,
                    }),
                }
            }
            let anchored = plan.anchor.is_some();
            self.gold_shown = anchored && plan.gold_show;
            self.build_shown = anchored && plan.build_show;
            self.skill_shown = anchored && plan.skill_show;
            self.trinket_shown = anchored && plan.trinket_show;
            self.benchmark_shown = anchored && plan.benchmark_show;
            self.live_shown = anchored && plan.live_show;
        } else if plan.anchor.is_some() {
            let wants = [
                plan.gold_show,
                plan.build_show,
                plan.skill_show,
                plan.trinket_show,
                plan.benchmark_show,
                plan.live_show,
            ];
            for (index, (hwnd, _, _)) in surfaces.into_iter().enumerate() {
                if shown[index] != wants[index] && hwnd != 0 {
                    ops.push(Win32OverlayOp::SetVisible {
                        hwnd,
                        visible: wants[index],
                    });
                }
            }
            self.gold_shown = plan.gold_show;
            self.build_shown = plan.build_show;
            self.skill_shown = plan.skill_show;
            self.trinket_shown = plan.trinket_show;
            self.benchmark_shown = plan.benchmark_show;
            self.live_shown = plan.live_show;
        }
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
    }
}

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
