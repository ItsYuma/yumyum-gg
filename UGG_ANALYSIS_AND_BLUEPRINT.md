# U.GG Desktop (v2.3.21) Technical Analysis & Clean-Room Rebuild Blueprint for YumYum.gg

> **Scope:** Static reverse-engineering analysis of the locally installed U.GG Desktop application (`v2.3.21`, Electron `40.8.0`) focused exclusively on three target features for rebuilding in **YumYum.gg**:
> 1. **In-Game Gold Difference**
> 2. **In-Game Build Analysis, Proposal & Auto-Import**
> 3. **Player Profile Data, Analytics & Live Scouting**
>
> All unrelated subsystems (Valorant, Deadlock, WoW/Warchive, ads/CMP, jungle timers, skill-order overlays, highlights) are intentionally excluded except where they share core Electron/IPC plumbing.

---

## 1. Evidence & Investigation Ledger (REA)

Every claim in this document is grounded in static analysis of shipped artifacts on this machine and their matching version-pinned (`2.3.21`) frontend bundles. **No target binary was executed during this investigation**; runtime behavior claims are labeled as static observations, derivations, or inferences accordingly.

| Artifact | Path / Source | SHA-256 / Size | REA Evidence ID | Notes |
|---|---|---|---|---|
| `U.GG.exe` | `C:\Users\oohyu\AppData\Local\Programs\U.GG\U.GG.exe` | `2c5d72e5...ac7d04` (213.96 MB) | `ev_9c9db3e3bfb2bae2593b745afcb493b6c16d28622a47ed86503eafdd7a3cb5f5` | Electron `40.8.0` PE32+; `RunAsNode=on`, `EnableNodeCliInspectArguments=on`, `EnableEmbeddedAsarIntegrityValidation=off`, `OnlyLoadAppFromAsar=off` |
| `app.asar` | `C:\Users\oohyu\AppData\Local\Programs\U.GG\resources\app.asar` | `cfe6659d...e9f1` (4.62 MB) | `ev_e7352af6047f2c22e413a2e1260e2a64ebbaf6d5e8a478f2e62f4b8b3e20260a` (inventory), `ev_a53f66f5cfe8ff8a0efa7891271737e78d13ffc03f3d2af5a16146268a4e78a6` (extract), `ev_66ad851df60a1000703ce6f982a3f4931ff68a0016d25eca379acb0721a70314` (JS analysis) | 45 files, 18 dirs; main LoL module is `build/electron/262.js` (148 KB); host shell in `main.js` (3.70 MB), `preload.js`, `overlay-preload.js` |
| `UGG_LOL_API_32.node` | `resources\app.asar.unpacked\node_modules\@ugitgud\lol-game-module\dist\UGG_LOL_API_32.node` (`@ugitgud/lol-game-module@1.3.8`) | `358eb9b3...94fc` (106.63 MB) | `ev_b5a63737a9c1ac99584ae8afd151a87a6f6294467f84f3282be6ec30afbf8fde` (exports), `ev_b1ca6eb33a44285881159ff89df56e9c0355a71611948c3517e3093dc4a1cad2` (imports), `ev_9d13fe0a822538576adc4f88fad1b1d914a4604e9946ebd795a6114afc8483e4` (PE sections/overlay) | PE32+ x64 signed DLL (`UGG_LOL_API_32.dll`), 8 exports (`UGG_LOL_VG_GET_API`, `UGG_LOL_VG_MSG_PROC`, N-API), 7× 14.7 MB `.uggw00`–`.uggw06` + 2.59 MB `.ugg_api` + `.detourc`/`.detourd` |
| `ugg_native_interface_x64.node` | `resources\app.asar.unpacked\node_modules\@ugitgud\native-interface\dist\ugg_native_interface_x64.node` (`1.0.25`) | `0c3e4ac4...a728` (954 KB) | `ev_03a0b0090d187bfc2439a83bac39f529b99feea52501c53e4b077ca566625225` | 2 N-API exports (process monitor, OS helpers) |
| `ugg_render_interface_x64.node` | `resources\app.asar.unpacked\node_modules\@ugitgud\render-interface\dist\ugg_render_interface_x64.node` (`1.1.12`) | `896968e3...8b3b` (1.02 MB) | `ev_18ec7a9d17e1c75185867713b005dd894b2c0f1b940931a67ea93bc84ece9ef7` | Generic DX11 shell overlay (used by Valorant/Deadlock, **not** LoL) |
| Hosted Frontend Bundles (`v2.3.21`) | `https://static.bigbrain.gg/app/2.3.21/static/js/{ugg-league-of-legends-window-web.b3bad11c.js, ugg-league-of-legends-overlay-gold-diff.63791ab1.js, ugg-league-of-legends-overlay-build-order.05ede5b9.js, ugg-league-of-legends-overlay-game-stats.c03c53b8.js}` | 8.41 MB total | `ev_2dd29f6d4b93fc8126e16f75ff81fe9631d73785b3e3dc6f3683d600a6c985f2` | Exact version-pinned renderer bundles loaded by `AppWindow::loadURL` (observed in `%AppData%\U.GG\logs\main.log`) |

---

## 2. Executive Summary: How U.GG Actually Works (And What You Need to Rebuild)

The biggest architectural finding from inspecting both the local Electron shell and the hosted React bundles:

1. **U.GG is a thin Electron shell loading version-pinned React bundles from a CDN** (`https://static.bigbrain.gg/app/2.3.21/...`). Local `app.asar` contains only the main-process shell (`main.js`), the League backend bridge (`build/electron/262.js`), preloads, and unpacked native modules.
2. **All three target features work cleanly WITHOUT U.GG's Vanguard-whitelisted native DLL (`UGG_LOL_API_32.node`)**:
   - **In-Game Gold Difference** is **NOT** read from game memory. U.GG computes it purely as an **inventory-value ("realized gold") comparison** from Riot's official local **Live Client Data API** (`https://127.0.0.1:2999/liveclientdata/allgamedata`) multiplied by Data Dragon's `item.json` (`gold.total`). The native DLL is only used to pixel-anchor the overlay to the in-game Tab scoreboard (`SB_BG`) and match scoreboard row order top-to-bottom.
   - **In-Game Build Analysis & Proposal** is a **precomputed statistical build lookup** (`stats2.u.gg/lol/1.5/...` compact tuple JSON + optional GraphQL pro builds), NOT a live AI item solver. In-game progression simply counts your completed items and highlights whole build rows (Starting → Core+4th → 4th+5th → 5th+6th). Auto-import uses standard local **LCU REST endpoints** (`lol-item-sets`, `lol-perks`, `lol-champ-select`).
   - **Player Profile & Live Scouting** is a **GraphQL client** against `https://u.gg/api` keyed by Riot ID + platform region (detected automatically from LCU `/lol-summoner/v1/current-summoner` + `/riotclient/region-locale`). All core profile, rank, match history, timeline, and live-game participant data maps cleanly to Riot's official APIs (`account-v1`, `summoner-v4`, `league-v4`, `match-v5`, `spectator-v5`) + a lightweight backend cache/aggregator for search, LP history snapshots, custom tags/scores, and 10-player scouting.
