<img src="assets/icon.svg" width="64" height="64" alt="">

# YumYum.gg

Ultra-lean, GPU-accelerated League of Legends (and future TFT) desktop companion & in-game overlay built in **Rust + Zed's GPUI (`0.3.0`)**.

Designed from the ground up for **zero FPS impact** and **minimal RAM footprint**—no Chromium, no Electron, no DLL injection, and 100% Riot Games ToS compliant.

## Features

- **In-Game Realized Gold Difference Overlay (`Ctrl+G` / Hold `Tab`)**
  - Polls Riot's official local Live Client Data API (`https://127.0.0.1:2999/liveclientdata/allgamedata`) with fast `FxHasher` byte fingerprinting (skips JSON parsing & repaints whenever data is unchanged).
  - Computes Team Gold Diff (`ORDER` vs `CHAOS`) and Lane-by-Lane Gold Diffs priced from Data Dragon `item.json`, plus personal live `GPM / CS/m / KP% / Vis/m`.
  - Supports manual lane swaps in the Live Game view when enemies lane-swap.
- **In-Game Build Analysis, Proposals & LCU Auto-Import (`Ctrl+K`)**
  - Decodes precomputed champion build variants (`Recommended`, `AP`, `Tank`, `AD`, `Crit`, `Lethality`, `On-Hit`, plus lane-opponent matchups) and tracks live inventory progression.
  - Goes beyond static build strips by checking owned items and walking Data Dragon `from` component trees to compute exact **remaining gold needed** and a **`BUY NOW`** indicator from `activePlayer.currentGold`.
  - One-click **LCU Auto-Import** for Item Sets, Rune Pages (`YumYum.gg - ...`), and Summoner Spells (with Flash D/F preference and summoner-level unlock gates).
- **Player Profile, Match History, Champion Pool & Live Scouting**
  - Auto-detects the logged-in League summoner via LCU (`/lol-summoner/v1/current-summoner` + `/riotclient/region-locale`).
  - **Hybrid Data Provider**: works out-of-the-box with zero API key via public endpoints, and switches cleanly to the official Riot Games Developer API (`account-v1`, `summoner-v4`, `league-v4`, `match-v5`, `spectator-v5`) once you add a key in Settings.
  - Embedded **SQLite (`rusqlite`)** local cache with WAL mode, capped 2 MB page cache (`cache_size = -2000`, `mmap_size = 0`), LP snapshot history, and recent searches.
- **Multi-Game Architecture (TFT-Ready)**
  - Every storage table (`cached_profiles`, `lp_snapshots`, `recent_searches`, `tft_comps_cache`), queue detector, Riot API route, and UI shell is partitioned by `GameId` (`Lol | Tft`).

## Performance Architecture

| Mechanism | Impact |
|---|---|
| **No Chromium / Electron** | Native Rust + GPUI (`DirectComposition`) binary instead of 200+ MB Electron shell + 400–800 MB Chromium processes |
| **2-Thread Tokio Runtime** | Fixed `worker_threads(2)` I/O runtime shared across LCU, LCD, Data Dragon, and HTTP providers |
| **Event-Driven Repaints** | Zero animation loops; `cx.notify()` runs only on actual data diffs (`0%` idle GPU/CPU) |
| **Game Mode Auto-Hibernation** | Automatically closes the main desktop window GPU surface during `InProgress` matches; restores on `EndOfGame` or `Ctrl+Shift+Y` |
| **Click-Through Win32 Overlays** | `WS_EX_LAYERED \| WS_EX_TRANSPARENT \| WS_EX_NOACTIVATE \| WS_EX_TOPMOST` over Borderless Windowed LoL (`SetWindowPos` with `SWP_NOACTIVATE`) |
| **Zero-Busy-Wait Hotkeys** | Win32 `MsgWaitForMultipleObjects(..., INFINITE)` when idle; wakes at 35 ms only while LoL is focused AND a `Hold Tab` overlay is active |

## Hotkeys

| Shortcut | Action |
|---|---|
| `Ctrl + G` | Toggle Gold Difference overlay |
| `Ctrl + K` | Toggle Build Advisor overlay |
| `Ctrl + Shift + Y` | Show / hide Main Desktop window (wakes from Game Mode hibernation) |
| `Tab` (Hold) | Show overlays configured to `Hold` mode while League is focused |

> **Tip:** Click **Preview Overlays** in the top bar to test both transparent click-through overlays immediately without being inside a live League match.

## Workspace Layout

- [`crates/yumyum-core`](crates/yumyum-core) — Domain models (`LoL` + `TFT`), realized gold-diff math, component-tree build advisor, head-to-head & LP formulas, provider traits.
- [`crates/yumyum-storage`](crates/yumyum-storage) — Low-RAM embedded SQLite persistence (`yumyum.db` in `%LOCALAPPDATA%\yumyum\YumYumGG\data\`).
- [`crates/yumyum-riot`](crates/yumyum-riot) — Loopback LCU discovery/REST/WebSocket, allowlisted auto-import, Live Client Data poller, Data Dragon client.
- [`crates/yumyum-providers`](crates/yumyum-providers) — Hybrid `UggProvider` + official `RiotApiProvider` + bounded in-memory TTL cache + `StubTftProvider`.
- [`crates/yumyum-win32`](crates/yumyum-win32) — Pure `windows-sys` click-through overlay styles, `RiotWindowClass` window tracker, and global hotkeys.
- [`crates/yumyum-app`](crates/yumyum-app) — GPUI `0.3.0` desktop UI, transparent overlays, and Game Mode hibernation controller.

## Build & Run

Requires Rust `1.100.1` (pinned in [`rust-toolchain.toml`](rust-toolchain.toml)) on Windows (`x86_64-pc-windows-msvc`).

```powershell
# Run all workspace unit tests
cargo test --workspace

# Build optimized release binary
cargo build --release --bin yumyum-gg

# Launch YumYum.gg
.\target\release\yumyum-gg.exe
```

For full reverse-engineering findings from U.GG Desktop v2.3.21, see [`UGG_ANALYSIS_AND_BLUEPRINT.md`](UGG_ANALYSIS_AND_BLUEPRINT.md).
