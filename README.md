<p align="center">
  <img src="assets/yumbao-icon-128.png" width="84" height="84" alt="Bao.gg">
</p>

<h1 align="center">Bao.gg</h1>

<p align="center">
  A lightweight League of Legends companion and in-game overlay built in Rust.
</p>

---

## Why Bao.gg exists

Most League of Legends companions, such as U.GG and DPM, bundle a full web browser. That browser often uses 500 MB to 1 GB of RAM and drops your frame rate in teamfights.

Bao.gg gives you the same companion experience without the weight. It runs as a native Windows app with zero FPS impact and uses less than 100 MB of RAM.

Bao.gg follows the Riot Games Terms of Service. It uses only official Riot APIs and never injects code into the game client.

## What Bao.gg does

Bao.gg covers your match from champion select to the post-game screen. These are the core features:

- **Live gold difference overlay**: Tracks team gold and lane-by-lane gold differences in real time, along with your gold per minute, CS per minute, kill participation, and vision per minute.
- **In-game build advisor**: Recommends item paths for your champion and matchup, checks the items you already own, and shows the exact gold you need to finish your next item.
- **One-click client import**: Sends recommended runes, item sets, and summoner spells straight to the League client.
- **Visual rune editor**: Lets you inspect and tweak rune pages before you import them.
- **Champion tier lists and draft view**: Shows patch tier lists, champion breakdowns, and live champion select scouting.
- **Player profiles and match history**: Auto-detects your logged-in account and tracks your recent matches, champion pool, and LP history.
- **Automatic game mode**: Closes the main desktop window when a match starts so your GPU stays focused on League, then restores it when the match ends.
- **Click-through overlays**: Draws transparent overlays on top of borderless windowed League without stealing focus from the game.

## Hotkeys

You can control the overlays and main window from anywhere in Windows.

| Shortcut | Action |
|---|---|
| `Ctrl + G` | Toggle the Gold Difference overlay |
| `Ctrl + K` | Toggle the Build Advisor overlay |
| `Ctrl + Shift + Y` | Show or hide the main window |
| `Ctrl + Shift + L` | Hold to show the Live roster overlay. Rebind it in Settings. Never Alt+X. |
| Hold `Tab` | Show overlays set to hold mode while League is in focus |

To test the overlays outside a match, click **Preview Overlays** in the top bar.

## Build from source

You need Windows (`x86_64`) and the Rust toolchain pinned in [`rust-toolchain.toml`](rust-toolchain.toml).

1. Clone the repository and open it in PowerShell.
2. Build the release binary:

```powershell
cargo build --release --bin yumyum-gg
```

3. Launch Bao.gg:

```powershell
.\target\release\yumyum-gg.exe
```

## License

MIT
