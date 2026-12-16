//! Official Riot position icons, tinted through `theme::*`.

use gpui::{
    AnyElement, AnyView, App, ClickEvent, Context, ElementId, FontWeight, IntoElement, Rgba,
    SharedString, Window, div, prelude::*, px, rgb, svg,
};
use yumyum_core::Role;

use crate::theme;
use crate::ui::t;

/// Pixel size of a role icon. Values are whole pixels so GPUI does not sub-pixel scale them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleIconSize {
    /// 14px compact mark.
    #[allow(dead_code)]
    Sm,
    /// Rows, filter chips, omni-search, and the Live lane spine.
    Md,
    /// Draft seat cards.
    Lg,
}

impl RoleIconSize {
    pub const fn px(self) -> f32 {
        match self {
            Self::Sm => 14.0,
            Self::Md => 16.0,
            Self::Lg => 20.0,
        }
    }

    fn pixels(self) -> gpui::Pixels {
        px(self.px())
    }
}

/// Tint applied to a role icon. Every arm reads the active theme, so one call works on all five.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoleTone {
    Muted,
    Normal,
    Active,
    Ghost,
}

impl RoleTone {
    pub fn color(self) -> Rgba {
        match self {
            Self::Muted => theme::muted_fg(),
            Self::Normal => theme::foreground(),
            Self::Active => theme::primary(),
            Self::Ghost => theme::with_alpha(theme::palette().muted_foreground, 0.40),
        }
    }

    /// Inactive lane bars: same RGB as [`Self::color`] at 35% alpha.
    pub fn base_color(self) -> Rgba {
        let color = self.color();
        Rgba {
            a: color.a * 0.35,
            ..color
        }
    }
}

/// Asset path for a lane icon. `Role::All` and `Role::None` have no Riot position mark.
pub const fn role_icon_path(role: Role) -> Option<&'static str> {
    match role {
        Role::Top => Some("roles/position-top.svg"),
        Role::Jungle => Some("roles/position-jungle.svg"),
        Role::Mid => Some("roles/position-middle.svg"),
        Role::Adc => Some("roles/position-bottom.svg"),
        Role::Support => Some("roles/position-utility.svg"),
        Role::All | Role::None => None,
    }
}

/// Dim base layer for Top, Mid, and Bot. GPUI paints each SVG as one tint, so the
/// half-opacity lane bars live in their own asset and take [`RoleTone::base_color`].
pub const fn role_icon_base_path(role: Role) -> Option<&'static str> {
    match role {
        Role::Top => Some("roles/position-top-base.svg"),
        Role::Mid => Some("roles/position-middle-base.svg"),
        Role::Adc => Some("roles/position-bottom-base.svg"),
        Role::Jungle | Role::Support | Role::All | Role::None => None,
    }
}

/// Hover label for an icon-only role mark.
pub const fn role_tooltip_label(role: Role) -> &'static str {
    match role {
        Role::Top => "Top",
        Role::Jungle => "Jungle",
        Role::Mid => "Mid",
        Role::Adc => "Bot",
        Role::Support => "Support",
        Role::All => "All",
        Role::None => "None",
    }
}

/// Lane icon. Top, Mid, and Bot stack a dim base under the active stroke.
pub fn role_icon(role: Role, size: RoleIconSize, tone: RoleTone) -> impl IntoElement {
    let side = size.pixels();
    match (role_icon_path(role), role_icon_base_path(role)) {
        (Some(active_path), Some(base_path)) => div()
            .relative()
            .size(side)
            .flex_shrink_0()
            .child(
                svg()
                    .path(base_path)
                    .absolute()
                    .inset_0()
                    .size(side)
                    .text_color(tone.base_color()),
            )
            .child(
                svg()
                    .path(active_path)
                    .absolute()
                    .inset_0()
                    .size(side)
                    .text_color(tone.color()),
            )
            .into_any_element(),
        (Some(active_path), None) => svg()
            .path(active_path)
            .size(side)
            .text_color(tone.color())
            .flex_shrink_0()
            .into_any_element(),
        (None, _) => div().size(side).flex_shrink_0().into_any_element(),
    }
}

