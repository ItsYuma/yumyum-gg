# DPM Desktop (v1.9.26) Technical Analysis & Clean-Room Rebuild Blueprint for YumYum.gg

> **Scope:** Static reverse-engineering of the locally installed DPM desktop app (`dpmlol-app` `1.9.26`, Electron `41.7.1`) and of the champion-select modules shipped by the hosted `https://dpm.lol` frontend. The feature under the microscope is **Draft Analysis**. Native capture, OCR, and the recorder are documented only so their role is not mistaken for draft logic.
>
> **Phase 1 does not change YumYum.gg application code.** The rebuild plan in section 7 is for a later implementation pass and uses only OP.GG, the Riot developer API, the local LCU and Live Client Data APIs, Data Dragon, and deterministic scoring in `yumyum-core`. It does not call any DPM endpoint.

Claims are tagged **Observed** (bytes or source text), **Derived** (a mechanical consequence of observed code), **Inferred** (the best reading when the code does not say it outright), or **Unknown**. Static inspection did not execute `DPM.exe`, did not inject into League, and did not read `%AppData%\DPM` profiles, cookies, tickets, or account files.

---

## 1. Evidence & Investigation Ledger (REA)

| Artifact | Path / Source | SHA-256 / Size | REA Evidence ID | Notes |
|---|---|---|---|---|
| `DPM.exe` | `C:\Users\oohyu\AppData\Local\Programs\DPM\DPM.exe` | `a70e83a2ca9c121fb75d1fa4945583aed199070c3983ebc12043b3e04a86a27f` (223,083,720 bytes) | `ev_8ce69c9451a92a1a1b7e9c7b30fc0550b0a2f5a658fa66bd855df9d3fb006393` (fuses), `ev_9b0461b5f601c03bf6a53ce5a64fcf435570b9e610347da541a3819fee24eee9` (hardening) | Electron `41.7.1` PE32+ x64. Fuses: `RunAsNode=disabled`, `EnableCookieEncryption=enabled`, `EnableNodeOptionsEnvironmentVariable=disabled`, `EnableNodeCliInspectArguments=disabled`, `EnableEmbeddedAsarIntegrityValidation=enabled`, `OnlyLoadAppFromAsar=enabled`, `GrantFileProtocolExtraPrivileges=enabled`, `WasmTrapHandlers=enabled`. Hardening: dynamic base, high-entropy VA, NX, and Guard CF are set. Authenticode directory is present; this inspection does not verify the signature. |
| `app.asar` | `...\DPM\resources\app.asar` | `85e12e2d43704dae3f7d2c1986e7a895e6ea53cfac25af1c42f2f2b8565fd6bb` (11,953,627 bytes) | `ev_bdd80119f5fd47069b5cafe7b3dac8b91209eb719084600b034eb02e3ee49a62` (inventory), `ev_28939ec6ea16820a67971ac51402ded296f8ad544c61a44965561e3eff0193c0` (JS graph, partial), `ev_cef18122646f6e39a2826ee5f23c5d863dfd075bc9d8e150e93b75b3d3718d01` (structure-only retry, also partial) | 41 files, 17 directories. Ten integrity mismatches are unpacked natives signed by **DPMLOL SAS** after the ASAR hash was written. `integrity_policy: "record-and-continue"` kept those bytes as observed-untrusted. |
| `.vite/build/preload.js` | inside `app.asar` | `cc6a37b90f3e5f3514061af300e74787a4f8c6686a8ffa91aced6234b840baf4` (12,711 bytes) | same JS graph `ev_28939ec6ea16820a67971ac51402ded296f8ad544c61a44965561e3eff0193c0`; bridge page `ev_49caceb15a04796d94462e0628080098ed8d5db0e900f72657a6846b9714a1ea` | `contextBridge.exposeInMainWorld("electron", …)` with 118 members. IPC channels in this file are string literals. |
| `.vite/build/main.js` | inside `app.asar` | `aaa84b3c3172ac28887b62b30dc6000fd8fbcb205ee0b7aeae5493900a4f5172` (1,588,050 bytes) | graph attempts above | Semantic analysis stopped: member-mutation analysis scheduled more than 524,288 alias states. Electron window facts from this file are therefore **not** a REA semantic graph. URLs, LCU paths, and settings below are **Observed** by reading the inert minified source after that failure. |
| `electron-overlay.node` | unpacked under `.vite/build/electron-overlay/` | `42c9a4c9558af43626083ad796f8c921c00f03a18dadd69313d9bd12222f4152` (660,680 bytes) | `ev_ea62e0dc46b5334726003d618d4d65b08270fbe75b0349ba4839612cdc823160` (exports), `ev_4c96ffc8b7459751e356edcb1503e0b9314ee97f667eeec480964bb09c8db9c2` (imports) | PE32+ x64. Exports are only `napi_register_module_v1` and `node_api_module_get_api_version_v1`. Imports: `KERNEL32`, `USER32`, `SHLWAPI`, delay-load `node.exe`. |
| `game_capture.node` | `.vite/build/native-capture/` | `e8302a66a6494caff31973ebdf48b7437a9e0fcc6d7acfc4867a0217cd49bc67` (257,224 bytes) | `ev_baf111c7615b6a2523329964234d1d86bcb3fafa26a6b2e55bbf1d5c145a7452`, `ev_d3db2c114dad1a01325a3a3839d1d4db506a30a2c00d885168af0f7f06b9d15b` | Imports include `d3d11.dll`, `dxgi.dll`, `MFPlat.DLL`, `WINMM.dll`. |
| `windows_ocr.node` | `.vite/build/native-ocr/` | `ae3e5d555949bd50ea34d1867d28a43e5d3e913af538eb14938a617507909f71` (213,192 bytes) | `ev_5ea5fc812a19531698eb601e5278fdb58e538b5920a4a1a8a6a88d9fcda154ae` (exports), `ev_212e9e4efa31f206d6c0cf3428b205d60ee67a692c0d58ca716a103b7dad2948` (imports), `ev_2d2791311527b5a0d01c94c21307749e52a6f26d938020eccf16cb567dcddb37` (certificate directory) | WinRT imports (`api-ms-win-core-winrt-*`, `ole32`, `OLEAUT32`). PKCS#7 signer subject **DPMLOL SAS**, Paris. Signature validity was not checked. |
| `game_window.node` | `.vite/build/native-window/` | `f1b211a5dfaafac38bef27bdc1c18ead46577da9d58ee4cac54ab0e02065aff0` (162,504 bytes) | `ev_37d90caeb013afbf9432f4e5bd5273af893d80e50c8ec80029e53c479fbf7688`, `ev_704226793b292e4f9b9e3ec81a5b538d6b0c9738fccc3682dadcd091ad165754` | Imports: `USER32`, `GDI32`, `dwmapi`, `KERNEL32`. |
| `process_qos.node` | `.vite/build/native-qos/` | `39425be3acccce2d52863851684c8bf8a5bcf6871e828565a21d650de38e4b4b` (127,176 bytes) | `ev_2a5992e51232db9e12219b401cfe1edea3ef1999118d661f17ad082130c66a03` | N-API exports only. Behavior is the JS wrapper: EcoQoS on a pid. |
| `onnxruntime_binding.node` | `.vite/build/native-paddle/` | `062f579d67da3a0863183d9a3b1daac3cd868837965762b70f087b14223852ff` (299,208 bytes) | `ev_dfb0a3526dab4115beaf2add12538a59a57f3e3c665798058ec5bf7d718f10a1` | ONNX Runtime Node binding `1.30.0` plus `det.onnx` (2,429,873 bytes) and `rec-latin.onnx` (7,862,832 bytes). |
| Hosted champion-select chunks | `https://dpm.lol/_next/static/chunks/1fcr7xn5ujoe7.js` and `2plr4cnyftnrz.js`, saved under `%TEMP%\dpm-web-js` | `3eb0bc8540b3eeca327dc7fc94c1e615439ca8498f171f5e4302b28ed546047f` (98,915 bytes) and `fe9d2b684103fc6955b5074ef78e3ac513b797b8717ba5e36d0e525c13624428` (22,321 bytes). Directory digest `ea9ab365c82b35b6a9466b288c111aea4e6274ba08f5bf9dc63124c0e1269fbc` | `ev_9462fb3e19035bc41be54c3fd163518f44cb4b86b50fa887880e06a7fa945fd8` | Turbopack chunks parsed completely (33,077 AST nodes, 0 parse failures). Request-graph extraction found no direct `fetch` calls because the app wraps HTTP in a helper, so endpoint URLs below are **Observed string literals** in those files, not REA request edges. Semantic coverage of the minified graph is partial (16,949 semantic unknowns). |
| `app-update.yml` | `...\DPM\resources\app-update.yml` | not hashed separately | — | `url: https://app.dpm.lol/releases/nsis/win32/x64`, publisher `DPMLOL SAS`. |

