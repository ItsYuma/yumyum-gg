# yumyum-gg (Bao.gg)

Native Windows Rust/GPUI League of Legends companion and in-game overlay (zero browser/Electron/Tauri runtime).

## Workspace Map
- `yumyum-core`: pure deterministic domain logic (gold, builds, draft, scoring, analytics, config). Zero UI/network/SQLite/Win32 deps.
- `yumyum-riot`: typed LCU (lockfile/WS/allowlisted writes), LCD (`127.0.0.1:2999`), Data Dragon.
- `yumyum-providers`: Riot API & YumYum API with SWR & singleflight.
- `yumyum-storage`: SQLite cache & config store.
- `yumyum-win32`: Win32 click-through overlays, hotkeys, League window tracking.
- `yumyum-app`: GPUI desktop app (`src/theme.rs`, `src/ui/shadcn.rs`, `src/ui/*_view.rs`).
- `yumyum-collector` / `yumyum-server`: batch match collector & Axum API server.

## Verification
Run `cargo clippy --workspace --all-targets` and `cargo test --workspace`. Repo, Riot ToS, WCAG contrast, SVG `currentColor`, raw-hex, and doc-hygiene guards run inside `cargo test`.

## Judgment Rules (Not Caught by Compiler)
- **Riot ToS & clean room**: never de-anonymize solo-queue champ select, never invent server stats, keep overlays click-through over Borderless Windowed League.
- **Pure core first**: put math, ranking, and formatting logic in pure deterministic functions (`yumyum-core` or view helpers) with finite bounds, sample-aware shrinkage (`analytics::empirical_bayes_rate`), and no panics on empty/zero inputs; keep GPUI `Render` closures thin.
- **Theme & GPUI craft**: support all 5 themes (4 dark + Paper light), route all colors through `theme::*`, compose from `ui::shadcn`, use `theme::mono()` for numbers, guard flexbox rows with `flex_shrink_0()` / `min_w(px(0.))`, and unit-test helpers without spawning a window.