3. **Why `UGG_LOL_API_32.node` is 106 MB:** It contains **seven 14.7 MB zero-initialized PE shared-memory sections** (`.uggw00`–`.uggw06`) — one offscreen framebuffer slot per Electron overlay window — plus `.ugg_api` (2.59 MB) and Microsoft Detours sections (`.detourc`/`.detourd`) to hook DX11 `Present`/`ResizeBuffers` and composite bitmaps inside the game's swap chain (enabling Exclusive Fullscreen overlays and pixel-locked HUD widgets). For **YumYum.gg**, using a standard Riot-ToS-safe **transparent, always-on-top, click-through OS overlay window over Borderless Windowed LoL** completely eliminates the need for any native DLL or game memory reads.

---

## 3. Core Desktop Architecture, Riot Client Integration & IPC Pipeline

### 3.1 Process & Window Topology

U.GG registers League of Legends as `@ugg/league-of-legends` (`slug: "ugg-league-of-legends"`, `manualRendering: true`), monitoring `League of Legends.exe`, `LeagueClient.exe`, and `LeagueClientUx.exe`.

| Surface | Window Class | Hosted URL (`2.3.21`) | Overlay Slot | Rendering Mode |
|---|---|---|---|---|
| Main LoL App (Profile, Champ Select, Builds, Live Game) | `AppWindow` (`BrowserWindow`, `contextIsolation: true`, `sandbox: true`, `preload.js`) | `.../ugg-league-of-legends-window-web.html` | N/A | Standard visible window (`1500×922`) |
| Game Stats Overlay (Gold/min, CS/min, KP, Vision, Level) | `OverlayWindow` (`offscreen: true`, `transparent: true`, `overlay-preload.js`) | `.../ugg-league-of-legends-overlay-game-stats.html` | `0` | Electron OSR `paint` → `api.SetBMP(0, ...)` |
| Build Proposal Overlay | `OverlayWindow` (`offscreen: true`) | `.../ugg-league-of-legends-overlay-build-order.html` | `1` | Electron OSR `paint` → `api.SetBMP(1, ...)` |
| Gold Diff Overlay | `OverlayWindow` (`offscreen: true`) | `.../ugg-league-of-legends-overlay-gold-diff.html` | `4` | Electron OSR `paint` → `api.SetBMP(4, ...)` |
| *(Out of scope)* | `OverlayWindow` | `skill-order` (`2`), `modern-skill-order` (`3`), `jungle-timers`, `overlay-settings` | `2, 3, 5, 6` | Same OSR pipeline |

```mermaid
flowchart LR
    subgraph Riot["Local Riot Processes"]
        LCU["LeagueClientUx.exe<br/>LCU HTTPS + WSS<br/>127.0.0.1:&lt;port&gt;"]
        LCD["League of Legends.exe<br/>Live Client Data API<br/>127.0.0.1:2999"]
        GAME["League of Legends.exe<br/>DX11 Swap Chain & HUD"]
    end

    subgraph Main["Electron Main Process (main.js + 262.js)"]
        LCUBus["LeagueOfLegendsEventBus<br/>REST + OnJsonApiEvent WS"]
        LCDPoll["LCD Poller<br/>allgamedata @ 200ms"]
        Native["UGG_LOL_API_32.node<br/>15ms tick / 250ms request<br/>SetBMP -> .uggw00..06"]
        Store["Local Storage & Config Sync<br/>%AppData%/U.GG/*.json"]
    end

    subgraph Renderers["Hosted React Renderers (static.bigbrain.gg/app/2.3.21)"]
        WebWin["window-web<br/>Profile / Champ Select / Builds"]
        GoldOv["overlay-gold-diff"]
        BuildOv["overlay-build-order"]
        StatsOv["overlay-game-stats"]
    end

    subgraph Cloud["U.GG & Riot Cloud"]
        GQL["https://u.gg/api (GraphQL)"]
        CDN["https://stats2.u.gg/lol/1.5<br/>static.bigbrain.gg/assets"]
    end

    LCU <--> LCUBus
    LCD --> LCDPoll
    GAME <--> Native

    LCUBus <-->|lcu-snapshot / fetch-lcu| WebWin
    LCDPoll -->|on-lcd-change| GoldOv
    LCDPoll -->|on-lcd-change| WebWin
    Native -->|api-snapshot / hotkey-event| GoldOv
    Native -->|api-snapshot| BuildOv
    Native -->|api-snapshot| StatsOv
    Store <-->|set-all-local-storage / storage-changed| WebWin
    Store -->|storage-changed| BuildOv
    WebWin <--> GQL
    WebWin <--> CDN
    GoldOv --> CDN
    BuildOv --> CDN
    StatsOv --> GQL
```

### 3.2 Riot Client Discovery & LCU Connection (`262.js`)

U.GG does **not** read Riot's `lockfile`. Instead, when `LeagueClientUx.exe` is detected:
1. Parses the process command line for `--app-port=<port>` and `--remoting-auth-token=<token>`.
2. Fallback 1: parses the newest `LeagueClientUx.log` under `<LoL Install>\Logs\LeagueClient Logs`.
3. Fallback 2: calls native `getProcessCommandLine(pid)` (`RemoteGetCommandLineW`).

Auth header: `Authorization: Basic base64("riot:" + token)`, TLS `rejectUnauthorized: false`.