`main.js` also bundles Sentry. The ingest DSN is present in the client and is omitted here.

Raw HTTP to `https://dpm.lol/app/dashboard` returned Cloudflare `403` (`Cf-Mitigated: challenge`). A normal browser session loaded the public app shell. `/app/champion-select` redirected to `/app/sign-in` without an account. The champion-select modules were still in the script graph of that shell, which is how the draft implementation was read without signing in.

---

## 2. Executive Summary

DPM is a thin Electron host. The window the player looks at is the Next.js app at `https://dpm.lol`, not a UI packed in `app.asar`. The local placeholder renderer is a 191-byte `Loading...` page. Draft Analysis lives in that hosted app.

1. **Draft state comes from the local LCU, through a generic proxy.** The shell connects with `@hasagi/core` (lockfile, native credential helper, or the UX process command line). The page subscribes to `OnJsonApiEvent_lol-champ-select_v1_session` and `OnJsonApiEvent_lol-gameflow_v1_session`, and it calls LCU routes itself via `window.electron.league.request`. The shell does not compute a draft score.
2. **Pick and ban rankings are a server list.** `GET https://dpm.lol/v1/champion-select/suggest` returns up to 200 candidates. The client filters that list and prints `winRateDelta`. It does not re-score or re-sort it.
3. **The team picture is six numbers per side, also from the server.** `GET https://dpm.lol/v1/champion-select/draft-infos` supplies per-champion win rate / pick rate / ban rate, three lane-pair synergies, a team `winProbability`, a three-point `winrateOverTime` curve, and `damageDealt` / `damageTaken`. The client normalizes each pair into a share and draws a radar plus a win bar.
4. **There is no client-side team-comp model for CC, engage, peel, waveclear, poke, mobility, or split-push.** Those words show up in item-overlay copy and in a bundled champion/item database. They are not axes on the draft radar.
5. **OCR and the injected overlay are not the draft engine.** Windows OCR, with PaddleOCR Latin as fallback, reads **Mayhem (Arena) augment cards** off a captured frame and matches them to Community Dragon's cherry-augment list. The overlay DLL composites in-game widgets and can share the game's backbuffer for clips. Draft never needs either.
6. **A dedicated YumYum Draft tab that opens itself on champ select, then hands off to Live Game, matches both products.** DPM pushes `/app/champion-select` when the LCU phase becomes `ChampSelect` on Summoner's Rift or ARAM, and leaves it when the phase ends. YumYum already has explicit tabs and a `ChampSelectState`. Section 7 extends that state and fills the scores locally.

---

## 3. Desktop Architecture

### 3.1 What the shell actually loads

`package.json` names the product `dpmlol-app` `1.9.26`, main `.vite/build/main.js`, homepage `https://dpm.lol`. Runtime dependencies that matter: `@hasagi/core` `^0.9.0`, `@hasagi/ingame-api` `^0.2.2`, `onnxruntime-common` `1.30.0`, `electron-store`, `electron-updater`, `ws`.

Observed window URLs, all on origin `https://dpm.lol`:

| Surface | URL | Role |
|---|---|---|
| Main window home | `/app/dashboard` | Default `loadURL`. Design size **1536×932**, minimum width **1024**. |
| Profile opened from an overlay | `/app/${route}` | `overlay:open-profile`. |
| Draft | `/app/champion-select` | Pushed by the web router when champ select, ARAM/Mayhem select, or Swiftplay slot selection starts. |
| After the game | `/app/post-game` or back to `/app/dashboard` | On `EndOfGame` versus a plain phase exit. |
| Sign-in | `/desktop/sign-in` on the same origin, loopback callback | Desktop OAuth handoff. Not used for draft math. |
| In-game overlays | `/app/in-game/overlay/{objective-buffs, objective-pills, benchmark, notifications, live, gold-diff, editor, combined}` | Separate overlay windows. `notifications` receives `overlay:manual-win-probability`. |

Packaged API origin is the same host: `backBaseUrl()` is `https://dpm.lol` when the app is packaged (`http://localhost:3001` only when unpackaged, or `DPM_BACK_BASE_URL`). Premium ticket calls (`/v1/app/tickets`, `/v1/app/trial`, `/v1/app/opened`) are an entitlement gate. `openDraft()` posts `{ kind: "draft", puuid, machineId }` to the ticket endpoint when champ select starts and the gate is on. That request does not return suggestions or a win probability. Ticket cryptography and paywall rules are **Unknown** and are out of scope for YumYum.

```mermaid
flowchart LR
    subgraph Riot["Local Riot processes"]
        LCU["LeagueClientUx.exe<br/>LCU HTTPS + WSS"]
        LCD["League of Legends.exe<br/>127.0.0.1:2999"]
    end

    subgraph Main["Electron main (.vite/build/main.js)"]
        Creds["Credential chain<br/>lockfile, UX cmdline, native helper"]
        Hasagi["@hasagi/core client"]
        Ingame["@hasagi/ingame-api<br/>poll about 1s"]
        Store["electron-store settings"]
        Gate["Entitlement tickets<br/>POST /v1/app/tickets"]
    end

    subgraph Web["https://dpm.lol Next.js"]
        Dash["/app/dashboard"]
        Draft["/app/champion-select"]
        Build["locked-champ build page"]
    end

    subgraph API["https://dpm.lol/v1"]
        Suggest["GET /champion-select/suggest"]
        Infos["GET /champion-select/draft-infos"]
    end

    LCU <--> Hasagi
    Creds --> Hasagi
    LCD --> Ingame
    Hasagi -->|"lcu:event + league:request"| Draft
    Store <--> Draft
    Draft -->|"champSelectStart"| Gate
    Draft --> Suggest
    Draft --> Infos
    Dash --> Draft
    Draft --> Build
```

### 3.2 LCU connection

Three credential sources are present in `main.js`:

