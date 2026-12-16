use std::sync::{Arc, OnceLock};

use gpui::{Image, ImageFormat, SharedString};

mod builds_view;
mod champion_detail_view;
mod charts;
mod draft_view;
mod format;
pub mod glyph;
mod live_roster;
mod live_view;
mod main_window;
mod names;
mod overlays;
mod post_game_view;
mod profile_view;
pub mod role_icon;
mod rune_editor;
pub(crate) mod rune_matrix;
mod settings_view;
pub mod shadcn;
mod text_input;

pub use main_window::MainWindowView;
pub use overlays::{
    BENCHMARK_OVERLAY_HEIGHT, BENCHMARK_OVERLAY_WIDTH, BUILD_OVERLAY_HEIGHT, BUILD_OVERLAY_WIDTH,
    BenchmarkOverlayView, BuildOverlayView, GOLD_BASE_HEIGHT, GOLD_BASE_WIDTH, GoldDiffOverlayView,
    LIVE_OVERLAY_HEIGHT, LIVE_OVERLAY_WIDTH, LiveOverlayView, SKILL_OVERLAY_HEIGHT,
    SKILL_OVERLAY_WIDTH, SkillUpOverlayView, TRINKET_OVERLAY_HEIGHT, TRINKET_OVERLAY_WIDTH,
    TrinketOverlayView,
};

pub(crate) fn t(text: impl Into<SharedString>) -> SharedString {
    text.into()
}

pub(crate) fn brand_icon() -> Arc<Image> {
    static ICON: OnceLock<Arc<Image>> = OnceLock::new();
    ICON.get_or_init(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../../../../assets/yumbao-icon-128.png").to_vec(),
        ))
    })
    .clone()
}