- **WebSocket:** `wss://127.0.0.1:<port>/` → sends `[5, "OnJsonApiEvent"]`, emits `lcu-connect` after 2s, reconnects after 1s on error.
- **Bootstrap sequence (retried up to 50× at 400ms intervals until all succeed):**
  - `GET /lol-gameflow/v1/gameflow-phase`
  - `GET /lol-gameflow/v1/availability`
  - `GET /lol-summoner/v1/current-summoner` (requires `accountId`, `summonerId`, `summonerLevel`, `gameName`, `tagLine`)
  - `GET /riotclient/region-locale` (requires `locale`, `region`, `webLanguage`, `webRegion`)
  - `GET /lol-gameflow/v1/session` (extracts `queueId`)
- **Gameflow phase enum:** `None`, `Lobby`, `Matchmaking`, `ReadyCheck`, `ChampSelect`, `GameStart`, `InProgress`, `WaitingForStats`, `PreEndOfGame`, `EndOfGame`, `Reconnect`.
- **Key WebSocket URI subscriptions:**
  - `/lol-gameflow/v1/session` → updates phase & queue; focuses main window on `ChampSelect` if `makeTopMostOnChampSelect` is true.
  - `/lol-champ-select/v1/session` → fetches `GET /lol-summoner/v2/summoners?ids=[...]` for `myTeam` and builds normalized champ-select state (`myTeam`, `pickActions`, `banActions`, `allBans`, `myTeamBans`, `theirTeamBans`, `myTeamChampions`, `theirTeamChampions`, `myTeamCompletedPicks`, `theirTeamCompletedPicks`).
  - `/lol-end-of-game/v1/eog-stats-block` → triggers `PostGameTracker` and, for ranked games, fetches `/lol-ranked/v1/current-lp-change-notification`.

### 3.3 Live Client Data API (LCD) Polling (`262.js`)

U.GG polls **only one** Live Client Data endpoint:
- **`GET https://127.0.0.1:2999/liveclientdata/allgamedata`** (`rejectUnauthorized: false`).
- **Startup health check:** every `100 ms` until HTTP 200 (`ECONNREFUSED` = game not started; `ECONNRESET` = game quitting).
- **Steady-state polling:** every **`200 ms`**.
- **Deduplication:** compares against cached `state.lcd` via deep equality (`_.isEqual`); emits `on-lcd-change` only when changed.
- **No transformation:** stores and broadcasts the raw `allgamedata` JSON document verbatim.

### 3.4 What `UGG_LOL_API_32.node` Supplies vs Public Riot APIs

U.GG's native loop (`intervalMs: 15`, `throttleRateMs: 250`) calls `acquireApiSnapshot` every 15ms and `requestApiSnapshot` every 250ms, mapping raw data into `API_SNAPSHOT`:

| Data Field | `API_SNAPSHOT` (Native DLL) | Live Client Data (`allgamedata`) | LCU API | Needed for YumYum.gg? |
|---|---|---|---|---|
| 10-player items & inventory gold | **No** (local `item1..6` only) | **Yes** (`allPlayers[].items[]`) | No | **Yes — use LCD** |
| Local player current/unspent gold | `localPlayer.gold` (cumulative earned + start) | `activePlayer.currentGold` (unspent) | No | **Use LCD (`currentGold` + inventory)** |
| Local player level, abilities, KDA, CS, vision | `level`, `spellLevel1..4`, `myKills/Deaths/Assists`, `creepScore`, `visionScore` | `activePlayer.level`, `abilities`, `allPlayers[].scores` (`kills`, `deaths`, `assists`, `creepScore`, `wardScore`) | No | **Yes — use LCD** (`wardScore` = vision score!) |
| Game clock & mode | `gameTimeFloor`, `matchMode`, `queueId` | `gameData.gameTime`, `gameData.gameMode` | `session.gameData.queue.id` | **Yes — use LCD + LCU** |
| HUD / Scoreboard pixel rects (`SB_BG`, `sbT1P0..P4`) | **Yes** (memory GUI tree) | No | No | **No** (position overlay relative to game window rect) |
| DX11 `Present` OSR compositing (`.uggw00..06`) | **Yes** | No | No | **No** (use transparent OS window over Borderless Windowed) |
| Jungle camp respawn timers (`objMgr`) | **Yes** | Big objectives only (`Events`) | No | Out of scope |

### 3.5 LoL IPC Channel Contract (`preload.js`, `overlay-preload.js`, `262.js`)

| Channel | Direction | Purpose / Payload |
|---|---|---|
| `lcu-snapshot` | Main ↔ Renderer (`invoke` & `send`) | Full `state.lcu` (`isLauncherRunning`, `summonerInfo`, `launcherInfo`, `credentialInfo`) — *Note: YumYum.gg should NOT leak LCU auth tokens to renderers* |
| `fetch-lcu` | Renderer → Main (`invoke`) | `{ path, method, body }` proxy to `https://127.0.0.1:<port>` — *Note: YumYum.gg should expose typed allowlisted actions instead of an open proxy* |
| `get-lcd` / `lcd-snapshot` | Renderer → Main (`invoke`) | Returns cached `state.lcd` (`get-lcd`) or forces fresh fetch (`lcd-snapshot`) |
| `on-lcd-change` | Main → Renderer (`send`) | Raw `allgamedata` JSON pushed when changed (200ms poll, 100ms renderer throttle) |
| `api-snapshot` / `raw-api-snapshot` | Main → Overlays (`send`) | Processed / raw native snapshot (15ms acquire / 250ms refresh, 100ms renderer throttle) |
| `get-local-storage` / `set-all-local-storage` / `storage-changed` (`local-storage`) | Main ↔ All Windows | Cross-window shared JSON store syncing selected champ-select build (`savedCSMultiBuild`, `proBuildImport`, `lastSeenRole`, `gameSession`, import toggles) |
| `get-app-config` / `set-app-config` / `app-config` | Main ↔ All Windows | Persistent `%AppData%\U.GG\config.json` (hotkeys, overlay display modes, auto-import toggles) |
| `hotkey-event` | Main → Overlays (`send`) | Native hotkey dispatch (`InGameGoldDiff` Ctrl+G, `InGameBuild` Ctrl+K, `InGameStats` Ctrl+U, `InGameHold` Tab) |
| `on-overlay-event` / `on-window-event` | Overlay → Main (`send`) | Drag/mouse/visibility events for OSR overlays |

---

## 4. Feature 1: In-Game Gold Difference

### 4.1 Core Discovery: Realized Inventory Gold (Not Riot Total Gold)

