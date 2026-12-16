//! Static embedded vector assets for GPUI (`gpui::svg()`).
//!
//! All glyphs are Lucide 24x24 stroke SVGs included via `include_bytes!` and
//! served as `Cow::Borrowed` with zero heap allocation or extra dependencies.

use std::borrow::Cow;

use anyhow::Result;
use gpui::{AssetSource, SharedString};

pub struct Assets;

static ICONS: &[(&str, &[u8])] = &[
    (
        "icons/user.svg",
        include_bytes!("../../../assets/icons/user.svg"),
    ),
    (
        "icons/swords.svg",
        include_bytes!("../../../assets/icons/swords.svg"),
    ),
    (
        "icons/radio.svg",
        include_bytes!("../../../assets/icons/radio.svg"),
    ),
    (
        "icons/chart-line.svg",
        include_bytes!("../../../assets/icons/chart-line.svg"),
    ),
    (
        "icons/book-marked.svg",
        include_bytes!("../../../assets/icons/book-marked.svg"),
    ),
    (
        "icons/settings.svg",
        include_bytes!("../../../assets/icons/settings.svg"),
    ),
    (
        "icons/search.svg",
        include_bytes!("../../../assets/icons/search.svg"),
    ),
    (
        "icons/refresh-cw.svg",
        include_bytes!("../../../assets/icons/refresh-cw.svg"),
    ),
    (
        "icons/arrow-left-right.svg",
        include_bytes!("../../../assets/icons/arrow-left-right.svg"),
    ),
    (
        "icons/ban.svg",
        include_bytes!("../../../assets/icons/ban.svg"),
    ),
    (
        "icons/check.svg",
        include_bytes!("../../../assets/icons/check.svg"),
    ),
    (
        "icons/chevron-down.svg",
        include_bytes!("../../../assets/icons/chevron-down.svg"),
    ),
    (
        "icons/chevron-up.svg",
        include_bytes!("../../../assets/icons/chevron-up.svg"),
    ),
    (
        "icons/shield.svg",
        include_bytes!("../../../assets/icons/shield.svg"),
    ),
    (
        "icons/trees.svg",
        include_bytes!("../../../assets/icons/trees.svg"),
    ),
    (
        "icons/wand-sparkles.svg",
        include_bytes!("../../../assets/icons/wand-sparkles.svg"),
    ),
    (
        "icons/crosshair.svg",
        include_bytes!("../../../assets/icons/crosshair.svg"),
    ),
    (
        "icons/hand-heart.svg",
        include_bytes!("../../../assets/icons/hand-heart.svg"),
    ),
    (
        "icons/castle.svg",
        include_bytes!("../../../assets/icons/castle.svg"),
    ),
    (
        "icons/flame.svg",
        include_bytes!("../../../assets/icons/flame.svg"),
    ),
    (
        "icons/crown.svg",
        include_bytes!("../../../assets/icons/crown.svg"),
    ),
    (
        "icons/eye.svg",
        include_bytes!("../../../assets/icons/eye.svg"),
    ),
    (
        "icons/gem.svg",
        include_bytes!("../../../assets/icons/gem.svg"),
    ),
    (
        "icons/github.svg",
        include_bytes!("../../../assets/icons/github.svg"),
    ),
    (
        "icons/lock.svg",
        include_bytes!("../../../assets/icons/lock.svg"),
    ),
    (
        "icons/zap.svg",
        include_bytes!("../../../assets/icons/zap.svg"),
    ),
    (
        "icons/trending-up.svg",
        include_bytes!("../../../assets/icons/trending-up.svg"),
    ),
    (
        "icons/trending-down.svg",
        include_bytes!("../../../assets/icons/trending-down.svg"),
    ),
    ("icons/x.svg", include_bytes!("../../../assets/icons/x.svg")),
    (
        "icons/info.svg",
        include_bytes!("../../../assets/icons/info.svg"),
    ),
    (
        "icons/sparkles.svg",
        include_bytes!("../../../assets/icons/sparkles.svg"),
    ),
    (
        "icons/grip-vertical.svg",
        include_bytes!("../../../assets/icons/grip-vertical.svg"),
    ),
];

static ROLE_ICONS: &[(&str, &[u8])] = &[
    (
        "roles/position-top.svg",
        include_bytes!("../../../assets/roles/position-top.svg"),
    ),
    (
        "roles/position-top-base.svg",
        include_bytes!("../../../assets/roles/position-top-base.svg"),
    ),
    (
        "roles/position-jungle.svg",
        include_bytes!("../../../assets/roles/position-jungle.svg"),
    ),
    (
        "roles/position-middle.svg",
        include_bytes!("../../../assets/roles/position-middle.svg"),
    ),
    (
        "roles/position-middle-base.svg",
        include_bytes!("../../../assets/roles/position-middle-base.svg"),
    ),
    (
        "roles/position-bottom.svg",
        include_bytes!("../../../assets/roles/position-bottom.svg"),
    ),
    (
        "roles/position-bottom-base.svg",
        include_bytes!("../../../assets/roles/position-bottom-base.svg"),
    ),
    (
        "roles/position-utility.svg",
        include_bytes!("../../../assets/roles/position-utility.svg"),
    ),
];

fn all_assets() -> impl Iterator<Item = (&'static str, &'static [u8])> {
    ICONS.iter().copied().chain(ROLE_ICONS.iter().copied())
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        Ok(all_assets()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(bytes)))
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        Ok(all_assets()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(name))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_embedded_svg_loads_as_borrowed_bytes() {
        let assets = Assets;
        for (name, _) in all_assets() {
            let loaded = assets.load(name).unwrap().expect("asset should exist");
            assert!(matches!(loaded, Cow::Borrowed(_)));
            assert!(loaded.starts_with(b"<svg"));
        }
        assert!(assets.load("icons/nonexistent.svg").unwrap().is_none());
        assert!(assets.load("roles/nonexistent.svg").unwrap().is_none());
    }

    #[test]
    fn embedded_icons_paint_with_current_color() {
        for (name, bytes) in all_assets() {
            let svg = std::str::from_utf8(bytes).unwrap_or_else(|_| panic!("{name} is not UTF-8"));
            assert!(
                svg.contains("currentColor"),
                "{name} must paint with currentColor"
            );
            assert!(
                !svg.contains('#'),
                "{name} has a hardcoded hex fill or stroke"
            );
        }
    }

    #[test]
    fn every_svg_on_disk_is_registered() {
        for (relative_dir, prefix) in [("assets/icons", "icons/"), ("assets/roles", "roles/")] {
            let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(relative_dir);
            let mut on_disk = std::collections::BTreeSet::new();
            let entries = std::fs::read_dir(&dir)
                .unwrap_or_else(|err| panic!("read {}: {err}", dir.display()));
            for entry in entries {
                let entry = entry.unwrap_or_else(|err| panic!("read {}: {err}", dir.display()));
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if name.ends_with(".svg") {
                    on_disk.insert(format!("{prefix}{name}"));
                }
            }
            let mut registered = std::collections::BTreeSet::new();
            for (name, _) in all_assets() {
                if name.starts_with(prefix) {
                    registered.insert(name.to_string());
                }
            }
            let orphans: Vec<_> = on_disk.difference(&registered).cloned().collect();
            let missing: Vec<_> = registered.difference(&on_disk).cloned().collect();
            assert!(
                orphans.is_empty(),
                "orphaned svgs in {relative_dir}: {orphans:?}"
            );
            assert!(
                missing.is_empty(),
                "registered but absent on disk in {relative_dir}: {missing:?}"
            );
        }
    }
}