/// Icon-sized hit target that shows [`role_tooltip_label`] on hover.
pub fn role_icon_with_tooltip(
    id: impl Into<ElementId>,
    role: Role,
    size: RoleIconSize,
    tone: RoleTone,
) -> AnyElement {
    let side = size.pixels();
    div()
        .id(id)
        .size(side)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .tooltip(role_name_tooltip(role))
        .child(role_icon(role, size, tone))
        .into_any_element()
}

/// GPUI 0.3 tooltip builder for a role name.
pub fn role_name_tooltip(role: Role) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label = role_tooltip_label(role);
    move |_window, app| app.new(|_| RoleNameTip { label }).into()
}

/// Lane filter chip. `Role::All` stays text-only; the five lanes pair the icon with the label.
pub fn role_filter_chip(
    id: impl Into<ElementId>,
    role: Role,
    label: impl Into<SharedString>,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let p = theme::palette();
    let (bg, fg) = if active {
        (rgb(p.accent), theme::primary())
    } else {
        (theme::with_alpha(p.background, 0.0), theme::muted_fg())
    };
    let hover_fg = theme::foreground();
    div()
        .id(id)
        .h(px(24.))
        .px(px(10.))
        .min_w(px(0.))
        .rounded(px(6.))
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .text_xs()
        .whitespace_nowrap()
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .bg(bg)
        .text_color(fg)
        .hover(move |style| {
            if active {
                style
            } else {
                style.text_color(hover_fg)
            }
        })
        .cursor(gpui::CursorStyle::PointingHand)
        .on_click(on_click)
        .when(role_icon_path(role).is_some(), |chip| {
            chip.child(role_icon(
                role,
                RoleIconSize::Md,
                if active {
                    RoleTone::Active
                } else {
                    RoleTone::Muted
                },
            ))
        })
        .child(div().min_w(px(0.)).flex_shrink_0().child(label.into()))
        .into_any_element()
}

struct RoleNameTip {
    label: &'static str,
}