U.GG's in-game **Lane & Team Gold Difference** overlay (`ugg-league-of-legends-overlay-gold-diff.63791ab1.js`) does **not** track unspent gold or Riot's hidden `totalGold` stat. Its own UI copy defines it as **"GD in champion inventory."**

- **Live player items:** `state.lcd.allPlayers[]` from `https://127.0.0.1:2999/liveclientdata/allgamedata`, reading `summonerName`, `team` (`"ORDER"` or `"CHAOS"`), and `items[]` (`itemID`, `count`).
- **Active player team:** Found by matching `allPlayers[i].summonerName === activePlayer.summonerName`.
- **Item prices:** Fetched from U.GG's Data Dragon mirror `https://static.bigbrain.gg/assets/lol/riot_static/{patch}/data/en_US/item.json` (standard Data Dragon `item.json` schema: `data[itemID].gold.total`).
- **Important:** `items[].price` from LCD is ignored, `activePlayer.currentGold` is ignored, and `mergeWithOrnnJson` is NOT called here.

### 4.2 Exact Formulas

#### Per-Player Inventory Gold
```ts
// For each player in allgamedata.allPlayers:
const nameKey = `${player.summonerName.split("#")[0]}-${player.team}`; // e.g. "Faker-ORDER"
const inventoryGold = player.items.reduce((sum, item) => {
  const unitPrice = itemDb[item.itemID]?.gold?.total || 0;
  const qty = item.count || 1; // Note: U.GG treats count === 0 as 1
  return sum + unitPrice * qty;
}, 0);
```

