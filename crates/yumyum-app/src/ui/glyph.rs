//! Typed vector glyph helpers backed by [`crate::assets::Assets`].

use gpui::{Rgba, Svg, prelude::*, px, svg};
use yumyum_core::Role;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum Glyph {
    User,
    Swords,
    Radio,
    ChartLine,
    BookMarked,
    Settings,
    Search,
    Refresh,
    ArrowLeftRight,
    Ban,
    Check,
    ChevronDown,
    ChevronUp,
    Shield,
    Trees,
    Wand,
    Crosshair,
    HandHeart,
    Castle,
    Flame,
    Crown,
    Eye,
    Gem,
    Github,
    Lock,
    Zap,
    TrendUp,
    TrendDown,
    X,
    Info,
    Sparkles,
    GripVertical,
}

impl Glyph {
    pub const fn path(self) -> &'static str {
        match self {
            Self::User => "icons/user.svg",
            Self::Swords => "icons/swords.svg",
            Self::Radio => "icons/radio.svg",
            Self::ChartLine => "icons/chart-line.svg",
            Self::BookMarked => "icons/book-marked.svg",
            Self::Settings => "icons/settings.svg",
            Self::Search => "icons/search.svg",
            Self::Refresh => "icons/refresh-cw.svg",
            Self::ArrowLeftRight => "icons/arrow-left-right.svg",
            Self::Ban => "icons/ban.svg",
            Self::Check => "icons/check.svg",
            Self::ChevronDown => "icons/chevron-down.svg",
            Self::ChevronUp => "icons/chevron-up.svg",
            Self::Shield => "icons/shield.svg",
            Self::Trees => "icons/trees.svg",
            Self::Wand => "icons/wand-sparkles.svg",
            Self::Crosshair => "icons/crosshair.svg",
            Self::HandHeart => "icons/hand-heart.svg",
            Self::Castle => "icons/castle.svg",
            Self::Flame => "icons/flame.svg",
            Self::Crown => "icons/crown.svg",
            Self::Eye => "icons/eye.svg",
            Self::Gem => "icons/gem.svg",
            Self::Github => "icons/github.svg",
            Self::Lock => "icons/lock.svg",
            Self::Zap => "icons/zap.svg",
            Self::TrendUp => "icons/trending-up.svg",
            Self::TrendDown => "icons/trending-down.svg",
            Self::X => "icons/x.svg",
            Self::Info => "icons/info.svg",
            Self::Sparkles => "icons/sparkles.svg",
            Self::GripVertical => "icons/grip-vertical.svg",
        }
    }

    pub const fn for_role(role: Role) -> Self {
        match role {
            Role::Top => Self::Shield,
            Role::Jungle => Self::Trees,
            Role::Mid => Self::Wand,
            Role::Adc => Self::Crosshair,
            Role::Support => Self::HandHeart,
            Role::All | Role::None => Self::Swords,
        }
    }
}

pub fn glyph(g: Glyph, size: f32, color: Rgba) -> Svg {
    svg()
        .path(g.path())
        .size(px(size))
        .text_color(color)
        .flex_shrink_0()
}