- A lockfile reader (`name="lockfile"`) that parses the usual `name:pid:port:password:protocol` line and drops it if that pid is dead.
- `electron-overlay`'s `getLCUCredentials()`, which returns `{ port, password, processId }`.
- A command-line parse of `LeagueClientUx` for `--app-port=` and `--remoting-auth-token=`.

The bundled client then speaks LCU HTTPS and subscribes with Hasagi-style names such as `OnJsonApiEvent_lol-gameflow_v1_session` and `OnJsonApiEvent_lol-end-of-game_v1_eog-stats-block`. The renderer never receives the password. It asks the shell.

Gameflow phase strings observed in the shell match Riot's: `None`, `Lobby`, `Matchmaking`, `ReadyCheck`, `ChampSelect`, `GameStart`, `InProgress`, `PreEndOfGame`, `EndOfGame`, `WaitingForStats`, `Reconnect`.

On `champSelectStart` the shell calls `openDraft()` and, if `app.focusOnChampSelect` is true, raises the main window **only when `mapId` is 11 or 12** (Summoner's Rift or Howling Abyss). Other maps log `Skipping champion select focus`.

### 3.3 Live Client Data

`@hasagi/ingame-api` targets `https://127.0.0.1:2999` and polls on the order of one second (`pollIntervalMs` default `1e3` in the bundled client). Paths referenced from the shell include `allgamedata`, `activeplayer`, `activeplayerabilities`, `activeplayerrunes`, `eventdata`, `gamestats`, `playerlist`, and the per-riot-id item, rune, score, and summoner-spell routes. This feed serves the in-game overlays and the Mayhem OCR loop. The draft page does not read it.

### 3.4 IPC the draft page actually uses

`preload.js` exposes `window.electron`. Channels are literals. Direction is from the preload wrappers.

| Channel | Direction | Draft use |
|---|---|---|
| `league:request` | renderer invoke | Open LCU proxy: method, path, body. **Observed** handler logs the call and forwards it to the Hasagi client. A non-GET whose path matches `/lol-(champ-select\|perks\|item-sets\|lobby)/`, issued while the window is focused, also schedules a refocus. |
| `league:get-status`, `league:get-summoner` | invoke | Connection bit and current summoner. |
| `lcu:subscribe` / `lcu:unsubscribe` / `lcu:event` | invoke + main push | Renderer passes an event name such as `OnJsonApiEvent_lol-champ-select_v1_session`. The shell subscribes and fans the payload out. |
| `window:refocus-draft` | renderer send | After a hover or lock, the page asks the shell to pull the DPM window forward. |
| `settings:get` / `settings:set` / `settings:changed` | invoke + push | Champion pool, ban list, auto-import, focus, hover picks, Flash side. |
| `item-sets:write-recommended` | invoke | Writes the document to `<League install>\Config\Global\Recommended\!!!!dpm-0.json`. The `!!!!` prefix sorts it first. |
| `overlay:trigger-win-probability` | invoke | Shell forwards `overlay:manual-win-probability` into the notifications overlay. The percentage itself is computed in the web app, not in the shell. |
| `ingame:*` | invoke + push | Live Client Data for overlays, not for the draft page. |

YumYum should keep the typed LCU client it already has. Copying `league:request` as an open proxy would hand every renderer the ability to POST arbitrary LCU routes.

### 3.5 Settings that belong to draft

Defaults observed in the electron-store seed:

| Key | Default | Effect |
|---|---|---|
| `app.focusOnChampSelect` | `true` | Raise the window on champ select for maps 11 and 12. |
| `app.focusAfterDraftAction` | `true` | Refocus 80, 300, 700, 1200, and 2000 ms after a qualifying LCU write or `window:refocus-draft`. |
| `app.showHoverPicks` | `true` | Ally and enemy seats may show `championPickIntent` before the champion is locked. |
| `app.matchupByDefault` | `false` | After lock-in, open the build against the lane opponent without an extra click. |
| `app.flashPosition` | `"left"` | Summoner-spell slot preference. The build page treats spell id `4` (Flash) index 0 as left. |
| `app.championPool` / `app.championPoolByLane` / `app.useChampionPool` | empty / `{}` / `false` | Optional allow-list. A per-lane list wins over the flat list when that lane is set. |
| `app.banList` / `app.useBanList` | empty / `false` | Same idea, used as the candidate pool while the local action is a ban. |
| `app.autoImport.summoners` / `.items` / `.runes` | all `true` | After lock-in, push spells, the recommended item set, and a rune page. |
| `app.autoAcceptQueue` | `false` | Ready-check accept. The handler also requires `access:manage` or a hardcoded puuid allowlist. Those identifiers are omitted. YumYum should not copy a hidden allowlist. |
| `app.draftSession` | `null` | Snapshot of the locked draft so the build page can still render after champ select ends and the game has started. Cleared when the flow leaves champ select. |

---

## 4. Native Modules, and Why None of Them Score a Draft

| Module | What the shipped JS and the PE imports show | Used for draft? |
|---|---|---|
| `electron-overlay.node` + `n_overlay*.dll` + `injector_helper*.exe` | JS contract: `injectProcess` runs `injector_helper.exe` (exit 0 injected, negative codes mean the helper did not finish), then the DLL composites Electron frame buffers inside the game. Also `getLCUCredentials`, hotkeys, and a `capture` command that publishes a shared texture. Imports are windowing and process APIs, not a game-memory interface. | Credentials and in-game overlay only. |
| `game_capture.node` | Comment and types: open a DXGI shared handle, `grab()` a BGRA frame, or H.264-encode it with a GPU MFT (`MFPlat`, `d3d11`, `dxgi`). | Replay/VOD and the Mayhem OCR frame source. |
| `windows_ocr.node` | `recognize(bgra, width, height, language)` on a worker, backed by Windows.Media.Ocr (WinRT imports). | Mayhem augment names. |
| Paddle stack | Used when Windows OCR is missing, the language pack is missing, or a recognize call fails. `DPM_OCR=paddle` forces it. Models are `det.onnx`, `rec-latin.onnx`, and `dict-latin.txt`. The wrapper comment says this is "the OCR used where Windows has none." | Same Mayhem fallback. |
| `game_window.node` | Foreground hwnd, client rect, key state, pointer samples, GDI client capture, DWM transition suppression. | Desktop-overlay fallback when the game is not injected. |
| `process_qos.node` | `setEfficiencyMode(pid, enabled)` — EcoQoS plus idle priority. | Process priority, not gameplay data. |

The Mayhem loop is explicit in `main.js`: a log line `Mayhem game — ocr engine=…`, then a scan log with level, game time, dead state, grab time, and OCR line hits. Names are matched to Community Dragon `.../global/{locale}/v1/cherry-augments.json` joined with `augment-lists.json` for mode `KIWI`. That is Arena augment detection. It does not read the scoreboard, the kill feed, gold, the minimap, or champ select.

`resources\recorder-host` is the OBS-style clip/VOD host. The shell downloads ffmpeg from `https://app.dpm.lol/vendor/ffmpeg/…` and talks to the host over a local command protocol (`start`, `audio_apps`, segment output). Unrelated to draft scores.

---

## 5. Draft Analysis

Two hosted chunks hold the feature:

- `2plr4cnyftnrz.js` — LCU provider: session, teams, bans, hover/lock, trades, bench, Swiftplay slots, routing into `/app/champion-select`.
- `1fcr7xn5ujoe7.js` — the screen: suggestions, radar, win bar, and the post-lock build page.

Both were parsed by REA (`ev_9462fb3e…`). The formulas below are the functions in that source.

### 5.1 How a champ-select session becomes seats

The provider polls `GET /lol-champ-select/v1/session` while the client is connected, and it listens to:

- `OnJsonApiEvent_lol-champ-select_v1_session`
- `OnJsonApiEvent_lol-gameflow_v1_session`
- `OnJsonApiEvent_lol-lobby_v2_lobby` (Swiftplay `playerSlots`)
- `OnJsonApiEvent_lol-matchmaking_v1_search` and the lobby-team-builder ready check (auto-accept only)

It routes to `/app/champion-select` when the phase is `ChampSelect` and the map is Summoner's Rift, ARAM, or Mayhem (`gameMode === "KIWI"` or the Mayhem queue), or when the lobby exposes Swiftplay slot selection. LCU disconnect during champ select resets state and returns to `/app/dashboard`. `EndOfGame` goes to `/app/post-game`. Other exits return to the dashboard and clear `app.draftSession`.

Seat construction (**Observed**):

```text
allyTeam / enemyTeam =
  for each player in myTeam / theirTeam:
    keep the player if showHoverPicks
      ? (championId or championPickIntent)
      : championId
    {
      championId: championId or championPickIntent or 0,
      lane: assignedPosition or null,
      isHover: !championId && championPickIntent,
      isPlayer: cellId === localPlayerCellId   // allies only
    }
```

Lane strings are normalized with:

```text
TOP → top, JUNGLE → jungle, MIDDLE → mid, BOTTOM → bot, UTILITY → support
```

The local player's `assignedPosition` is copied into the lane state whenever it changes. Bans are the completed `type === "ban"` actions, split by `isAllyAction`, then padded with the session's `bans.myTeamBans` / `bans.theirTeamBans` arrays (zeros preserved for empty slots).

Other session fields the provider keeps: `benchChampions` (ARAM swap list), trades in state `AVAILABLE`, `timer.phase`, `localPlayerCellId`, and the grid from `GET /lol-lobby-team-builder/champ-select/v1/subset-champion-list` while the local player has not locked a champion in ARAM/Mayhem.

Hover and lock are LCU writes, then a refocus:

```text
PATCH /lol-champ-select/v1/session/actions/{actionId}
  { championId, completed: false }    // hover
  { championId, completed: true }     // lock
POST  /lol-champ-select/v1/session/bench/swap/{championId}
POST  /lol-champ-select/v1/session/champion-swaps/{tradeId}/request
```

The local action is the in-progress, incomplete pick or ban whose `actorCellId` is `localPlayerCellId`. If the caller passes an action id, that id wins.

Phase of the local turn (**Observed** function over `session.actions` and `session.timer`):

- No incomplete pick/ban group: stage is idle, `hasBans` is whether any action has `type === "ban"`.
- `timer.phase` uppercased `=== "PLANNING"`: stage `planning`, and the local action is the local player's incomplete pick anywhere in the flat action list.
- Else if the current group still has an incomplete ban: stage `bans`.
- Else: stage `picks`.

The screen's `question` is `ban` or `pick` from that stage. After the local champion is locked and a lane is known, `phase` becomes `"build"` instead of `"draft"`. Swiftplay with no classic session renders a slot UI. Mayhem and ARAM render their own select (`aramMode` `"mayhem"` or `"aram"`). Classic Summoner's Rift renders the five-lane draft. A champ select that is neither Rift nor ARAM/Mayhem shows the localized "rift and aram only" empty state. No session at all shows the literal copy "No champion select" / "Queue up on the Rift or in ARAM and the draft lands here on its own."

Riot's solo-queue anonymization is visible in what this code does **not** read. Seats are `cellId`, `championId`, `championPickIntent`, and `assignedPosition`. The draft screen does not resolve `gameName` or `puuid` for the ten players. Summoner ids still exist on the raw session; this UI ignores them for scoring.

### 5.2 Pick suggestions

While the phase is `draft`, the lane is set, and the local question is a **pick**, the page calls:

```text
GET /v1/champion-select/suggest
  allyChampionIds   allies except the local player
  allyRoles         their lanes, with manual enemy-lane swaps applied on the enemy side only
  enemyChampionIds
  enemyRoles
  laneToFill        local lane, lowercased
  topK              200
  offMeta           the Off-meta toggle
  championPool      per-lane pool, else the flat pool, omitted when empty
```

Roles sent to the server use `top | jungle | middle | bottom | utility` (`tE` in the chunk). Manual swaps edit a `championId → lane` map on the **enemy** seats only, by dragging one enemy lane onto another.

Client post-processing, in order (**Observed**):

1. Drop ids that are already an ally ban, an enemy ban, a locked ally champion (ally hovers are kept unless the local action is a ban), or any enemy champion.
2. On a pick, drop ids absent from `GET /lol-champ-select/v1/all-grid-champions` unless `owned`, `rented`, `freeToPlay`, or `freeToPlayForQueue` is true. Ban suggestions skip this ownership filter.
3. Attach mastery from `GET /lol-champion-mastery/v1/local-player/champion-mastery` (`championLevel`). Ban suggestions skip mastery.
4. Map each row to:

```text
{
  championId,
  championName,                 // local champion table, else the id
  winRateDelta: row.winRateDelta ?? 0,
  winrate:      row.winrate ?? 0,
  pickrate:     row.pickrate ?? 0,
  mastery,                      // LCU level, or missing
  damageProfile:                // [physicalShare, magicShare] if the two percents sum to > 0
    physicalDamagePercent / (physical + magic),
    magicDamagePercent    / (physical + magic)
}
```

5. Filter, then show at most **8** (`max = 8`). A non-empty search box also appends catalog champions that match the text and were not in the server list.

Filter predicate, with `n` meaning "this id is in the active pool":

```text
(!pooledOnly || n) && (n || ((offMetaToggle || !row.offMeta) && (mastery ?? 1) >= minMastery))
```

So a champion in the player's pool bypasses both the off-meta flag and the mastery floor. Everyone else is hidden when the row is marked `offMeta` and the toggle is off, or when mastery (missing counts as 1) is below the slider. The slider runs from 1 to 10. The page initializes it from `localStorage.defaultMasteryLevel`, default **3**, and writes changes back. The panel's own initial object uses mastery 1 until the page passes its filters in.

There is **no client sort**. Card order is the server array after that filter. Rank 0 is drawn largest (`text-3xl`, less top padding). The headline number is `winRateDelta`, one decimal, with a sign:

- Picking: `>= 1` uses `text-chart-4`, `<= -1` uses `text-destructive`, otherwise muted. Tooltip: "Win rate this pick adds to your team".
- Banning: `>= 1` uses `text-draft-red`, otherwise muted. Tooltip: "Win rate this champion would add to the enemy team".

`damageProfile` is a two-segment bar (`bg-chart-5` then `bg-chart-3`), the champion's physical share versus magical share. It is not a team damage-type radar, and true damage is not a third segment.

`offMeta` is a boolean on the server row. How the server decides it is **Unknown**.

Hover versus lock is debounced through the local action. Choosing a card stores `{ championId, lock }`. An effect calls hover when the LCU action's champion differs, and lock when the card was a lock and the action is already `isInProgress`. Duplicate calls for the same session key are suppressed.

### 5.3 Ban suggestions

When `question === "ban"`, the same endpoint is called with the teams **swapped**:

```text
allyChampionIds = enemy champions
allyRoles       = enemy roles (including manual swaps)
enemyChampionIds = ally champions
enemyRoles      = ally roles
laneToFill      = local lane
topK            = 200
offMeta         = false
championPool    = ban list, if non-empty
```

**Derived:** DPM asks "what would be a good pick for the enemy in my lane?" and presents that list as bans. The red coloring of a large positive `winRateDelta` matches that reading. The server does not appear to have a separate ban route; only `/v1/champion-select/suggest` is referenced.

Ban-mode filters force `mastery: 1` and `offMeta: false`. `pooledOnly` follows `app.useBanList`. The pool toggle's label becomes "My bans" / "Only champions from my ban list".

### 5.4 Team model and the radar

Whenever a session or a saved in-game snapshot exists, the page loads:

```text
GET /v1/champion-select/draft-infos
  allyChampionIds, allyRoles, enemyChampionIds, enemyRoles
```

`retry: 0`. Previous data stays on screen while the next request is in flight (`placeholderData`).

On Summoner's Rift, two side effects run when this payload arrives:

- If the local champion is locked and the lane is still empty, the lane is set from `allyTeam.champions[].lane` for that champion id.
- The enemy champion whose `lane` equals the local lane becomes the matchup opponent (`setOpponentChampionId`).

Per-side view model (`tW`):

```text
slots[lane] for lane in [top, jungle, mid, bot, support]:
  champion from a manual override, else assignedPosition, else draft-infos lane
  winrate, pickrate, banrate   from draft-infos for that champion id
synergies, only if any of the three fields is non-null:
  topJungle:   topSynergy  ?? 0
  jungleMid:   midSynergy  ?? 0
  botSupport:  suppSynergy ?? 0
bans:          the ban id list
winProbability: winProbability ?? 0.5
winrateOverTime: three points, each defaulting to 50
damageDealt:   damageDealt ?? 0
damageTaken:   damageTaken ?? 0
```

Pair labels between seats (**Observed** render): jungle sits on `topJungle`, mid on `jungleMid`, support on `botSupport`. The number is shown only when both champions in that adjacent pair are present, as `(100 * value).toFixed(2)` with a leading `+` when positive. Units are percentage points. The value is the server field, not a client formula.

The radar (`er`) builds this axis list and then **drops Synergy unless both sides have a synergy object**:

| Axis | Blue value | Red value |
|---|---|---|
| Early | `winrateOverTime[0]` | same |
| Mid | `winrateOverTime[1]` | same |
| Late | `winrateOverTime[2]` | same |
| Damage dealt | `damageDealt` | same |
| Damage taken | `damageTaken` | same |
| Synergy | sum of the three pair fields, then shifted | same |

Synergy shift, with `n` and `s` the blue and red sums:

```text
r = max(0, -n, -s) + 0.05
blueAxis = n + r
redAxis  = s + r
```

**Derived:** negative pair-sums are translated until both are at least `0.05`, so the later ratio stays defined. The `+ 0.05` also keeps a 0–0 tie from dividing by zero. This shifted value is only for the polygon. The small labels between portraits still show the raw server percents.

Each axis becomes a blue share:

```text
u(blue, red) = (blue + red) > 0 ? clamp(blue / (blue + red), 0, 1) : 0.5
```

The red polygon is `1 - share`. The SVG is a 100×100 radar: spokes at radius 40 and 27, blue fill `draft-blue/20` with stroke `draft-blue/90`, red the same with `draft-red`. Vertex radius is `14 + 26 * share`. Labels are uppercase and include a tooltip `"${label} — ${round(100 * share)}% blue, ${round(100 * (1 - share))}% red"`.

What this radar is **not**: it is not AD/AP/true, not crowd control, not engage, frontline, peel, waveclear, range, or a split-push score. A search of the champion-select chunks and of the other sub-400 KB scripts loaded with the app shell found those words in item `overlay-description` strings ("Waveclear lifesteal", "Splitpush pressure", "Tank teamfight") and in a large Community Dragon ability dump. They are not draft axes.

Server meaning of `winrateOverTime`, `damageDealt`, and `damageTaken` (per-champion average, team sum, a model residual) is **Unknown**. Only the field names and the client defaults are observed. The curve defaults are `50`, while `winProbability` defaults to `0.5`, so the curve is stored on a percent-like scale and the win bar on a fraction scale. `u` only needs each axis to be comparable inside its own pair.

### 5.5 Win probability

```text
share = u(blue.winProbability, red.winProbability)
label = round(100 * share) + "%"
```

The bar is a 10px track: blue width `100 * share` percent, the rest red. Copy above the bar is the literal string "Win probability". Defaults of `0.5` and `0.5` render as 50 / 50.

The client does not fit a logistic, does not weight lanes, and does not multiply synergy by a coefficient. If the server does that, it is **Unknown** and not recoverable from the shipped JavaScript.

The in-game toast is a separate surface. The overlay catalog's sample body is the literal `"BLUE 72% · RED 28%"`, and `overlay:trigger-win-probability` only tells the notifications overlay to show the manual win-probability toast. The live number has to be sent by the web view that owns the draft model. The shell does not calculate it.

### 5.6 Builds, runes, and spells after the lock

Once `phase === "build"`, the same screen swaps in a build column (`data-slot` values `build-selector`, `item-plan`, `summoner-spells`, `draft-build-page`). Observed behavior:

- Opponent list for the matchup picker is the enemy seats that have a real champion (not a hover), ordered by a fixed lane index.
- If `app.matchupByDefault` is on and that opponent is in the list, the build query uses `opponentChampionId`. The page can turn the matchup off when the build sample is an error or has fewer than **100** games (`basicBuilds` games summed).
- Auto-import respects `app.autoImport.summoners`, `.items`, and `.runes`. Rune writes are debounced **400 ms**. A saved `draftSession` sets `skipAutoImport` so a reconnect does not push again.
- Rune and item writes go through `league.request` to `/lol-perks/v1/pages`, `/lol-perks/v1/currentpage`, and `/lol-item-sets/v1/item-sets/{id}/sets`. Quickplay also mentions `/lol-perks/v1/quick-play-selections/champion/{id}/position/{positionPreference}`.
- The shell path `item-sets:write-recommended` additionally drops `!!!!dpm-0.json` into the client's `Config/Global/Recommended` folder. Both paths exist. YumYum already writes item sets through the LCU item-set route; that is the one to keep.
- Flash side: if the spell list contains id `4`, index 0 stores `"left"` and the other index stores `"right"` into the flash-position setting.

Build rows distinguish popular builds (`pickrate >= 5`, first three), "fun" builds, and up to 20 pro builds (player display name, team, `gameCreation`). The stat payload on an imported build, stored locally for the post-game report, includes `style`, `games`, `winrate`, `pickrate`, `summonerIds`, `skillLevelUps`, `startItems`, `boots`, `coreItems`, and `runes`. Where those build documents are fetched from (a `/v1/...` builds route versus a champion page) is only partly visible: the call site passes champion name, lane, and optional opponent. The URL template sits in another chunk and was **not** isolated as a literal in the two files that were saved. Treat the exact builds URL as **Unknown**, and do not invent one. YumYum already has this half of the feature via OP.GG `lol_get_champion_analysis`.

### 5.7 Scouting, tags, and anonymized lobbies

Inside the draft screen there is no autofill tag, no OTP tag, no streak, no duo detector, and no multi-search of the ten players. That is an **Observed** absence in `1fcr7xn5ujoe7.js` and `2plr4cnyftnrz.js`, which contain the whole screen component. It is not a claim about the rest of dpm.lol.

Other shipped routes, seen as string literals elsewhere in the shell's script graph, are profile and meta tools rather than the champ-select stage:

- `/v1/players/{id}/champions`, `/champions/synergy`, `/champions/versus`
- `/v1/players/{id}/widgets/{best-champs,pings,played-with,rank-history,recent-performances,role-stats}`
- `/v1/players/{id}/live`, `/match-history`, `/aram`
- `/v1/tierlist`, `/v1/tierlist/duo`, `/v1/leaderboards/...`
- `/matchups` and `/champions/{slug}/matchups` as public pages

An Arena-only synergy string in the i18n bundle is a different statistic: "Places gained together: the champions' average placement on their own, minus the team's." Placement is 1 to 6. That is not the Rift pair fields `topSynergy` / `midSynergy` / `suppSynergy`.

Solo/duo champ select does not give the client real summoner names. DPM's draft UI is built around that constraint: it scores champions and lanes. Flex, Clash, and custom games can carry identities on the raw LCU session, but this screen still does not render them. In-game scouting is a different YumYum surface (the existing Live Game and profile widgets) and should stay there.

### 5.8 Layout and visual language

From the component tree (**Observed** structure) and from the signed-out shell (**Observed** pixels of `/app/sign-in`):

The signed-out shell is a dark, illustrated Rift backdrop with a periwinkle rounded mark and white "DPM" wordmark. The left rail groups links as "DPM Core" (Dashboard, Tierlist & Builds, Leaderboards), "DPM App" (Recordings, Overlays, Spectate, Collections), and "DPM Insights" (Data Studio, Matchups). There is no persistent Draft item. Draft is a route the client pushes. The sign-in card says: "Use your DPM account to get your dashboard, your draft and your overlays back." Product copy elsewhere calls the feature "Draft assistant" with the description "Builds, runes and matchups the second you lock in." Overlay marketing copy is "Win probability, gold diff and objective timers, live in game."

The draft screen itself, from `data-slot`s and class names:

- A row of suggestion cards. Rank 0 is the large `winRateDelta`. Under it, the physical/magic bar. Mastery is available on the row for the filter; the card headline is the delta, not the mastery level.
- Filter chips: Mastery (`All` or `N+`), Off-meta, My pool / My bans, and a search field about `w-72`.
- Two team bands (`draft-team-band`). Full size uses `--draft-seat` (default 100px) and a taller seat while a turn timer is running (`1.5` or `2.25` times that width in height). Compact seats are `h-16 w-12`. Enemy band is visually reversed for bans (`flex-row-reverse`).
- Five ban portraits per side (`draft-bans`).
- Synergy percents in `text-draft-blue` or `text-draft-red` between adjacent lanes.
- The radar, then the win-probability bar. Blue is the local side (`side: "blue"` is always the ally model, regardless of Riot's order/chaos color).
- A countdown (`game-countdown`) driven by `timer.adjustedTimeLeftInPhase` and `internalNowInEpochMs`. The bar animates `scaleX` from the remaining fraction down to 0. Turn pips on a seat exist when that lane's actor has an in-progress pick or ban. If more than two such actions are in progress at once, only the local player's pip is kept.
- After lock, the suggestion column gives way to the build page.

Tier colors exist in this chunk but are used as a grade palette, not as the win bar: `S+ #eab308`, `S #c084fc`, `A #22d3ee`, `B #84cc16`, `C #f59451`, `D #8b8fa3`.

Blue/red draft classes are Tailwind tokens (`text-draft-blue`, `bg-draft-blue`, `fill-draft-blue/20`, and the red twins). Their exact hex is **not** in these two chunks (it will live in a CSS file). Do not invent the hex. YumYum already has side colors `BLUE_ORDER = 0x4C9DFF` and `RED_CHAOS = 0xFF5D6C` in `crates/yumyum-app/src/theme.rs`, which are the right pair for the bar.

### 5.9 Client versus server

| Piece | Where it runs | Evidence |
|---|---|---|
| Session, actions, bans, bench, trades, timer, hover/lock | Client, LCU | `2plr4cnyftnrz.js` |
| Ready-check accept | Client, LCU, behind a permission check | same file |
| Which 200 champions to offer, `winRateDelta`, `winrate`, `pickrate`, `offMeta`, damage percents | **Server** `GET /v1/champion-select/suggest` | request literal + field reads |
| Ownership and mastery filters | Client, from LCU grid and mastery | `1fcr7xn5ujoe7.js` |
| Pool / ban-list / mastery / off-meta toggles, top-8 cut, search | Client | same |
| Pair synergies, per-champion rates, `winProbability`, early/mid/late curve, damage dealt/taken | **Server** `GET /v1/champion-select/draft-infos` | field reads with `??` defaults |
| Share `u(a,b)`, synergy shift `+ 0.05`, radar geometry, win bar | Client | pure functions in the same file |
| Lane-pair labels `top`–`jungle`, `jungle`–`mid`, `bot`–`support` | Client presentation of the three server fields | render code |
| AD/AP bar on a suggestion | Client ratio of two server percents | `physicalDamagePercent`, `magicDamagePercent` |
| CC, engage, peel, waveclear, poke, mobility, split, teamfight scores | **Not in the draft client** | absent from the draft modules |
| Rune page, summoner spells, item set | Client writes to LCU; the recommended document's stats come from DPM's build payload | LCU paths + import object |
| Premium "draft" ticket | Server `/v1/app/tickets` | shell `openDraft`, separate from suggest |

---

## 6. What YumYum.gg Already Has

YumYum is a Rust GPUI app. The pieces a draft screen should sit on:

- `AppTab` is `Profile`, `LiveGame`, `Builds`, `Settings` (`crates/yumyum-app/src/state.rs`). The rail is those four buttons (`main_window.rs`).
- `ChampSelectState` (`crates/yumyum-core/src/traits.rs`) already carries queue, local champion, local role, lane opponent, ally champion ids, enemy champion ids, and ally names. `yumyum-riot/src/lcu.rs` fills it from `/lol-champ-select/v1/session`, including hover champions from actions, and resolves ally names. It does not yet keep bans, the action id, bench, timer, or per-seat hover flags.
- `GameflowPhase` already includes `ChampSelect`, `GameStart`, and `InProgress`.
- `BuildProvider` / `OpggMcpProvider` loads one champion's build through `lol_get_champion_analysis` (win rate, runes, spells, starter, core, fourth and last items). `map_champion_analysis` currently stores `opponent_champion_id: None` even though the trait accepts an opponent.
- Item-set import already goes through the LCU item-set document (`build_item_set_document`), not a file dropped into League's Config directory.
- Side colors and the dark theme system already exist. Live Game is the in-progress surface.

The gap is the draft stage between "LCU says ChampSelect" and "here is a ranked pick, a ban, a team curve, and a win share," computed without DPM.

---

## 7. Clean-Room Blueprint for YumYum.gg

This is a design for Phase 2. Every formula in this section is a **YumYum choice**, marked so it is not confused with section 5. DPM's server weights are unknown; copying their API would also violate the constraint. The UI should rhyme with section 5.8 (five seats, a short suggestion row, a curve, a two-sided bar) and with YumYum's existing GPUI chrome (200px rail, 36px nav rows, `theme::surface` / `theme::gold_accent`, `BLUE_ORDER` / `RED_CHAOS`).

### 7.1 When the Draft tab appears

Add `AppTab::Draft`. Do not leave draft as a hidden mode inside Builds.

- On `GameflowPhase::ChampSelect`, for Summoner's Rift queues and ARAM, switch the active tab to Draft. Remember the tab the user was on.
- On `GameStart` or `InProgress`, switch to Live Game.
- On `EndOfGame` or a return to `None` / `Lobby`, restore the previous tab.
- The Draft nav button stays visible so a player can reopen the last session snapshot, the same role as DPM's `app.draftSession`.

That is the same automatic transition DPM implements with `router.push("/app/champion-select")`, expressed as a tab because YumYum is not a website.

### 7.2 Extend the LCU model

Extend `ChampSelectState` rather than inventing a parallel type. Suggested fields:

```text
ChampSelectState
  queue, local_cell, local_role, local_champion_id, local_action: Option<Action>
  allies: [Seat; up to 5]
  enemies: [Seat; up to 5]
  ally_bans: Vec<u32>          // completed ban ids, length padded to 5 in the UI
  enemy_bans: Vec<u32>
  bench: Vec<u32>              // ARAM / Mayhem
  timer: Option<Timer>         // phase, ends_at, duration
  ally_names                    // already present; often empty in solo queue

Seat
  cell_id, champion_id, pick_intent, locked, is_local, role

Action
  id, kind: Ban | Pick, champion_id, in_progress, completed
```

`assemble_champ_select` in `lcu.rs` already finds the local member and the lane opponent. Teach it to keep completed bans (`actions[].type == "ban" && completed`), the local in-progress action, `championPickIntent` separately from a locked `championId`, and `benchChampions`. Keep name lookup as it is, and accept an empty name list during solo champ select.

Writes YumYum may add later, all existing LCU routes, never a DPM URL:

- `PATCH /lol-champ-select/v1/session/actions/{id}` for hover (`completed: false`) and lock (`completed: true`).
- `POST /lol-champ-select/v1/session/my-selection` is already wrapped.
- Rune page and item set stay on the paths `lcu.rs` uses today.
- Ready-check accept stays off unless a setting is explicitly on. No hidden account allowlist.

### 7.3 Data the model is allowed to use

| Need | Source | Notes |
|---|---|---|
| Who is picked, banned, hovered, and in which lane | LCU session | Local, already mostly implemented. |
| Champion names, tags (`Fighter`, `Tank`, `Mage`, `Assassin`, `Marksman`, `Support`), spells | Data Dragon via `yumyum-riot/src/ddragon.rs` | One fetch per patch. |
| Meta win rate, pick rate, runes, spells, item build for a champion and role | OP.GG `lol_get_champion_analysis` | Already mapped. Cache per `(champion, role, queue, patch)`. |
| Personal mastery and recent form | Riot `champion-mastery-v4` plus `match-v5`, or LCU `lol-champion-mastery/v1/local-player/champion-mastery` for the local player only | LCU mastery is enough for the local pool filter and does not spend a dev-key budget. |
| Lane opponent build | Same OP.GG call with the opponent id once `map_champion_analysis` stores it | The trait already accepts `opponent_champion_id`. |
| Ten-player scouting | Existing profile / live path | Not on the draft screen while names are missing. |

Do not add an HTTP client for `dpm.lol`, `api.dpm.lol`, or `/v1/champion-select/*`.

Calling OP.GG once per champion for a 170-champion board will not fit a 20-second ban timer. Phase 2 should cache a **role table** (champion id, role, win rate, pick rate, sample size) refreshed on a slow cadence, and only call the full analysis for the champion the player hovers or locks. Until a bulk OP.GG route exists, build that table by caching analyses the user has already opened, and rank the **champion pool plus a small meta shortlist** (top win rate at the role among champions already cached, falling back to Data Dragon tags plus the pool). Say so in the UI when a row has no cached win rate: show mastery and tags, not a fake delta.

### 7.4 Local scores

All rates below are fractions in `[0, 1]`. Sample size `n` shrinks a rate toward `0.5`:

```text
shrunk(win_rate, n) = (n / (n + 40)) * win_rate + (40 / (n + 40)) * 0.5
```

`40` is a prior in games, a YumYum choice so a 3-game 100% win rate cannot outrank a 5,000-game 52% champion.

**Role baseline.** `meta(champion, role)` is the shrunk OP.GG win rate for that role. Missing data uses `0.5` and a low confidence flag.

**Lane matchup delta**, only for the local lane, once the opponent is known:

```text
matchup_delta = meta(local, role) - meta(opponent, role)
```

This is a strength gap, not a true counter matrix. OP.GG's current mapper does not expose a counter win rate. If a later OP.GG field gives "win rate against this champion," prefer that residual over this difference and record the source on the row. Do not scrape DPM matchup pages to fill the gap.

**Pair synergy (stand-in for DPM's three server fields).** Data Dragon tags become a small compatibility table in `yumyum-core`, hand-authored and obvious:

```text
tag_synergy(a, b) in about [-0.02, +0.02]
  same-lane marksman + support enchanter/tank : +0.015
  two marksmen, or two enchanters with no frontline : -0.01
  assassin + wombo tank on jungle/mid or jungle/top : +0.01
  otherwise 0
```

Team synergy is the mean of the adjacent pairs that both have a champion: top–jungle, jungle–mid, bot–support. That is the same three pairs DPM displays, with a transparent local definition instead of their server residual. Show the number as percentage points (`+1.5`) so it is not confused with a win-rate share.

**Personal pool.** From LCU mastery level `m` in `0..=7` (missing → `0`) and, when match history is already cached, the player's shrunk win rate on that champion:

```text
pool = 0.6 * (m / 7) + 0.4 * (personal_win_rate - 0.5) * 2
```

`pool` is roughly in `[-0.4, 1]`. Champions in `championPoolByLane[role]` (new setting, default empty) get a flat `+0.05` before the final score, and the "My pool" toggle filters to that list the way DPM's `pooledOnly` does.

**Pick score** for a candidate at the local role. Allies and enemies are the locked-or-hovered champions excluding the candidate:

```text
synergy = mean tag_synergy(candidate, ally) over allies that have a champion
threat   = mean tag_synergy(candidate, enemy) over enemies
         // a high threat means the candidate "fits" the enemy; subtract it
score = 0.55 * (meta - 0.5)
      + 0.20 * synergy
      + 0.15 * pool_term
      - 0.10 * threat
```

`pool_term` is `pool` when the user has any mastery or history, else `0`. Sort descending. Show the top **8**. Headline number, mirroring DPM's card without claiming it is their statistic:

```text
win_rate_delta_pp = 100 * (meta + synergy - threat - 0.5)
```

Color `>= +1.0` with the theme positive color, `<= -1.0` with `destructive`, otherwise muted.

**Ban score** swaps the perspective, as DPM's client does: score the candidate as a pick for the enemy in the local lane (their allies are our enemies), and sort by that score. The card tooltip should say the champion would strengthen the enemy team. A ban list toggle restricts the list.

**Damage bar on the card.** Data Dragon has no physical/magic split. Use the champion's primary tag: Marksman, Fighter, Assassin lean physical; Mage leans magic; Tank and Support render a neutral bar. Label it "kit" so it is not presented as DPM's `physicalDamagePercent`.

**Team curve**, the clean-room stand-in for `winrateOverTime` and the two damage totals. Give each champion three weights from its tags (sums to 1), for example marksman `(0.15, 0.35, 0.50)`, assassin `(0.45, 0.40, 0.15)`, tank `(0.30, 0.40, 0.30)`, mage `(0.25, 0.40, 0.35)`, enchanter `(0.20, 0.40, 0.40)`. For each phase `p` in early, mid, late:

```text
phase_strength(team, p) = mean over picked champions of meta(c, role_of(c)) * weight(c, p)
```

Damage dealt is the mean `meta` of non-tank champions. Damage taken is the mean `meta` of tanks plus fighters. These are deliberately crude. The UI should title the radar "Team curve" and not "DPM draft score."

**Radar and win bar** use DPM's client geometry, because that part is just presentation, with YumYum's colors:

```text
share(blue, red) = (blue + red) > 0 ? clamp(blue / (blue + red), 0, 1) : 0.5
```

Axes: Early, Mid, Late, Damage dealt, Damage taken, and Synergy if both sides have at least one adjacent pair. Synergy uses the same shift `max(0, -blue, -red) + 0.05` so a negative tag sum still draws. Win probability is a weighted team strength, then a logistic:

```text
strength(team) = 0.70 * mean(meta of picked champions)
               + 0.20 * team_synergy
               + 0.10 * mean(pool of allied champions that are ours)
gap = strength(allies) - strength(enemies)
win_share = 1 / (1 + exp(-gap / 0.04))
```

`0.04` keeps a 2-point meta gap from becoming a 90% win bar. Empty seats are skipped, not treated as 0. Before anyone has picked, the bar stays at 50%. Display `round(100 * win_share)` versus `round(100 * (1 - win_share))` with `BLUE_ORDER` and `RED_CHAOS`. Always paint the local side on the left, as DPM paints allies as blue even when Riot has them on red side. A one-line caption under the bar should name the inputs ("meta win rate, lane pairs, your mastery") so the number is not mistaken for a bookmaker price.

### 7.5 Screen

One GPUI view, `crates/yumyum-app/src/ui/draft_view.rs`, composed like the existing profile and live views.

Top: phase label (`Ban`, `Pick`, `Planning`) and the LCU countdown if `timer` is present.

Left, about 40% of the width: up to eight suggestion rows. Portrait, champion name, the delta in a large figure, a thin kit bar, mastery pips. Clicking a row calls the LCU hover. A second control, enabled only when the local action is in progress, locks. Filters sit above the list: mastery minimum, off-meta (for YumYum this means "ignore the pool bonus and include low-sample champions"), and "My pool."

Center: ally band, radar, enemy band. Five seats each. Empty seat is a muted rounded rect. Hovered champion uses a dashed ring. Local seat uses the gold accent. Ban portraits sit under each band, five slots. Synergy captions sit between top–jungle, jungle–mid, and bot–support. Dragging is optional in the first cut; a "swap opponent lane" control on the enemy seat covers the case DPM solves with `onSwapLanes`, which matters because assigned positions are wrong after a lane swap.

Right, after the local champion locks: the existing build presentation (runes, spells, item rows) fed by `BuildProvider`, plus the import actions already implemented. `matchupByDefault` selects the lane opponent as `opponent_champion_id` when the sample has at least 100 games; otherwise show the blind build and a short "not enough matchup games" line.

ARAM: hide lanes, show the bench, and score suggestions with `Role::All` meta plus the pool. Skip the three pair-synergy captions. The radar can keep Early/Mid/Late and the two damage axes.

### 7.6 Work order for the implementation pass

1. Extend `ChampSelectState` and `assemble_champ_select` with bans, intents, the local action, bench, and timer. Keep the current tests in `lcu.rs` green and add fixtures for a ban group and a hover.
2. Add `AppTab::Draft`, the rail button, and the gameflow switch described in 7.1. Persist the last draft snapshot in the existing app state the same way live game state is held.
3. Add the tag table, `shrunk`, `share`, pick score, ban score, and win share in `yumyum-core`, with unit tests that lock the numeric examples (a 0–0 synergy share is 0.5; a mastery-7 pool champion outranks a mastery-0 at the same meta; ban mode ranks an enemy-favoring champion first).
4. Cache OP.GG analyses that Builds already fetches, keyed by champion and role, and read that cache from Draft. Do not fan out a request per candidate on every LCU tick.
5. Build `draft_view.rs` against fixture state so the layout can be reviewed without a live client. Wire LCU hover/lock only after the fixture view matches section 7.5.
6. Reuse item-set and rune import. Do not write `!!!!dpm-0.json` into the League directory.

### 7.7 Explicit non-goals

- No calls to `dpm.lol` or `app.dpm.lol`.
- No OCR, no injected overlay, no ONNX runtime, no shared-texture capture. YumYum's live overlays already use a normal window.
- No attempt to reproduce DPM's unknown server model. The local logistic is an honest substitute and should be labeled as one in the UI.
- No scouting panel on the draft screen until a seat has a real Riot id. Solo-queue seats will not. Live Game remains the place for ten-player scouting.

---

## 8. Coverage and Unknowns

| Question | Status |
|---|---|
| Process split, window URLs, IPC, LCU credential chain, focus behavior | Answered. Shell facts are source-text observations because REA could not finish `main.js` semantics (`ev_28939ec6…`, `ev_cef18122…`). Preload bridge is a completed REA context-bridge fact. |
| Native addon purpose | Answered from wrappers, `.d.ts` contracts, import tables, and one certificate. `n_overlay.dll` was not disassembled; its role is the JS contract (inject, composite, shared capture). |
| Draft ingestion, suggestion request, draft-infos fields the client reads, radar and win-bar formulas, filters | Answered from the two saved chunks, REA-parsed in `ev_9462fb3e…`. |
| Full JSON schema of `suggest` and `draft-infos` beyond the fields the client reads | **Unknown.** Extra server fields would be invisible. |
| How the server computes `winRateDelta`, `offMeta`, synergies, the curve, and `winProbability` | **Unknown.** Not in the client. |
| Exact CSS hex of `draft-blue` / `draft-red` | **Unknown** in the JS chunks. |
| Builds endpoint URL | **Partially unknown.** The import payload and the opponent/sample-size behavior are observed; the request URL was not in the two saved files. |
| Logged-in pixels of the draft screen | Not captured. Cloudflare blocks scriptless HTTP, and the route redirects to sign-in. Layout is from the component, not from a screenshot of a live draft. The sign-in shell was seen directly. |
| Player-tag scouting during champ select | Absent in the draft modules. Present as separate profile APIs elsewhere on the site. |
| Mayhem OCR | Answered enough to exclude it from draft. The scan loop and Community Dragon augment files are in `main.js`; the native recognize entry points match. |

`main.js` structure-only analysis hit the same alias-state limit as the semantic pass, so a second identical run would not recover Electron `BrowserWindow` nodes. The URL and IPC findings do not depend on that graph: the preload literals and the `loadURL` / route strings are in the file text.