**Edge-case behavior observed in U.GG:**
- No special exclusion or repricing for **trinkets, boots, consumables (potions/control wards), support quest items, stacking items (Mejai's/Tear), or Ornn masterwork items**.
- Missing item IDs (e.g., an Ornn upgrade missing from `item.json`) contribute `0`.
- Sold items, quest gold, kill bounties, and unspent gold in pocket are **not** included.

#### Team Gold Difference
```ts
const allyTeamGold = sum(inventoryGold where p.team === activePlayer.team);
const enemyTeamGold = sum(inventoryGold where p.team !== activePlayer.team);
const teamGoldDiff = allyTeamGold - enemyTeamGold;
```
- **Bar layout:** Left displays `ORDER` total, right displays `CHAOS` total, center displays `Math.abs(allyTeamGold - enemyTeamGold)` with a directional arrow colored Blue (`#3273FA` → `#1549B6`) when `ORDER` leads and Red (`#FF4655` → `#E01D2D`) when `CHAOS` leads (hidden when diff is `0`).

#### Lane Opponent Gold Difference
- **How U.GG pairs opponents:** Native `processNativeApi` reads the 10 scoreboard name/KDA UI widgets sorted top-to-bottom (`sbT1P0..P4`, `sbT2P0..P4`), hardcodes Team 1 as `ORDER` and Team 2 as `CHAOS`, and diffs row `i` against row `i`:
  ```ts
  const t1Key = `${sbT1[i].name.split("#")[0]}-ORDER`;
  const t2Key = `${sbT2[i].name.split("#")[0]}-CHAOS`;
  const rowDiffT1 = allPlayersGold[t1Key] - allPlayersGold[t2Key];
  const rowDiffT2 = -rowDiffT1;
  ```
- **Clean-room replacement for YumYum.gg:** Since LCD `allPlayers[]` includes `position` (`TOP`, `JUNGLE`, `MIDDLE`, `BOTTOM`, `UTILITY`) in Summoner's Rift modes, pair opponents by `position` (falling back to array index `0..4` in ARAM or modes where `position` is empty, and optionally letting the user drag/swap lane pairs if players lane-swap in-game!).

### 4.3 Separate Feature: Local Player Gold/min Benchmark (`overlay-game-stats`)

Not to be confused with Gold Diff, U.GG's **Game Stats** overlay (`InGameStats`, `Ctrl+U`) shows personal **Gold/min** vs rank benchmark:
```ts
const startingGold = gameMode === "ARAM" ? 1400 : 500;
const minutes = Math.max(gameTimeFloor / 60, 1);
// U.GG reads cumulative native localPlayer.gold:
const goldPerMin = Math.max(nativeGold - startingGold, 0) / minutes;
```
- **Clean-room approximation for YumYum.gg:**
  ```ts
  const estimatedEarnedGold = activePlayer.currentGold + localInventoryGold - startingGold;
  const approxGoldPerMin = Math.max(estimatedEarnedGold, 0) / minutes;
  ```
  *(Note: slightly undercounts gold lost from selling starter/consumable items, or can be tracked more accurately by accumulating positive deltas of `currentGold` + item purchase deltas over time!)*

### 4.4 Overlay Presentation, Gating & Controls

- **Render gate:** Active when `gameTimeFloor > 1`, `!isGameOver`, `!isTFT && !isArena && !isClassic`, toggle is enabled, and scoreboard is visible (with a 500ms debounce after scoreboard resize).
- **Controls (`config.json`):**
  - `toggleGoldDiff` (default `true`), `dispGoldDiff` (`"always"` | `"hold"` | `"never"`, default `"always"`)
  - Hotkeys: `InGameGoldDiff` (`Ctrl+G`) toggles visibility; `InGameHold` (`Tab`) controls hold mode when `dispGoldDiff === "hold"`.
- **No history/smoothing:** Recomputed fresh on every throttled (100ms) update. *(Post-game gold graphs in the main window come from server-stored `match-v5` timeline frames `goldDifferenceFrames { timestamp, youValue, oppValue }`, not live capture.)*

---

## 5. Feature 2: In-Game Build Analysis, Proposal & Auto-Import

### 5.1 Build Data Sources & Decoded Schema

U.GG does **not** run a live item recommendation solver. It fetches precomputed patch-versioned JSON files from `https://stats2.u.gg/lol/1.5` (current patches) using version hashes discovered from:
- `https://static.bigbrain.gg/assets/lol/riot_patch_update/prod/ugg/ugg-api-versions.json` (keeps latest 3 patches; maps `versions[patch].overview`, `primary_roles`, `matchups`, `champion_ranking`).
- Static game data: `https://static.bigbrain.gg/assets/lol/riot_static/{patch}/data/{lang}/{item,champion,championFull,runesReforged,summoner}.json` and `stat-shards-v2.json`.

#### Exact Build URL Templates
```text
# General recommended build
https://stats2.u.gg/lol/1.5/overview/{patch}/{queue}/{championId}/{hash}.json

# Alternate damage-style build (ap | tank | ad | crit | lethality | onhit)
https://stats2.u.gg/lol/1.5/{damageType}-overview/{patch}/{queue}/{championId}/{hash}.json

# Lane-opponent matchup build (Ranked Solo & Ranked Flex only; recommended only)
https://stats2.u.gg/lol/1.5/overview/{patch}/{ranked_solo_5x5|ranked_flex_sr}/matchups/{selfId}_{oppId}/{hash}.json

# Primary roles per champion: { [championId]: [roleInt, ...] }
https://stats2.u.gg/lol/1.5/primary_roles/{patch}/{hash}.json

# Counter matchups list
https://stats2.u.gg/lol/1.5/matchups/{patch}/{queue}/{championId}/{hash}.json
```
*(Fallback: if a matchup file 404s, refetch general overview with `opp: "allChampions"`. Kayn forms use special champion IDs via `ct-overview`.)*

#### Lookup Hierarchy & Compact Tuple Schema
Each overview JSON is nested as:
```text
file[regionInt][rankInt][roleInt] = [tuple, lastUpdated]
```
- **Defaults in Champ Select:** `region = 12` (`world`), `rank = 17` (`emerald_plus`), `patch = latest`.
- **Role integers:** `1 = jungle`, `2 = support`, `3 = adc`, `4 = top`, `5 = mid`, `6 = none`, `7 = all`.
- **Mode overrides:** ARAM/URF/Arena force `rank = 8 (overall)` + `role = 6 (none)`. Normal/Draft/Blind/Clash remap to `ranked_solo_5x5`; Swiftplay/Quickplay/Normal force `rank = overall` while keeping role.

| Tuple Index | Decoded Field | Exact Structure |
|---|---|---|
| `0` | Runes | `[matches, wins, primaryStyleId, subStyleId, perkIds[]]` |
| `1` | Summoner Spells | `[matches, wins, [spell1Id, spell2Id]]` |
| `2` | Starting Items | `[matches, wins, [itemId, ...]]` (duplicates = count > 1) |
| `3` | Core Items | `[matches, wins, [itemId, ...]]` |
| `4` | Skill Order | `[matches, wins, orderString ("QWEQ..."), priorityString ("QWE")]` |
| `5` | Situational / Option Groups | 7 arrays: `[0]=4th`, `[1]=5th`, `[2]=6th` (each `[itemId, wins, matches]`), `[3]=consumables`, `[4]=Arena prismatics`, `[5]=tier-3 boots`, `[6]=extra options` |
| `6` | Overall Build W/L | `[wins, matches]` |
| `7` | Build Warning | warning flag/text |
| `8` | Stat Shards | `[matches, wins, [shard1, shard2, shard3]]` |
| `9` | Evolve Path (Kha'Zix / Kai'Sa / Viktor) | `[matches, wins, "QWE..."]` |
| `10` | Arena Partners | `[championId, top2s, matches, firsts, placementSum]` |
| `11` | Arena Augments | `[augmentId, unused, matches]` |
| `12` | Role Quest Time | numeric timing |

#### Pro Builds (Separate GraphQL Path)
- GraphQL `getProChampionMatchList` on `https://u.gg/api` (`championId`, `role`, `opponentChampionId`, `league`, `victoryOnly`, `pageNumber`).
- Returns `finalBuild`, `itemPath { itemId, timestamp, type }`, `completedItems`, `statShards`, `summonerSpells`, `skillOrders`, `runes`, `proInfo`.
- When selected, normalized into the exact same `rec_*` shape (`type: "PRO - KDA"`, hides 4th/5th/6th situational rows).

### 5.2 Build Selection & In-Game Analysis Logic

1. **Champ Select Selector (`wq(championId, queueId, role, opponentName, rank, buildType)`):**
   - Loads `recommended` + damage-style variants (`ap`, `tank`, `ad`, `crit`, `lethality`, `onhit`).
   - Filters out variants with insufficient sample size (`< 10` games on start or core, or `< 2` options in 4th/5th/6th lists), deduplicating cores by first non-boot item, keeping **at most 4 build options**.
   - Persists `{ savedCSMultiBuild, proBuildImport, lastSeenRole }` via IPC `set-all-local-storage` → `storage-changed` so the in-game overlay inherits the exact build chosen in champ select.
   - Clears `savedCSMultiBuild` and `lastSeenRole` once the client leaves `GameStart` / `InProgress` / `Reconnect`.
2. **In-Game Overlay Fallback:**
   - If `savedCSMultiBuild` exists and either the role matches `lastSeenRole` or the mode is special (ARAM/Arena/Swiftplay/URF/etc.), uses the saved champ-select build.
   - Otherwise fetches the general `recommended` build for `(champion, queue, role)` with **no opponent matchup**.
3. **In-Game Inventory Progress Analysis (`je` in `overlay-build-order`):**
   - U.GG reads the local player's 6 item IDs (from native `api-snapshot`, **not** LCD — though YumYum.gg should read `allgamedata.allPlayers` for the active player!), removes Poro-Snax (`2052`), and counts how many items are in the **Completed Items Set**.
   - **Completed Item Definition (from `item.json`):**
     - Has `specialRecipe`, **OR**
     - Non-zero `gold.base` AND is a boot with a `from` list, **OR**
     - Has `from` present, `into` empty/absent, and is NOT tagged `Consumable` / `consumed`, **OR**
     - Builds into an Ornn masterwork upgrade.
   - **Row Highlighting State Machine (debounced by 2 seconds):**

| Completed Item Count | Highlighted Build Rows |
|---|---|
| `0` (empty / starter only) | **Starting Items** |
| `1 – 3` | **Core Items** + **4th Item Options** |
| `4` | **4th Item Options** + **5th Item Options** |
| `5+` | **5th Item Options** + **6th Item Options** |

- **Notable U.GG Limitations (Opportunities for YumYum.gg to Surpass U.GG):**
  - U.GG does **not** checkmark individual owned items, walk component trees (`item.from`), calculate remaining gold needed to finish the next item (`item.gold.total - ownedComponentsGold - activePlayer.currentGold`), or dynamically recommend situational items (anti-heal, armor pen, MR, QSS) against the enemy team's actual damage composition/items! All of those can be built cleanly in YumYum.gg using **LCD `allgamedata` + Data Dragon `item.json`**.

### 5.3 LCU Auto-Import Implementation (`fetch-lcu`)

All three auto-imports execute during `ChampSelect` via local LCU REST calls (latched by recommendation key so unchanged builds aren't repeatedly rewritten):

1. **Item Sets (`autoImportItems`):**
   - `GET /lol-item-sets/v1/item-sets/{accountId}/sets`
   - Removes any existing set whose `title` contains `"U.GG - " + championName`, keeps up to 60 other sets, appends a custom set with 5 blocks (`Starting Items`, `Core Items`, `Fourth Item Options`, `Fifth Item Options`, `Sixth Item Options`), `associatedChampions: [championId]`, `associatedMaps: [12 if ARAM (450), 21 if Nexus Blitz (1300), else 11]`.
   - `PUT /lol-item-sets/v1/item-sets/{accountId}/sets` with the updated document.
2. **Rune Pages (`autoImportRunes`):**
   - `GET /lol-perks/v1/pages`
   - Finds any existing page whose name contains `Blitz`, `U.GG`, or `Porofessor` (or on POST failure, the first editable page) and deletes it via `DELETE /lol-perks/v1/pages/{id}`.
   - `POST /lol-perks/v1/pages` with `{ name, primaryStyleId, subStyleId, selectedPerkIds: [...primary, ...secondary, ...3shards] }`.
   - If `response.isValid`, sets active page via `PUT /lol-perks/v1/currentpage` with the raw numeric page ID as body.
3. **Summoner Spells (`autoImportSpells`):**
   - Skipped in Ultimate Spellbook (`queueId === 1400`) or if `summonerLevel` is below the spell's unlock level (Ghost/Heal: 1, Barrier/Exhaust: 4, Clarity/Snowball: 6, Flash/Teleport: 7, Cleanse/Ignite/Smite: 9).
   - Flash (`id: 4`) is placed on `spell2Id` (F) if `flashPreferenceF === true`, else `spell1Id` (D).
   - `PATCH /lol-champ-select/v1/session/my-selection` with `{ spell1Id, spell2Id }`.

---

## 6. Feature 3: Player Profile Data, Analytics & Live Scouting

### 6.1 Player Identity Resolution

1. **Local Player:** Spreads LCU `GET /lol-summoner/v1/current-summoner` (`accountId`, `summonerId`, `summonerLevel`, `gameName`, `tagLine`) + `GET /riotclient/region-locale` (`webRegion`, `locale`) into `lcu.summonerInfo` (falls back to persisted `lastLeagueClientProfile` when client is closed).
   - Region normalization maps shorthand (`na`, `euw`, `eune`, `lan`, `las`, `oce`, `tr`, `jp`, `br`, `ph`, `sg`, `th`, `tw`, `vn`, `me`) to Riot platform IDs (`na1`, `euw1`, `eun1`, `la1`, `la2`, `oc1`, `tr1`, `jp1`, `br1`, `ph2`, `sg2`, `th2`, `tw2`, `vn2`, `me1`; `kr` and `ru` unchanged).
2. **Champ Select Players:**
   - Allies: `GET /lol-summoner/v2/summoners?ids=[...]` using `myTeam` summoner IDs from `/lol-champ-select/v1/session`.
   - Enemies / Anonymized cells (`summonerId === 0`): displayed as `"Enemy Summoner N"`. U.GG does **not** de-anonymize Riot's champ-select lobby; champ-select enemy cards show only the *champion's* tier-list win rate.
3. **Live Game (All 10 Players):**
   - Scouting data comes from U.GG's backend `GetLiveGame` GraphQL query (which wraps Riot's Spectator API + U.GG's database join).
   - Manual search uses `react-autosuggest` (200ms debounce) calling `playerProfileSuggestions(query, regionId)` sorted by `rankScore`, with comma-separated multi-search (`/lol/multisearch`).

### 6.2 U.GG GraphQL API Surface (`https://u.gg/api`)

All player profile pages use Apollo GraphQL against `https://u.gg/api` (header `x-app-type: app_win`), keyed by lowercased `riotUserName`, `riotTagLine`, `regionId`, and `seasonId` (current `26`):

| Domain | GraphQL Operation(s) | Key Returned Fields |
|---|---|---|
| **Profile Overview & Ranks** | `getSummonerProfile` (`fetchProfileRanks` + `profileInitSimple`), `getPlayerRanks`, `getPlayerOverallRanking`, `historicRanks`, `getSummonerRankSnapshots`, `getPlayerLP`, `UpdatePlayerProfile` *(query, `network-only`)* | `playerInfo` (`puuidV4`, `iconId`, `summonerLevel`, `riotUserName`, `riotTagLine`), `rankScores` (`queueType`, `tier`, `rank`, `lp`, `wins`, `losses`, `promoProgress`, `lastUpdatedAt`), `overallRanking`, `lpTrack` |
| **Match History** | `FetchMatchSummaries` (`fetchPlayerMatchSummaries`) | Paginated `matchSummaries`: KDA, `cs`, `jungleCs`, `gold`, `damage`, `visionScore`, `killParticipation`, `level`, `items`, `runes`, `primaryStyle`, `subStyle`, `summonerSpells`, `role`, `queueType`, `matchDuration`, `matchCreationTime`, `maximumKillStreak`, `psHardCarry`, `psTeamPlay`, `lpInfo`, `teamA`/`teamB` rosters |
| **Match Detail & Timelines** | `match`, `matchPageExtraData` (`fetchPostgameTags`, `fetchPerformanceScore`) | `allPlayerRanks`, `historicalData` (gold/CS/XP/KA difference frames `{ timestamp, youValue, oppValue }`), `metricsData` (per-minute totals), `timelineData` (kill/objective/ward events), `itemPath`/`finishedItems`, `postGameData` (`carryPercentage`), `teamOverviews` |
| **Champion Pool** | `getPlayerStats` (`fetchPlayerStatistics`), `getProfileChampion`, `FetchPlayedWith` | `basicChampionPerformances` (aggregated kills/deaths/assists/CS/gold/damage/multikills/wins/games/lpAvg per champ), `championStatistic` (CS/gold/XP@15, duo & opponent matchups). **Note:** U.GG does **not** display Riot Champion Mastery points. |
| **Live Game & Multi-Search** | `GetLiveGame`, `LiveGameExists`, `LiveGameTags`, `GetMultisearch` | Per-player `currentSeasonRankScore`, `previousSeasonRankScore`, `championWins/Losses`, `championStats`, `currentRole`, `onRole`, `roleDatas`, `isAnonEnabled`, `runes`, `spells`, `tagList { tag, type, category, meta }`, `winsLastFifteen`, `winstreak`, `bestChamps`/`worstChamps` |
| **In-Game Benchmarks** | `GetMinuteByMinuteTierData` | Minute-by-minute arrays (`goldMinuteData`, `csMinuteData`, `kpMinuteData`, `wardsMinuteData`, `xpMinuteData`, KDA arrays) by `(championId, queueType, tier, role)` |

### 6.3 Client-Side Formulas, Scoring & Analytics Logic

#### Standard Match & Champion Pool Formulas
- **KDA:** If `deaths === 0 && (kills + assists) > 0` → `"Perfect"`, else `((kills + assists) / deaths).toFixed(2)`.
  - Color tiers: Perfect or `>= 5` (`#FF9B00`), `>= 3` (`#3273FA`), `>= 1` (white).
- **CS/min:** `Math.round(((cs + jungleCs) / (matchDuration / 60)) * 10) / 10`.
- **Remake detection:** `matchDuration <= 270` seconds (4m 30s).
- **Win-rate color tiers:** `>= 70%` (`#FF9B00`), `>= 60%` (`#3273FA`), `>= 55%` (`#7EA4F4`), `>= 45%` (`#CDDCFE`), `< 40%` (red/pink on role line).

#### Player Tags, Badges & Performance Scores
- **Tags (`OTP`, `Hot Streak`, `Good CS`, `Vulnerable`, etc.):** **100% server-computed.** The client renders `{ tag, type, category, meta }` directly from `LiveGameTags` and `fetchPostgameTags` (substituting `%champion`). No tag thresholds live in the client bundle.
- **Autofill indicator:** Uses server boolean `onRole` from `GetLiveGame` (`"<role> Main"` vs `"<role> Off-Role"`).
- **Hard Carry & Teamplay Scores:** Server-computed (`fetchPerformanceScore`) with baseline **`Avg: 75`**:
  - **Hard Carry sub-metrics:** Gold Share, Damage Share, Final Level Diff vs lane opponent.
  - **Teamplay sub-metrics:** Kill Participation, Vision Score, Efficiency (`kpOverGs = KP / GoldShare`).
  - **MVP/ACE Carry Medal:** `carryScore = Math.round((hardCarry + teamplay) / 2)`; highest score on each team gets the medal (special highlight when `>= 2` players exceed `120`).

#### Live Game Head-to-Head Lane Advantage (Client-Side Formula)
U.GG computes lane matchup favorites locally in the Live Game tab:
- **Elo numeric score:** Tier base (`Iron: 0`, `Bronze: 400`, `Silver: 800`, `Gold: 1200`, `Platinum: 1600`, `Diamond: 2000`, `Master+: 2400`) + Division (`I: 300`, `II: 200`, `III: 100`, `IV: 0`) + `LP`. Unranked = `800`.
- **Composite lane score:**
  ```ts
  seasonScore = seasonWinRate * Math.log(seasonGames);
  championScore = champWinRate * Math.log(champGames)
    + (champWinRate >= 0.7 && champGames >= 5 ? (champWinRate - seasonWinRate) * Math.log(champGames) : 0);
  eloBonus = (oppUnranked && elo <= 800) ? 0 : Math.max(eloDiff, 0) / 250;
  totalScore = seasonScore + championScore + eloBonus;
  ```
  Higher score wins the lane (tie-break: champion WR → season WR).

#### Live Personal Stat Benchmarks (`overlay-game-stats`)
Compares live stats (`s = gameTimeFloor`, `c = max(s/60, 1)`, `u = floor(s/60)`, `d = ceil((s+1)/60)`, `f = max(ceil(s/60) - 2, 1)`) against `GetMinuteByMinuteTierData` (default tier `EMERALD`):
- **Gold/min:** `max(gold - G0, 0) / c` vs `(goldMinuteData[u] - G0) / max(ARAM ? d-1 : d, 1)` (`G0 = 1400` ARAM, `500` SR).
- **CS/min:** `creepScore / c` vs `csMinuteData[u] / f`.
- **Kill Participation:** `100 * (kills + assists) / teamKills` vs `100 * kpMinuteData[u]`.
- **Vision/min:** `visionScore / c` vs `wardsMinuteData[u] / f` (hidden on ARAM).
- **Level:** Linearly interpolates `xpMinuteData` within the current minute and maps via exact XP thresholds:
  - **SR (Lvl 1→18):** `[0, 280, 660, 1140, 1720, 2400, 3180, 4060, 5040, 6120, 7300, 8580, 9960, 11440, 13020, 14700, 16480, 18360]`
  - **ARAM (Lvl 3→18):** `[0, 478, 988, 1738, 2518, 3398, 4378, 5458, 6638, 7918, 9298, 10778, 12358, 14038, 15818, 17698]`

#### Post-Game LP Tracking (`PostGameTracker`)
- **Immediate post-game LP delta:** On `EndOfGame` for ranked matches, reads LCU `GET /lol-ranked/v1/current-lp-change-notification` (`leaguePointsDelta`).
- **Historical LP delta reconstruction:** Diffs consecutive rank snapshots (`420` Solo / `440` Flex): handles placements (`<= 5` games post-13.13), promo series, division changes (`newLp - oldLp ± 100`), and apex Master+ resets (`75 LP` rollover).

---

## 7. Clean-Room Implementation Blueprint for YumYum.gg

This blueprint gives you **100% of the three requested features** cleanly, with **zero native game hooks**, **zero memory reading**, and **full Riot Games ToS compliance**.

### 7.1 Recommended Tech Stack

| Layer | Recommendation | Why |
|---|---|---|
| **Desktop Shell** | **Tauri (Rust + React/TS)** or **Electron (Node + React/TS)** | Both support transparent, always-on-top, click-through overlay windows (`setIgnoreMouseEvents` / `set_ignore_cursor_events`), OS global hotkeys (`Ctrl+G`, `Ctrl+K`, `Tab` listener), and local LCU/LCD HTTPS polling. Tauri uses ~10× less RAM while League is running. |
| **Overlay Strategy** | **Borderless Windowed Overlay Windows** positioned relative to the `League of Legends (TM) Client` (`RiotWindowClass`) HWND rect | Safe under Vanguard & Riot ToS. Trade-off vs U.GG: requires League in **Borderless** (the default for most players) instead of Exclusive Fullscreen, and anchors to the game window geometry instead of reading internal `SB_BG` coordinates. |
| **Local Riot Bridge** | **LCU Client** (read `lockfile` or `LeagueClientUx.exe` cmdline `--app-port`/`--remoting-auth-token`) + **LCD Poller** (`https://127.0.0.1:2999/liveclientdata/allgamedata` @ 200–500ms) | Supplies 100% of local identity, champ-select allies/picks/bans, auto-import writes, live 10-player items, active player gold/level/skills/KDA/CS/vision, and game clock. |
| **Static Game Data** | **Riot Data Dragon** (`ddragon.leagueoflegends.com`) + **CommunityDragon** (`raw.communitydragon.org`) | Cached once per patch: `item.json` (item prices `gold.total`, component recipes `from`/`into`, icons), `champion.json`, `runesReforged.json`, `summoner.json`. |
| **Backend API (Small Service)** | **Lightweight Node/Go/Rust API + Postgres/Redis** wrapping official **Riot Games Developer API** | Keeps your Riot API key off the client, caches match/profile lookups, stores rank snapshots for LP history, computes champion build aggregates & player tags, and avoids rate-limit exhaustion during 10-player live scouting. |

### 7.2 Data Mapping: Official Riot APIs vs Backend Aggregation

| YumYum.gg Feature | Local Client (LCU / LCD) | Official Riot API | Backend / DB Needed? |
|---|---|---|---|
| **Team Gold Diff (Inventory)** | `allgamedata.allPlayers[].items[]` + Data Dragon `item.json` (`gold.total`) | None | **No** (100% local) |
| **Lane Gold Diff (Inventory)** | `allgamedata.allPlayers[]` paired by `position` (`TOP/JUNGLE/MIDDLE/BOTTOM/UTILITY`) + manual swap toggle | None | **No** (100% local) |
| **Local Gold/min & Live Stats** | `activePlayer.currentGold`, `allPlayers[].scores` (`creepScore`, `wardScore`, KDA), `gameData.gameTime` | Optional rank benchmark table | Optional (for tier benchmarks) |
| **Champ Select Detection & Auto-Import** | LCU WebSocket (`OnJsonApiEvent`) + `lol-item-sets`, `lol-perks`, `lol-champ-select/v1/session/my-selection` | None | **No** (100% local) |
| **Recommended & Matchup Builds** | Current champ, role, enemy picks (Champ Select) + local items & `currentGold` (LCD) | Aggregate `match-v5` by `(patch, queue, rank, champion, role, opponent)` | **Yes** (or start by ingesting Riot `match-v5` high-elo matches into a compact build JSON per champion/patch) |
| **In-Game Build Progress & Next-Buy Advisor** | LCD `allPlayers[]` items + `activePlayer.currentGold` + Data Dragon `item.from`/`gold.total` | None | **No** (100% local — and can **outperform U.GG** with owned checkmarks, component tree tracking, and "gold left to buy"!) |
| **Player Profile Overview & Ranks** | LCU `current-summoner` + `region-locale` for auto-login | `account-v1`, `summoner-v4`, `league-v4`, `champion-mastery-v4` | Cache recommended; **required** for fuzzy search & historical LP snapshots |
| **Match History, Timelines & Champ Pool** | End-of-game LP via LCU `/lol-ranked/v1/current-lp-change-notification` | `match-v5` (match + timeline) | Cache strongly recommended to aggregate per-season champion pool & avoid rate limits |
| **Live 10-Player Scouting & Player Tags** | LCU champ select (allies) + LCD `allPlayers` (names/champs in-game) | `spectator-v5` + batched `league-v4` + recent `match-v5` | **Yes** — batch-fetches & caches all 10 players and computes custom YumYum.gg tags (`OTP`, `Hot Streak`, `Autofilled`, `High CS`, `Duo`, Carry Score) |

### 7.3 Suggested MVP Architecture & Build Order for YumYum.gg

1. **Phase 1 — Local Riot Core (`lcu-client` + `lcd-poller` + `ddragon-cache`):**
   - Implement LCU lockfile/cmdline discovery, WebSocket `OnJsonApiEvent` phase state machine, and `allgamedata` 250ms poller with deep-equality diffing.
   - Load Data Dragon `item.json` on startup to build the `itemPriceMap`, `completedItemSet`, and `componentTreeMap`.
2. **Phase 2 — In-Game Gold Difference Overlay (100% Local MVP):**
   - Transparent click-through overlay anchored to League's window rect (toggled via `Ctrl+G` or `Tab` hold).
   - Compute real-time `ORDER` vs `CHAOS` inventory gold diff + role-paired lane gold diffs (with a small "swap lane" button when teams lane-swap).
3. **Phase 3 — Build Proposal Engine & LCU Auto-Import:**
   - Build a lightweight backend job (or initial static dataset from Riot `match-v5`) serving compact per-champion/role/matchup builds (runes, shards, spells, starting, core, situational 4th/5th/6th, skill order).
   - Implement LCU auto-import for Item Sets, Rune Pages (cleanly managing a single `"YumYum.gg - ..."` page), and Summoner Spells (respecting Flash D/F preference + level gates).
   - Upgrade the in-game build overlay beyond U.GG: mark owned items, show remaining component gold needed (`nextItemCost - ownedComponents - activePlayer.currentGold`), and tag enemy damage profile (AP/AD/Healing/Tanks) to highlight matching situational items.
4. **Phase 4 — Player Profile & Live Scouting:**
   - Backend service proxying Riot `account-v1`, `summoner-v4`, `league-v4`, `match-v5`, and `spectator-v5` with Postgres/Redis caching and LP snapshots.
   - Implement profile overview, match history + post-game gold-diff timeline chart (`match-v5` timeline), champion pool table, and custom deterministic player tags (e.g., OTP `> 60%` recent games on 1 champ, Hot/Cold Streak `>= 3` W/L in a row, Autofill check via recent role share, Carry Score from gold/damage/KP/vision share).

---

*Analysis orchestrated by Gemini 4 Neon (Antigravity) using REA MCP static analysis and four parallel Grok 4.7 (`xhigh`, Grok Build) research workers.*