impl Render for RoleNameTip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .bg(theme::card_bg())
            .border_1()
            .border_color(theme::border())
            .shadow_md()
            .text_size(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .text_color(theme::foreground())
            .child(t(self.label))
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AssetSource, Rgba, rgb};
    use yumyum_core::{Role, ThemeId};

    use super::*;
    use crate::assets::Assets;
    use crate::theme::{self, palette_for, set_active_theme};

    struct RestoreTheme(ThemeId);

    impl Drop for RestoreTheme {
        fn drop(&mut self) {
            set_active_theme(self.0);
        }
    }

    #[test]
    fn lane_paths_and_fallback_roles() {
        assert_eq!(role_icon_path(Role::Top), Some("roles/position-top.svg"));
        assert_eq!(
            role_icon_path(Role::Jungle),
            Some("roles/position-jungle.svg")
        );
        assert_eq!(role_icon_path(Role::Mid), Some("roles/position-middle.svg"));
        assert_eq!(role_icon_path(Role::Adc), Some("roles/position-bottom.svg"));
        assert_eq!(
            role_icon_path(Role::Support),
            Some("roles/position-utility.svg")
        );
        assert_eq!(role_icon_path(Role::All), None);
        assert_eq!(role_icon_path(Role::None), None);

        let mut seen = std::collections::BTreeSet::new();
        for role in Role::LANES {
            let path = role_icon_path(role).expect("lane has an icon");
            assert!(seen.insert(path), "duplicate path {path}");
        }
        assert_eq!(seen.len(), 5);
    }

    #[test]
    fn tooltip_labels_use_player_facing_names() {
        assert_eq!(role_tooltip_label(Role::Top), "Top");
        assert_eq!(role_tooltip_label(Role::Jungle), "Jungle");
        assert_eq!(role_tooltip_label(Role::Mid), "Mid");
        assert_eq!(role_tooltip_label(Role::Adc), "Bot");
        assert_eq!(role_tooltip_label(Role::Support), "Support");
        assert_eq!(role_tooltip_label(Role::All), "All");
        assert_eq!(role_tooltip_label(Role::None), "None");
    }

    #[test]
    fn sizes_are_whole_pixels() {
        assert_eq!(RoleIconSize::Sm.px(), 14.0);
        assert_eq!(RoleIconSize::Md.px(), 16.0);
        assert_eq!(RoleIconSize::Lg.px(), 20.0);
        for size in [RoleIconSize::Sm, RoleIconSize::Md, RoleIconSize::Lg] {
            let px = size.px();
            assert!(px.is_finite() && px > 0.0);
            assert_eq!(px, px.round(), "{size:?} must be an integer pixel size");
            assert_eq!(px.fract(), 0.0);
        }
    }

    #[test]
    fn bundled_role_svgs_are_current_color_masks() {
        for role in Role::LANES {
            let path = role_icon_path(role).unwrap();
            assert_flat_role_mask(path, &asset_svg(path));
            if let Some(base) = role_icon_base_path(role) {
                assert_flat_role_mask(base, &asset_svg(base));
            }
        }
    }

    #[test]
    fn active_layers_are_pairwise_distinct() {
        let mut layers = Vec::new();
        for role in Role::LANES {
            let path = role_icon_path(role).unwrap();
            let svg = asset_svg(path);
            layers.push((role, svg_geometry(&svg), svg));
        }

        let top = layers
            .iter()
            .find(|(role, _, _)| *role == Role::Top)
            .unwrap();
        let bot = layers
            .iter()
            .find(|(role, _, _)| *role == Role::Adc)
            .unwrap();
        assert_ne!(top.1, bot.1, "Top and Bot active geometry collapsed");
        assert_ne!(
            top.2.as_bytes(),
            bot.2.as_bytes(),
            "Top and Bot active bytes match"
        );

        for (index, left) in layers.iter().enumerate() {
            for right in layers.iter().skip(index + 1) {
                let left_role = left.0;
                let right_role = right.0;
                assert_ne!(
                    left.1, right.1,
                    "{left_role:?} and {right_role:?} share active geometry"
                );
                assert_ne!(
                    left.2, right.2,
                    "{left_role:?} and {right_role:?} share active bytes"
                );
            }
        }

        assert!(
            top.2.contains(TOP_ACTIVE_POINTS),
            "Top active polygon changed"
        );
        assert!(
            bot.2.contains(BOT_ACTIVE_POINTS),
            "Bot active polygon changed"
        );
        let mid = layers
            .iter()
            .find(|(role, _, _)| *role == Role::Mid)
            .unwrap();
        assert!(
            mid.2.contains(MID_ACTIVE_POINTS),
            "Mid active polygon changed"
        );
    }

    #[test]
    fn two_layer_roles_split_base_from_active() {
        assert_eq!(
            role_icon_base_path(Role::Top),
            Some("roles/position-top-base.svg")
        );
        assert_eq!(
            role_icon_base_path(Role::Mid),
            Some("roles/position-middle-base.svg")
        );
        assert_eq!(
            role_icon_base_path(Role::Adc),
            Some("roles/position-bottom-base.svg")
        );
        assert_eq!(role_icon_base_path(Role::Jungle), None);
        assert_eq!(role_icon_base_path(Role::Support), None);
        assert_eq!(role_icon_base_path(Role::All), None);
        assert_eq!(role_icon_base_path(Role::None), None);

        let expected = [
            (Role::Top, TOP_ACTIVE_POINTS, TOP_BASE_PATH),
            (Role::Mid, MID_ACTIVE_POINTS, MID_BASE_PATH),
            (Role::Adc, BOT_ACTIVE_POINTS, BOT_BASE_PATH),
        ];
        let mut bases = Vec::new();
        for (role, active_points, base_path_d) in expected {
            let active = asset_svg(role_icon_path(role).unwrap());
            let base = asset_svg(role_icon_base_path(role).unwrap());
            assert_ne!(
                active.as_bytes(),
                base.as_bytes(),
                "{role:?} base bytes match the active layer"
            );
            assert_ne!(
                svg_geometry(&active),
                svg_geometry(&base),
                "{role:?} base geometry matches the active layer"
            );
            assert!(active.contains(active_points), "{role:?} active geometry");
            assert!(
                !active.contains("<path"),
                "{role:?} active layer still has the base path"
            );
            assert!(base.contains(base_path_d), "{role:?} base geometry");
            assert!(
                !base.contains("<polygon"),
                "{role:?} base layer still has the active polygon"
            );
            assert!(
                !base.contains("opacity"),
                "{role:?} base still bakes opacity"
            );
            bases.push((role, base));
        }
        for (index, left) in bases.iter().enumerate() {
            for right in bases.iter().skip(index + 1) {
                let left_role = left.0;
                let right_role = right.0;
                assert_ne!(
                    left.1.as_bytes(),
                    right.1.as_bytes(),
                    "{left_role:?} and {right_role:?} base bytes match"
                );
                assert_ne!(
                    svg_geometry(&left.1),
                    svg_geometry(&right.1),
                    "{left_role:?} and {right_role:?} base geometry matches"
                );
            }
        }
    }

    #[test]
    fn base_color_scales_alpha_to_thirty_five_percent() {
        let _restore = RestoreTheme(theme::active_theme());
        for id in ThemeId::ALL {
            set_active_theme(*id);
            for tone in [
                RoleTone::Muted,
                RoleTone::Normal,
                RoleTone::Active,
                RoleTone::Ghost,
            ] {
                let color = tone.color();
                let base = tone.base_color();
                assert_eq!(base.r, color.r, "{id:?} {tone:?} red");
                assert_eq!(base.g, color.g, "{id:?} {tone:?} green");
                assert_eq!(base.b, color.b, "{id:?} {tone:?} blue");
                let base_alpha = base.a;
                let tone_alpha = color.a;
                assert!(
                    (base_alpha - tone_alpha * 0.35).abs() < 1e-5,
                    "{id:?} {tone:?} alpha {base_alpha} should be 35% of {tone_alpha}"
                );
                assert!(color.a > 0.0, "{id:?} {tone:?}");
                assert!(base.a < color.a, "{id:?} {tone:?} base should be quieter");
            }
        }
    }

    #[test]
    fn tones_follow_the_active_theme_and_stay_legible() {
        let _restore = RestoreTheme(theme::active_theme());
        for id in ThemeId::ALL {
            set_active_theme(*id);
            let palette = palette_for(*id);
            assert_eq!(RoleTone::Muted.color(), theme::muted_fg());
            assert_eq!(RoleTone::Normal.color(), theme::foreground());
            assert_eq!(RoleTone::Active.color(), theme::primary());

            let ghost = RoleTone::Ghost.color();
            let muted = theme::muted_fg();
            assert!((ghost.a - 0.40).abs() < 1e-5, "{id:?} ghost alpha");
            assert!((ghost.r - muted.r).abs() < 1e-5, "{id:?} ghost red");
            assert!((ghost.g - muted.g).abs() < 1e-5, "{id:?} ghost green");
            assert!((ghost.b - muted.b).abs() < 1e-5, "{id:?} ghost blue");

            let normal = opaque_hex(RoleTone::Normal.color());
            let muted_hex = opaque_hex(RoleTone::Muted.color());
            let active = opaque_hex(RoleTone::Active.color());
            assert!(
                contrast(normal, palette.background) >= 4.5,
                "{id:?} normal on background"
            );
            assert!(
                contrast(normal, palette.card) >= 4.5,
                "{id:?} normal on card"
            );
            assert!(
                contrast(muted_hex, palette.background) >= 4.5,
                "{id:?} muted on background"
            );
            assert!(
                contrast(active, palette.background) >= 4.5,
                "{id:?} active on background"
            );
            let active_on_accent = contrast(active, palette.accent);
            if *id == ThemeId::Paper {
                assert!(
                    active_on_accent >= 4.5,
                    "Paper active label on accent is {active_on_accent}"
                );
                assert!(
                    contrast(muted_hex, palette.card) >= 4.5,
                    "Paper muted on card"
                );
                assert!(
                    contrast(normal, palette.secondary) >= 7.0,
                    "Paper normal on secondary"
                );
            } else {
                assert!(
                    active_on_accent >= 3.0,
                    "{id:?} active on accent is {active_on_accent}"
                );
            }

            for surface in [palette.background, palette.secondary, palette.muted] {
                let painted = opaque_hex(rgb(surface).blend(ghost));
                let ratio = contrast(painted, surface);
                assert!(
                    ratio > 1.45,
                    "{id:?} ghost should stay visible on {surface:#08x}: {ratio}"
                );
                assert!(
                    ratio < 3.0,
                    "{id:?} ghost should stay quiet on {surface:#08x}: {ratio}"
                );
                assert_ne!(painted, surface);
            }
        }
    }

    const TOP_ACTIVE_POINTS: &str = "points=\"4 4 4.003 28.045 9 23 9 9 23 9 28.045 4.003 4 4\"";
    const MID_ACTIVE_POINTS: &str = "points=\"25 4 4 25 4 30 9 30 30 9 30 4 25 4\"";
    const BOT_ACTIVE_POINTS: &str =
        "points=\"29.997 5.955 25 11 25 25 11 25 5.955 29.997 30 30 29.997 5.955\"";
    const TOP_BASE_PATH: &str = "d=\"M21,14H14v7h7V14Zm5-3V26L11.014,26l-4,4H30V7.016Z\"";
    const MID_BASE_PATH: &str =
        "d=\"M30,12.968l-4.008,4L26,26H17l-4,4H30ZM16.979,8L21,4H4V20.977L8,17,8,8h8.981Z\"";
    const BOT_BASE_PATH: &str = "d=\"M13,20h7V13H13v7ZM4,4V26.984l3.955-4L8,8,22.986,8l4-4H4Z\"";

    fn asset_svg(path: &str) -> String {
        let bytes = Assets
            .load(path)
            .unwrap()
            .unwrap_or_else(|| panic!("{path} missing from Assets"));
        String::from_utf8(bytes.into_owned()).unwrap_or_else(|_| panic!("{path} is not UTF-8"))
    }

    fn assert_flat_role_mask(path: &str, svg: &str) {
        assert!(svg.starts_with("<svg"), "{path}");
        assert!(svg.contains("currentColor"), "{path}");
        assert!(!svg.contains('#'), "{path} still has a hex color");
        assert!(
            svg.contains("viewBox=\"0 0 34 34\""),
            "{path} changed viewBox"
        );
        assert!(svg.contains("width=\"34\""), "{path}");
        assert!(svg.contains("height=\"34\""), "{path}");
        assert!(
            !svg.contains("opacity"),
            "{path} must stay a flat mask; GPUI applies the layer alpha"
        );
    }

    fn svg_geometry(svg: &str) -> String {
        let mut geometry = String::new();
        for key in ["d=\"", "points=\""] {
            let mut rest = svg;
            while let Some(start) = rest.find(key) {
                let value = &rest[start + key.len()..];
                let end = value.find('"').expect("unterminated svg attribute");
                geometry.push_str(&value[..end]);
                geometry.push('|');
                rest = &value[end..];
            }
        }
        assert!(!geometry.is_empty(), "svg has no path or polygon geometry");
        geometry
    }

    fn opaque_hex(color: Rgba) -> u32 {
        let r = (color.r * 255.0).round() as u32;
        let g = (color.g * 255.0).round() as u32;
        let b = (color.b * 255.0).round() as u32;
        (r << 16) | (g << 8) | b
    }

    fn contrast(a: u32, b: u32) -> f32 {
        fn channel(c: f32) -> f32 {
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        }
        fn luminance(hex: u32) -> f32 {
            let r = channel(((hex >> 16) & 0xFF) as f32 / 255.0);
            let g = channel(((hex >> 8) & 0xFF) as f32 / 255.0);
            let b = channel((hex & 0xFF) as f32 / 255.0);
            0.2126 * r + 0.7152 * g + 0.0722 * b
        }
        let l1 = luminance(a);
        let l2 = luminance(b);
        let (hi, lo) = if l1 > l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }
}
