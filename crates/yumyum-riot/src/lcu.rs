//! League Client (LCU) discovery, REST, and websocket.
//!
//! Credentials come from the Riot lockfile, `RiotClientInstalls.json`, or the newest
//! `LeagueClientUx` log. Writes are allowlisted: item sets, one rune page, and the
//! current champ-select summoner spells, hover or lock on the local action, and
//! an ARAM bench swap. The websocket accepts `127.0.0.1` only.

use anyhow::{Context, Result, anyhow};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, DigitallySignedStruct, SignatureScheme};
use serde_json::{Value, json};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::http::header::AUTHORIZATION;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
};
use yumyum_core::{
    AppRuntimeEvent, CarryScoreInput, ChampSelectAction, ChampSelectActionKind,
    ChampSelectActionPhase, ChampSelectSeat, ChampSelectState, ChampSelectTimer, ChampionBuild,
    GameId, GameflowPhase, ItemOption, LeagueWindowMode, LocalMasteryEntry, LocalSummoner,
    PostGameLpState, PostGameObjectives, PostGamePlayer, PostGameSummary, PostGameTeam, QueueType,
    Region, RiotId, Role, award_badges, compute_carry_score, order_summoner_spells,
    parse_league_window_mode, summoner_spell_unlock_level,
};

const UX_LOG_HEAD: usize = 256 * 1024;

type LcuSocket = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Port and remoting token for the local League Client.
#[derive(Clone, PartialEq, Eq)]
pub struct LcuCredentials {
    pub port: u16,
    pub token: String,
}

impl fmt::Debug for LcuCredentials {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("LcuCredentials")
            .field("port", &self.port)
            .field("token", &"<redacted>")
            .finish()
    }
}

impl LcuCredentials {
    /// `Authorization` value: `Basic base64("riot:<token>")`.
    pub fn basic_auth_header(&self) -> String {
        let encoded =
            base64::engine::general_purpose::STANDARD.encode(format!("riot:{}", self.token));
        format!("Basic {encoded}")
    }
}

/// Reads `name:pid:port:token:protocol`. The token may itself contain colons.
pub fn parse_lockfile(contents: &str) -> Option<LcuCredentials> {
    let contents = contents.strip_prefix('\u{feff}').unwrap_or(contents);
    let line = contents
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())?;
    let (name, rest) = line.split_once(':')?;
    if name.is_empty() {
        return None;
    }
    let (pid, rest) = rest.split_once(':')?;
    if pid.is_empty() {
        return None;
    }
    let (port_str, rest) = rest.split_once(':')?;
    let (token, protocol) = rest.rsplit_once(':')?;
    if token.is_empty() || protocol.is_empty() {
        return None;
    }
    let port = port_str.parse::<u16>().ok()?;
    if port == 0 {
        return None;
    }
    Some(LcuCredentials {
        port,
        token: token.to_string(),
    })
}

/// Last `--app-port` and `--remoting-auth-token` in a LeagueClientUx log.
pub fn parse_ux_log_credentials(contents: &str) -> Option<LcuCredentials> {
    let mut port = None;
    let mut token = None;
    for word in contents.split_whitespace() {
        let word = word.trim_matches(|ch: char| matches!(ch, '"' | '\'' | ',' | ';'));
        if let Some(value) = word.strip_prefix("--app-port=") {
            let value = value.trim_matches(|ch: char| matches!(ch, '"' | '\''));
            if let Ok(parsed) = value.parse::<u16>()
                && parsed != 0
            {
                port = Some(parsed);
            }
        } else if let Some(value) = word.strip_prefix("--remoting-auth-token=") {
            let value = value.trim_matches(|ch: char| matches!(ch, '"' | '\''));
            if !value.is_empty() {
                token = Some(value.to_string());
            }
        }
    }
    Some(LcuCredentials {
        port: port?,
        token: token?,
    })
}

/// League install directories declared by `RiotClientInstalls.json`.
pub fn league_install_roots_from_json(raw: &str) -> Vec<PathBuf> {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let Some(map) = value.get("associated_client").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut roots = Vec::new();
    for (key, entry) in map {
        if let Some(root) = install_root_from_exe(key) {
            push_unique(&mut roots, root);
        }
        if let Some(path) = entry.as_str()
            && let Some(root) = install_root_from_exe(path)
        {
            push_unique(&mut roots, root);
        }
    }
    roots
}

/// Install roots from the default lockfile paths and `RiotClientInstalls.json`.
///
/// A lockfile does not have to exist. Its parent is still a candidate root so
/// `Config/game.cfg` can be read while the client is closed.
pub fn discover_league_install_roots() -> Vec<PathBuf> {
    install_roots_from_paths(&default_discovery_paths())
}

fn install_roots_from_paths(paths: &DiscoveryPaths) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for lockfile in &paths.lockfiles {
        if let Some(root) = lockfile.parent() {
            push_unique(&mut roots, root.to_path_buf());
        }
    }
    for manifest in &paths.install_manifests {
        let Ok(text) = std::fs::read_to_string(manifest) else {
            continue;
        };
        for root in league_install_roots_from_json(&text) {
            push_unique(&mut roots, root);
        }
    }
    roots
}

/// `WindowMode` from the first readable `Config/game.cfg` under the default install roots.
pub fn read_league_window_mode() -> Option<LeagueWindowMode> {
    read_league_window_mode_from_roots(&discover_league_install_roots())
}

/// First valid `WindowMode` under `<root>/Config/game.cfg`.
///
/// Missing, unreadable, and non-UTF-8 files are skipped. Invalid contents are
/// skipped so a later root can still match.
pub fn read_league_window_mode_from_roots(roots: &[PathBuf]) -> Option<LeagueWindowMode> {
    for root in roots {
        let Some(mode) = window_mode_at_root(root) else {
            continue;
        };
        return Some(mode);
    }
    None
}

fn window_mode_at_root(root: &Path) -> Option<LeagueWindowMode> {
    let path = root.join("Config").join("game.cfg");
    let bytes = std::fs::read(path).ok()?;
    let text = std::str::from_utf8(&bytes).ok()?;
    parse_league_window_mode(text)
}

/// Lockfile on `C:` and `D:`, then a custom root from `RiotClientInstalls.json`,
/// then the newest `*_LeagueClientUx.log`.
pub fn discover_lcu_credentials() -> Option<LcuCredentials> {
    discover_with_paths(&default_discovery_paths())
}

struct DiscoveryPaths {
    lockfiles: Vec<PathBuf>,
    install_manifests: Vec<PathBuf>,
}

fn default_discovery_paths() -> DiscoveryPaths {
    DiscoveryPaths {
        lockfiles: vec![
            PathBuf::from(r"C:\Riot Games\League of Legends\lockfile"),
            PathBuf::from(r"D:\Riot Games\League of Legends\lockfile"),
        ],
        install_manifests: vec![PathBuf::from(
            r"C:\ProgramData\Riot Games\RiotClientInstalls.json",
        )],
    }
}

fn discover_with_paths(paths: &DiscoveryPaths) -> Option<LcuCredentials> {
    for lockfile in &paths.lockfiles {
        if let Some(creds) = credentials_from_lockfile(lockfile) {
            return Some(creds);
        }
    }

    let mut roots = Vec::new();
    for lockfile in &paths.lockfiles {
        if let Some(root) = lockfile.parent() {
            push_unique(&mut roots, root.to_path_buf());
        }
    }
    for manifest in &paths.install_manifests {
        let Ok(text) = std::fs::read_to_string(manifest) else {
            continue;
        };
        for root in league_install_roots_from_json(&text) {
            if let Some(creds) = credentials_from_lockfile(&root.join("lockfile")) {
                return Some(creds);
            }
            push_unique(&mut roots, root);
        }
    }
    credentials_from_newest_log(&roots)
}

fn credentials_from_lockfile(path: &Path) -> Option<LcuCredentials> {
    let text = std::fs::read_to_string(path).ok()?;
    parse_lockfile(&text)
}

fn credentials_from_newest_log(roots: &[PathBuf]) -> Option<LcuCredentials> {
    let mut files = Vec::new();
    for root in roots {
        let dir = root.join("Logs").join("LeagueClient Logs");
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !name.ends_with("_LeagueClientUx.log") {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if !kind.is_file() {
                continue;
            }
            let Ok(modified) = entry.metadata().and_then(|meta| meta.modified()) else {
                continue;
            };
            files.push((modified, entry.path()));
        }
    }
    files.sort_by_key(|file| std::cmp::Reverse(file.0));
    for (_, path) in files {
        let Some(text) = read_head_lossy(&path, UX_LOG_HEAD) else {
            continue;
        };
        if let Some(creds) = parse_ux_log_credentials(&text) {
            return Some(creds);
        }
    }
    None
}

fn read_head_lossy(path: &Path, max: usize) -> Option<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; max];
    let read = file.read(&mut buf).ok()?;
    buf.truncate(read);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn is_league_install_exe(path: &str) -> bool {
    let lower = path.replace('/', "\\").to_ascii_lowercase();
    lower.contains("league of legends")
        && (lower.ends_with("\\leagueclient.exe") || lower.ends_with("\\league of legends.exe"))
}

fn install_root_from_exe(exe: &str) -> Option<PathBuf> {
    if !is_league_install_exe(exe) {
        return None;
    }
    let path = PathBuf::from(exe.replace('/', "\\"));
    let parent = path.parent()?;
    let root = if parent
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("game"))
    {
        parent.parent()?.to_path_buf()
    } else {
        parent.to_path_buf()
    };
    Some(root)
}

fn push_unique(roots: &mut Vec<PathBuf>, root: PathBuf) {
    if root.as_os_str().is_empty() {
        return;
    }
    if !roots.iter().any(|existing| existing == &root) {
        roots.push(root);
    }
}

/// Allowlisted HTTPS client for `https://127.0.0.1:<port>`.
#[derive(Clone)]
pub struct LcuClient {
    http: reqwest::Client,
    creds: LcuCredentials,
    origin: String,
}

impl LcuClient {
    pub fn new(creds: LcuCredentials) -> Result<Self> {
        let http = reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .timeout(Duration::from_millis(2000))
            .connect_timeout(Duration::from_millis(800))
            .pool_max_idle_per_host(2)
            .pool_idle_timeout(Duration::from_secs(15))
            .tcp_keepalive(Duration::from_secs(30))
            .http1_only()
            .build()
            .context("build LCU http client")?;
        let origin = format!("https://127.0.0.1:{}", creds.port);
        Ok(Self {
            http,
            creds,
            origin,
        })
    }

    pub fn port(&self) -> u16 {
        self.creds.port
    }

    /// `GET /lol-summoner/v1/current-summoner` and `GET /riotclient/region-locale`.
    pub async fn fetch_local_summoner(&self) -> Result<LocalSummoner> {
        let summoner = self.get_text("/lol-summoner/v1/current-summoner").await?;
        let region = self.get_text("/riotclient/region-locale").await?;
        parse_local_summoner(&summoner, &region)
    }

    /// `GET /lol-gameflow/v1/gameflow-phase`.
    pub async fn fetch_gameflow_phase(&self) -> Result<GameflowPhase> {
        let body = self.get_text("/lol-gameflow/v1/gameflow-phase").await?;
        Ok(parse_gameflow_phase_body(&body))
    }

    /// `GET /lol-gameflow/v1/session` → `gameData.queue.id`.
    pub async fn fetch_gameflow_queue(&self) -> Result<QueueType> {
        let body = self.get_text("/lol-gameflow/v1/session").await?;
        if body.trim().is_empty() || body.trim() == "null" {
            return Ok(QueueType::Other(0));
        }
        let session: Value = serde_json::from_str(&body).context("gameflow session")?;
        Ok(queue_from_session(&session).unwrap_or(QueueType::Other(0)))
    }

    /// Champ select session plus `GET /lol-summoner/v2/summoners?ids=[...]` for `myTeam`.
    /// `Ok(None)` when the client is not in champ select.
    pub async fn fetch_champ_select(&self) -> Result<Option<ChampSelectState>> {
        let Some(body) = self.get_optional("/lol-champ-select/v1/session").await? else {
            return Ok(None);
        };
        if body.trim().is_empty() || body.trim() == "null" {
            return Ok(None);
        }
        let session: Value = serde_json::from_str(&body).context("champ-select session")?;
        let queue = self
            .fetch_gameflow_queue()
            .await
            .unwrap_or(QueueType::Other(0));
        self.champ_state_from_session(&session, queue).await
    }

    /// `GET /lol-ranked/v1/current-lp-change-notification` → `leaguePointsDelta`.
    pub async fn fetch_lp_change_notification(&self) -> Result<Option<i32>> {
        let Some(body) = self
            .get_optional("/lol-ranked/v1/current-lp-change-notification")
            .await?
        else {
            return Ok(None);
        };
        if body.trim().is_empty() || body.trim() == "null" {
            return Ok(None);
        }
        Ok(parse_lp_notification(&body))
    }

    /// `GET /lol-end-of-game/v1/eog-stats-block`. `Ok(None)` when the block is empty.
    pub async fn fetch_eog_stats_block(&self) -> Result<Option<PostGameSummary>> {
        let Some(body) = self
            .get_optional("/lol-end-of-game/v1/eog-stats-block")
            .await?
        else {
            return Ok(None);
        };
        if body.trim().is_empty() || body.trim() == "null" {
            return Ok(None);
        }
        let payload: Value = serde_json::from_str(&body).context("eog stats block")?;
        Ok(parse_eog_stats_block(&payload))
    }

    /// Replaces any previous `YumBao.gg - <champion>` set and keeps at most 60 other sets.
    pub async fn import_item_set(&self, account_id: u64, build: &ChampionBuild) -> Result<()> {
        let path = format!("/lol-item-sets/v1/item-sets/{account_id}/sets");
        let existing = match self.get_optional(&path).await? {
            Some(body) if !body.trim().is_empty() => {
                Some(serde_json::from_str::<Value>(&body).context("item set document")?)
            }
            _ => None,
        };
        let document = build_item_set_document(account_id, build, existing.as_ref());
        let body = serde_json::to_string(&document).context("encode item sets")?;
        self.exchange(reqwest::Method::PUT, &path, Some(body))
            .await?
            .into_success_text(&path)?;
        Ok(())
    }

    /// Deletes a prior `YumBao.gg -` or `YumYum.gg -` page, or the first editable page if the create is rejected.
    pub async fn import_rune_page(&self, build: &ChampionBuild) -> Result<()> {
        let pages = self.perk_pages().await?;
        if let Some(id) = yumyum_page_id(&pages) {
            self.delete_page(id).await?;
        }
        let payload = rune_page_body(build);
        let mut reply = self
            .exchange(
                reqwest::Method::POST,
                "/lol-perks/v1/pages",
                Some(payload.clone()),
            )
            .await?;
        if !reply.status.is_success() {
            let pages = self.perk_pages().await?;
            let id = first_editable_page_id(&pages)
                .context("rune page was rejected and no editable page is available to replace")?;
            self.delete_page(id).await?;
            reply = self
                .exchange(reqwest::Method::POST, "/lol-perks/v1/pages", Some(payload))
                .await?;
            if !reply.status.is_success() {
                anyhow::bail!("LCU rejected the rune page ({})", reply.status);
            }
        }
        let page: Value = serde_json::from_str(&reply.body).context("rune page response")?;
        if !page
            .get("isValid")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            anyhow::bail!("LCU marked the rune page invalid");
        }
        let id = page
            .get("id")
            .and_then(value_i64)
            .context("rune page response is missing id")?;
        self.exchange(
            reqwest::Method::PUT,
            "/lol-perks/v1/currentpage",
            Some(id.to_string()),
        )
        .await?
        .into_success_text("/lol-perks/v1/currentpage")?;
        Ok(())
    }

    /// `PATCH /lol-champ-select/v1/session/my-selection`.
    ///
    /// Returns `Ok(false)` for Ultimate Spellbook and for spells the summoner has not unlocked.
    pub async fn import_summoner_spells(
        &self,
        build: &ChampionBuild,
        summoner_level: u32,
        flash_on_f: bool,
        swap_other: bool,
    ) -> Result<bool> {
        let Some((spell1, spell2)) =
            plan_summoner_spells(build, summoner_level, flash_on_f, swap_other)
        else {
            return Ok(false);
        };
        let body = json!({ "spell1Id": spell1, "spell2Id": spell2 }).to_string();
        self.exchange(
            reqwest::Method::PATCH,
            "/lol-champ-select/v1/session/my-selection",
            Some(body),
        )
        .await?
        .into_success_text("/lol-champ-select/v1/session/my-selection")?;
        Ok(true)
    }

    /// Champions the local player can pick: owned, rented, or free this queue.
    pub async fn fetch_owned_champion_ids(&self) -> Result<Vec<u32>> {
        let body = self
            .get_text("/lol-champ-select/v1/all-grid-champions")
            .await?;
        let value: Value = serde_json::from_str(&body).context("champion grid")?;
        Ok(parse_owned_champion_ids(&value))
    }

    /// `GET /lol-champion-mastery/v1/local-player/champion-mastery`.
    pub async fn fetch_local_champion_mastery(&self) -> Result<Vec<LocalMasteryEntry>> {
        let body = self
            .get_text("/lol-champion-mastery/v1/local-player/champion-mastery")
            .await?;
        let value: Value = serde_json::from_str(&body).context("champion mastery")?;
        Ok(parse_local_mastery(&value))
    }

    /// Hover (`completed: false`) or lock (`completed: true`) the local action.
    pub async fn hover_or_lock_action(
        &self,
        action_id: i64,
        champion_id: u32,
        lock: bool,
    ) -> Result<()> {
        let path = format!("/lol-champ-select/v1/session/actions/{action_id}");
        let body = json!({ "championId": champion_id, "completed": lock }).to_string();
        self.exchange(reqwest::Method::PATCH, &path, Some(body))
            .await?
            .into_success_text(&path)?;
        Ok(())
    }

    /// `POST /lol-champ-select/v1/session/bench/swap/{championId}` for ARAM.
    pub async fn swap_bench_champion(&self, champion_id: u32) -> Result<()> {
        let path = format!("/lol-champ-select/v1/session/bench/swap/{champion_id}");
        self.exchange(reqwest::Method::POST, &path, Some("{}".to_string()))
            .await?
            .into_success_text(&path)?;
        Ok(())
    }

    async fn champ_state_from_session(
        &self,
        session: &Value,
        queue: QueueType,
    ) -> Result<Option<ChampSelectState>> {
        if !session.is_object() {
            return Ok(None);
        }
        let ids = my_team_summoner_ids(session);
        let names = if ids.is_empty() {
            Vec::new()
        } else {
            self.fetch_named_summoners(&ids).await?
        };
        Ok(assemble_champ_select(session, queue, &names))
    }

    async fn fetch_named_summoners(&self, ids: &[u64]) -> Result<Vec<NamedSummoner>> {
        let list = ids
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let path = format!("/lol-summoner/v2/summoners?ids=[{list}]");
        let body = self.get_text(&path).await?;
        let value: Value = serde_json::from_str(&body).context("summoner roster")?;
        let Some(rows) = value.as_array() else {
            anyhow::bail!("summoner roster was not a list");
        };
        let mut names = Vec::new();
        for row in rows {
            let Some(id) = row.get("summonerId").and_then(value_u64) else {
                continue;
            };
            let game_name = row.get("gameName").and_then(Value::as_str).unwrap_or("");
            let tag_line = row.get("tagLine").and_then(Value::as_str).unwrap_or("");
            let display = row.get("displayName").and_then(Value::as_str).unwrap_or("");
            let name = format_riot_name(game_name, tag_line, display);
            if !name.is_empty() {
                names.push(NamedSummoner { id, name });
            }
        }
        Ok(names)
    }

    async fn perk_pages(&self) -> Result<Value> {
        let body = self.get_text("/lol-perks/v1/pages").await?;
        serde_json::from_str(&body).context("rune pages")
    }

    async fn delete_page(&self, id: i64) -> Result<()> {
        let path = format!("/lol-perks/v1/pages/{id}");
        let reply = self.exchange(reqwest::Method::DELETE, &path, None).await?;
        if reply.status.is_success() || reply.status.as_u16() == 404 {
            Ok(())
        } else {
            anyhow::bail!("LCU failed to delete rune page {id} ({})", reply.status);
        }
    }

    async fn get_text(&self, path: &str) -> Result<String> {
        self.exchange(reqwest::Method::GET, path, None)
            .await?
            .into_success_text(path)
    }

    async fn get_optional(&self, path: &str) -> Result<Option<String>> {
        self.exchange(reqwest::Method::GET, path, None)
            .await?
            .into_optional(path)
    }

    async fn exchange(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<String>,
    ) -> Result<HttpReply> {
        let url = format!("{}{path}", self.origin);
        let mut request = self
            .http
            .request(method, &url)
            .header(AUTHORIZATION, self.creds.basic_auth_header())
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(body) = body {
            request = request
                .header(reqwest::header::CONTENT_TYPE, "application/json")
                .body(body);
        }
        let response = request
            .send()
            .await
            .with_context(|| format!("LCU request failed for {path}"))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .with_context(|| format!("LCU response body failed for {path}"))?;
        Ok(HttpReply { status, body })
    }
}

struct HttpReply {
    status: reqwest::StatusCode,
    body: String,
}

impl HttpReply {
    fn into_success_text(self, path: &str) -> Result<String> {
        if self.status.is_success() {
            Ok(self.body)
        } else {
            anyhow::bail!("LCU {path} returned {}", self.status);
        }
    }

    fn into_optional(self, path: &str) -> Result<Option<String>> {
        if self.status.as_u16() == 404 {
            Ok(None)
        } else {
            self.into_success_text(path).map(Some)
        }
    }
}

struct NamedSummoner {
    id: u64,
    name: String,
}

fn parse_local_summoner(summoner_json: &str, region_json: &str) -> Result<LocalSummoner> {
    let summoner: Value = serde_json::from_str(summoner_json).context("current summoner")?;
    let region_doc: Value = serde_json::from_str(region_json).context("region locale")?;
    let account_id = summoner
        .get("accountId")
        .and_then(value_u64)
        .context("current summoner is missing accountId")?;
    let summoner_id = summoner
        .get("summonerId")
        .and_then(value_u64)
        .context("current summoner is missing summonerId")?;
    let summoner_level = summoner
        .get("summonerLevel")
        .and_then(value_u64)
        .unwrap_or(1)
        .min(u64::from(u32::MAX)) as u32;
    let game_name = summoner
        .get("gameName")
        .and_then(Value::as_str)
        .unwrap_or("");
    let tag_line = summoner
        .get("tagLine")
        .and_then(Value::as_str)
        .unwrap_or("");
    let display = summoner
        .get("displayName")
        .and_then(Value::as_str)
        .unwrap_or("");
    let (game_name, tag_line) = if !game_name.is_empty() {
        (game_name.to_string(), tag_line.to_string())
    } else if let Some((name, tag)) = display.split_once('#') {
        (name.trim().to_string(), tag.trim().to_string())
    } else {
        (display.trim().to_string(), tag_line.to_string())
    };
    if game_name.is_empty() {
        anyhow::bail!("current summoner has no Riot ID");
    }
    let web_region = region_doc
        .get("webRegion")
        .and_then(Value::as_str)
        .or_else(|| region_doc.get("region").and_then(Value::as_str))
        .unwrap_or("na");
    Ok(LocalSummoner {
        account_id,
        summoner_id,
        summoner_level,
        riot_id: RiotId::new(game_name, tag_line, Region::normalize(web_region)),
    })
}

fn parse_gameflow_phase_body(body: &str) -> GameflowPhase {
    let trimmed = body.trim();
    if let Ok(Value::String(phase)) = serde_json::from_str::<Value>(trimmed) {
        return GameflowPhase::from_lcu_str(&phase);
    }
    GameflowPhase::from_lcu_str(trimmed.trim_matches('"'))
}

fn phase_from_session(session: &Value) -> Option<GameflowPhase> {
    let raw = session.get("phase")?.as_str()?;
    Some(GameflowPhase::from_lcu_str(raw))
}

fn queue_from_session(session: &Value) -> Option<QueueType> {
    let id = session.pointer("/gameData/queue/id").and_then(value_u32)?;
    Some(QueueType::from_queue_id(id))
}

fn parse_lp_notification(body: &str) -> Option<i32> {
    let value: Value = serde_json::from_str(body).ok()?;
    value.get("leaguePointsDelta").and_then(value_i32)
}

/// Parses `/lol-end-of-game/v1/eog-stats-block`. `None` when the payload has no players.
pub fn parse_eog_stats_block(payload: &Value) -> Option<PostGameSummary> {
    if !payload.is_object() {
        return None;
    }
    let raw_teams = payload.get("teams")?.as_array()?;
    let hint = local_hint(payload);
    let mut parsed = Vec::new();
    for team in raw_teams {
        if let Some(team) = parse_eog_team(team, &hint) {
            parsed.push(team);
        }
    }
    let duration_secs = eog_duration_secs(payload);
    let early = eog_flag(payload, "gameEndedInEarlySurrender");
    let is_remake = early || (duration_secs > 0 && duration_secs <= 270);
    let mut teams = normalize_eog_teams(parsed, duration_secs, is_remake)?;
    let player_count: usize = teams.iter().map(|team| team.players.len()).sum();
    if player_count == 0 {
        return None;
    }
    let mut claimed = false;
    for team in &mut teams {
        for player in &mut team.players {
            if player.is_local && claimed {
                player.is_local = false;
            } else if player.is_local {
                claimed = true;
            }
        }
    }
    let (local_team_index, local_player_index) = teams
        .iter()
        .enumerate()
        .find_map(|(team_index, team)| {
            team.players
                .iter()
                .position(|player| player.is_local)
                .map(|player_index| (team_index, player_index))
        })
        .unwrap_or((0, 0));
    award_badges(&mut teams, is_remake);
    let win = teams.get(local_team_index).is_some_and(|team| team.win);
    let queue = queue_from_eog(payload);
    let local_player = teams
        .get(local_team_index)
        .and_then(|team| team.players.get(local_player_index));
    let local_puuid = nonempty_owned(hint.puuid).or_else(|| {
        local_player
            .filter(|player| player.is_local)
            .map(|player| player.puuid.clone())
            .filter(|puuid| !puuid.is_empty())
    });
    let local_riot_id = nonempty_owned(hint.riot_id).or_else(|| {
        local_player
            .filter(|player| player.is_local)
            .map(|player| player.riot_id.clone())
            .filter(|riot_id| !riot_id.is_empty())
    });
    Some(PostGameSummary {
        game_id: payload.get("gameId").and_then(value_u64).unwrap_or(0),
        queue,
        duration_secs,
        win,
        is_remake,
        local_puuid,
        local_summoner_id: (hint.summoner_id != 0).then_some(hint.summoner_id),
        local_riot_id,
        lp: PostGameLpState::for_match(queue.is_ranked(), is_remake, None),
        local_rank: None,
        teams,
        local_team_index,
        local_player_index,
    })
}

struct LocalHint {
    puuid: String,
    summoner_id: u64,
    riot_id: String,
}

fn local_hint(payload: &Value) -> LocalHint {
    let local = payload.get("localPlayer");
    let game_name = first_text(local, &["riotIdGameName", "gameName"]);
    let tag = first_text(local, &["riotIdTagLine", "tagLine"]);
    let combined = first_text(local, &["riotId"]);
    let riot_id = if combined.contains('#') {
        combined
    } else if !game_name.is_empty() && !tag.is_empty() {
        format!("{game_name}#{tag}")
    } else if !game_name.is_empty() {
        game_name
    } else {
        combined
    };
    LocalHint {
        puuid: first_text(local, &["puuid"]),
        summoner_id: local
            .and_then(|value| value.get("summonerId"))
            .and_then(value_u64)
            .unwrap_or(0),
        riot_id,
    }
}

struct ParsedTeam {
    team_id: u32,
    win: bool,
    team_objectives: PostGameObjectives,
    players: Vec<(PostGamePlayer, PostGameObjectives)>,
}

fn parse_eog_team(team: &Value, hint: &LocalHint) -> Option<ParsedTeam> {
    if !team.is_object() {
        return None;
    }
    let players_value = team.get("players").and_then(Value::as_array)?;
    let team_id = team.get("teamId").and_then(value_u32).unwrap_or(0);
    let mut players = Vec::new();
    let mut wins = 0_u32;
    let mut losses = 0_u32;
    for player in players_value {
        let Some(parsed) = parse_eog_player(player, hint) else {
            continue;
        };
        match player_win_flag(player) {
            Some(true) => wins += 1,
            Some(false) => losses += 1,
            None => {}
        }
        players.push(parsed);
    }
    let win = team
        .get("isWinningTeam")
        .and_then(value_bool)
        .or_else(|| team.pointer("/stats/WIN").and_then(value_bool))
        .unwrap_or(wins > 0 && wins >= losses);
    let team_objectives = objectives_from(team.get("stats").unwrap_or(team));
    Some(ParsedTeam {
        team_id,
        win,
        team_objectives,
        players,
    })
}

fn parse_eog_player(
    player: &Value,
    hint: &LocalHint,
) -> Option<(PostGamePlayer, PostGameObjectives)> {
    if !player.is_object() {
        return None;
    }
    let champion_id = player.get("championId").and_then(value_u32).unwrap_or(0);
    let champion_name = text_field(player, "championName");
    let game_name = first_text(Some(player), &["riotIdGameName", "riotId"]);
    let tag = text_field(player, "riotIdTagLine");
    let riot_id = if game_name.contains('#') {
        game_name
    } else if !game_name.is_empty() && !tag.is_empty() {
        format!("{game_name}#{tag}")
    } else {
        game_name
    };
    let summoner_name = {
        let name = text_field(player, "summonerName");
        if !name.is_empty() {
            name
        } else if riot_id.contains('#') {
            riot_id
                .split_once('#')
                .map(|(name, _)| name.to_string())
                .unwrap_or(riot_id.clone())
        } else if !riot_id.is_empty() {
            riot_id.clone()
        } else {
            String::new()
        }
    };
    let puuid = text_field(player, "puuid");
    let summoner_id = player.get("summonerId").and_then(value_u64).unwrap_or(0);
    let flagged = player
        .get("isLocalPlayer")
        .and_then(value_bool)
        .or_else(|| player.get("isLocal").and_then(value_bool))
        .unwrap_or(false);
    let is_local = flagged
        || (!hint.puuid.is_empty() && puuid == hint.puuid)
        || (hint.summoner_id != 0 && summoner_id == hint.summoner_id);
    let (items, trinket) = player_items(player);
    let objectives = objectives_from(player.get("stats").unwrap_or(player));
    let minions = stat_u32(
        player,
        &["MINIONS_KILLED", "minionsKilled", "totalMinionsKilled"],
    );
    let neutral = stat_u32(player, &["NEUTRAL_MINIONS_KILLED", "neutralMinionsKilled"]);
    Some((
        PostGamePlayer {
            champion_id,
            champion_name,
            summoner_name,
            riot_id,
            puuid,
            level: stat_u32(player, &["LEVEL", "level", "champLevel"]),
            kills: stat_u32(player, &["CHAMPIONS_KILLED", "kills"]),
            deaths: stat_u32(player, &["NUM_DEATHS", "deaths"]),
            assists: stat_u32(player, &["ASSISTS", "assists"]),
            cs: minions.saturating_add(neutral),
            gold: stat_u32(player, &["GOLD_EARNED", "goldEarned"]),
            damage_dealt: stat_u32(
                player,
                &[
                    "TOTAL_DAMAGE_DEALT_TO_CHAMPIONS",
                    "totalDamageDealtToChampions",
                ],
            ),
            damage_taken: stat_u32(player, &["TOTAL_DAMAGE_TAKEN", "totalDamageTaken"]),
            vision_score: stat_u32(player, &["VISION_SCORE", "visionScore"]),
            items,
            trinket,
            spell1_id: player
                .get("spell1Id")
                .or_else(|| player.get("spell1"))
                .and_then(value_u32)
                .unwrap_or(0),
            spell2_id: player
                .get("spell2Id")
                .or_else(|| player.get("spell2"))
                .and_then(value_u32)
                .unwrap_or(0),
            is_local,
            carry_score: 0,
            badge: None,
        },
        objectives,
    ))
}

fn player_win_flag(player: &Value) -> Option<bool> {
    player
        .pointer("/stats/WIN")
        .and_then(value_bool)
        .or_else(|| player.get("win").and_then(value_bool))
}

fn player_items(player: &Value) -> ([u32; 6], u32) {
    let stats = player.get("stats");
    let mut items = [0; 6];
    let mut from_stats = false;
    if let Some(stats) = stats {
        for (slot, item) in items.iter_mut().enumerate() {
            let key = format!("ITEM{slot}");
            if let Some(id) = stats.get(&key).and_then(value_u32) {
                *item = id;
                if id > 0 {
                    from_stats = true;
                }
            }
        }
        if from_stats || stats.get("ITEM0").is_some() {
            let trinket = stats.get("ITEM6").and_then(value_u32).unwrap_or(0);
            return (items, trinket);
        }
    }
    if let Some(list) = player.get("items").and_then(Value::as_array) {
        for (slot, value) in list.iter().take(6).enumerate() {
            items[slot] = value_u32(value).unwrap_or(0);
        }
        let trinket = list.get(6).and_then(value_u32).unwrap_or(0);
        return (items, trinket);
    }
    (items, 0)
}

fn objectives_from(source: &Value) -> PostGameObjectives {
    PostGameObjectives {
        turrets: stat_u32(source, &["TURRETS_KILLED", "turretKills", "towerKills"]),
        inhibitors: stat_u32(source, &["BARRACKS_KILLED", "inhibitorKills"]),
        dragons: stat_u32(source, &["DRAGON_KILLS", "dragonKills"]),
        barons: stat_u32(source, &["BARON_KILLS", "baronKills"]),
        heralds: stat_u32(source, &["RIFT_HERALD_KILLS", "riftHeraldKills"]),
    }
}

fn stat_u32(source: &Value, keys: &[&str]) -> u32 {
    let stats = source.get("stats");
    for key in keys {
        if let Some(value) = source.get(*key).and_then(value_u32) {
            return value;
        }
        if let Some(value) = stats.and_then(|stats| stats.get(*key)).and_then(value_u32) {
            return value;
        }
    }
    0
}

fn normalize_eog_teams(
    mut teams: Vec<ParsedTeam>,
    duration_secs: u32,
    is_remake: bool,
) -> Option<[PostGameTeam; 2]> {
    if teams.is_empty() {
        return None;
    }
    let mut order = take_team(&mut teams, 100);
    if order.is_none() && !teams.is_empty() {
        order = Some(teams.remove(0));
    }
    let mut chaos = take_team(&mut teams, 200);
    if chaos.is_none() && !teams.is_empty() {
        chaos = Some(teams.remove(0));
    }
    let order = order
        .map(|team| materialize_team(team, 100, duration_secs, is_remake))
        .unwrap_or_else(|| empty_eog_team(100));
    let chaos = chaos
        .map(|team| materialize_team(team, 200, duration_secs, is_remake))
        .unwrap_or_else(|| empty_eog_team(200));
    Some([order, chaos])
}

fn take_team(teams: &mut Vec<ParsedTeam>, team_id: u32) -> Option<ParsedTeam> {
    let index = teams.iter().position(|team| team.team_id == team_id)?;
    Some(teams.remove(index))
}

fn materialize_team(
    parsed: ParsedTeam,
    fallback_id: u32,
    duration_secs: u32,
    is_remake: bool,
) -> PostGameTeam {
    let team_id = if parsed.team_id == 100 || parsed.team_id == 200 {
        parsed.team_id
    } else {
        fallback_id
    };
    let summed = sum_objectives(parsed.players.iter().map(|(_, objectives)| *objectives));
    let objectives = if summed.points() > 0 {
        summed
    } else {
        parsed.team_objectives
    };
    let kills = parsed.players.iter().map(|(player, _)| player.kills).sum();
    let deaths = parsed.players.iter().map(|(player, _)| player.deaths).sum();
    let assists = parsed
        .players
        .iter()
        .map(|(player, _)| player.assists)
        .sum();
    let gold = parsed.players.iter().map(|(player, _)| player.gold).sum();
    let damage_dealt = parsed
        .players
        .iter()
        .map(|(player, _)| player.damage_dealt)
        .sum();
    let vision_score = parsed
        .players
        .iter()
        .map(|(player, _)| player.vision_score)
        .sum();
    let team_objective_points = objectives.points();
    let win = parsed.win;
    let players = parsed
        .players
        .into_iter()
        .map(|(mut player, personal)| {
            player.carry_score = compute_carry_score(&CarryScoreInput {
                kills: player.kills,
                deaths: player.deaths,
                assists: player.assists,
                cs: player.cs,
                damage_dealt: player.damage_dealt,
                vision_score: player.vision_score,
                objective_points: personal.points(),
                team_kills: kills,
                team_damage: damage_dealt,
                team_objective_points,
                duration_secs,
                win,
                is_remake,
            });
            player
        })
        .collect();
    PostGameTeam {
        team_id,
        win,
        kills,
        deaths,
        assists,
        gold,
        damage_dealt,
        vision_score,
        objectives,
        players,
    }
}

fn sum_objectives(items: impl Iterator<Item = PostGameObjectives>) -> PostGameObjectives {
    let mut total = PostGameObjectives::default();
    for item in items {
        total.turrets = total.turrets.saturating_add(item.turrets);
        total.inhibitors = total.inhibitors.saturating_add(item.inhibitors);
        total.dragons = total.dragons.saturating_add(item.dragons);
        total.barons = total.barons.saturating_add(item.barons);
        total.heralds = total.heralds.saturating_add(item.heralds);
    }
    total
}

fn empty_eog_team(team_id: u32) -> PostGameTeam {
    PostGameTeam {
        team_id,
        win: false,
        kills: 0,
        deaths: 0,
        assists: 0,
        gold: 0,
        damage_dealt: 0,
        vision_score: 0,
        objectives: PostGameObjectives::default(),
        players: Vec::new(),
    }
}

fn eog_duration_secs(payload: &Value) -> u32 {
    let raw = payload
        .get("gameLength")
        .or_else(|| payload.get("gameDuration"))
        .and_then(value_f64)
        .unwrap_or(0.0);
    if !raw.is_finite() || raw <= 0.0 {
        return 0;
    }
    let secs = if raw > 20_000.0 { raw / 1000.0 } else { raw };
    secs.round().clamp(0.0, u32::MAX as f64) as u32
}

fn eog_flag(payload: &Value, key: &str) -> bool {
    payload.get(key).and_then(value_bool).unwrap_or(false)
}

fn queue_from_eog(payload: &Value) -> QueueType {
    if let Some(id) = payload.get("queueId").and_then(value_u32) {
        return QueueType::from_queue_id(id);
    }
    let raw = payload
        .get("queueType")
        .or_else(|| payload.get("gameType"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    match raw.as_str() {
        "RANKED_SOLO_5X5" | "RANKED_SOLO" => return QueueType::RankedSolo,
        "RANKED_FLEX_SR" | "RANKED_FLEX" | "RANKED_FLEX_5X5" => return QueueType::RankedFlex,
        "TEAM_BUILDER_DRAFT_UNRANKED_5X5" | "NORMAL" | "NORMAL_5X5" => {
            return QueueType::NormalDraft;
        }
        "BLIND" | "NORMAL_BLIND" => return QueueType::NormalBlind,
        "QUICKPLAY" => return QueueType::Quickplay,
        "SWIFTPLAY" => return QueueType::Swiftplay,
        "ARAM_UNRANKED_5X5" | "ARAM" => return QueueType::Aram,
        "CHERRY" | "ARENA" => return QueueType::Arena,
        "CLASH" => return QueueType::Clash,
        "URF" | "URF_5X5" | "ARURF" => return QueueType::Urf,
        "NEXUS_BLITZ" | "NEXUSBLITZ" => return QueueType::NexusBlitz,
        "ONEFORALL_5X5" | "ONE_FOR_ALL" | "ONEFORALL" => return QueueType::OneForAll,
        "ULTBOOK" | "ULTIMATE_SPELLBOOK" => return QueueType::UltimateSpellbook,
        "RANKED_TFT" => return QueueType::TftRanked,
        "RANKED_TFT_DOUBLE_UP" => return QueueType::TftDoubleUp,
        _ => {}
    }
    let mode = payload
        .get("gameMode")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_ascii_uppercase();
    match mode.as_str() {
        "ARAM" => QueueType::Aram,
        "URF" => QueueType::Urf,
        "CHERRY" => QueueType::Arena,
        "SWIFTPLAY" => QueueType::Swiftplay,
        "NEXUSBLITZ" => QueueType::NexusBlitz,
        "ONEFORALL" => QueueType::OneForAll,
        "ULTBOOK" => QueueType::UltimateSpellbook,
        "CLASSIC" if eog_flag(payload, "ranked") || eog_flag(payload, "isRanked") => {
            QueueType::RankedSolo
        }
        "CLASSIC" => QueueType::NormalDraft,
        _ => QueueType::Other(0),
    }
}

fn first_text(source: Option<&Value>, keys: &[&str]) -> String {
    let Some(source) = source else {
        return String::new();
    };
    for key in keys {
        let text = text_field(source, key);
        if !text.is_empty() {
            return text;
        }
    }
    String::new()
}

fn text_field(source: &Value, key: &str) -> String {
    source
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string()
}

fn nonempty_owned(text: String) -> Option<String> {
    (!text.is_empty()).then_some(text)
}

fn format_riot_name(game_name: &str, tag_line: &str, display_name: &str) -> String {
    if !game_name.is_empty() && !tag_line.is_empty() {
        format!("{game_name}#{tag_line}")
    } else if !game_name.is_empty() {
        game_name.to_string()
    } else {
        display_name.to_string()
    }
}

fn assemble_champ_select(
    session: &Value,
    queue: QueueType,
    names: &[NamedSummoner],
) -> Option<ChampSelectState> {
    if !session.is_object() {
        return None;
    }
    if session.get("myTeam").is_none() && session.get("theirTeam").is_none() {
        return None;
    }
    let my_team = team_array(session, "myTeam");
    let their_team = team_array(session, "theirTeam");
    let local_cell = session.get("localPlayerCellId").and_then(value_i64);
    let local_member = my_team.iter().find(|member| {
        local_cell.is_some_and(|cell| member.get("cellId").and_then(value_i64) == Some(cell))
    });
    let local_role = local_member
        .and_then(|member| member.get("assignedPosition"))
        .and_then(Value::as_str)
        .map(Role::from_riot_str)
        .unwrap_or(Role::None);
    let local_champion_id = local_member.and_then(|member| member_champion(session, member));
    let my_cells = my_team
        .iter()
        .filter_map(|member| member.get("cellId").and_then(value_i64))
        .collect::<std::collections::HashSet<_>>();
    let (ally_bans, enemy_bans) = bans_of(session, &my_cells);
    let opponent_champion_id = if is_lane(local_role) {
        their_team.iter().find_map(|member| {
            let role = member
                .get("assignedPosition")
                .and_then(Value::as_str)
                .map(Role::from_riot_str)
                .unwrap_or(Role::None);
            if role == local_role {
                member_champion(session, member)
            } else {
                None
            }
        })
    } else {
        None
    };
    Some(ChampSelectState {
        queue,
        local_champion_id,
        local_role,
        opponent_champion_id,
        ally_champions: champions_of(session, my_team),
        enemy_champions: champions_of(session, their_team),
        ally_names: ally_names(my_team, names),
        local_cell,
        local_action: local_action_of(session, local_cell),
        allies: seats_of(session, my_team, local_cell),
        enemies: seats_of(session, their_team, local_cell),
        ally_bans,
        enemy_bans,
        bench: bench_of(session),
        timer: timer_of(session),
    })
}

fn seats_of(session: &Value, team: &[Value], local_cell: Option<i64>) -> Vec<ChampSelectSeat> {
    team.iter()
        .map(|member| {
            let cell_id = member.get("cellId").and_then(value_i64).unwrap_or(-1);
            let locked_id = nonzero_champ(member.get("championId")).unwrap_or(0);
            let pick_intent = nonzero_champ(member.get("championPickIntent"))
                .or_else(|| {
                    if locked_id == 0 {
                        hovered_champion(session, cell_id)
                    } else {
                        None
                    }
                })
                .unwrap_or(0);
            let role = member
                .get("assignedPosition")
                .and_then(Value::as_str)
                .map(Role::from_riot_str)
                .unwrap_or(Role::None);
            ChampSelectSeat {
                cell_id,
                champion_id: locked_id,
                pick_intent,
                locked: locked_id != 0,
                is_local: local_cell == Some(cell_id),
                role,
            }
        })
        .collect()
}

fn bans_of(session: &Value, my_cells: &std::collections::HashSet<i64>) -> (Vec<u32>, Vec<u32>) {
    let mut ally = Vec::new();
    let mut enemy = Vec::new();
    let mut saw_completed = false;
    if let Some(groups) = session.get("actions").and_then(Value::as_array) {
        for group in groups {
            let Some(actions) = group.as_array() else {
                continue;
            };
            for action in actions {
                let kind = action.get("type").and_then(Value::as_str).unwrap_or("");
                if !kind.eq_ignore_ascii_case("ban") {
                    continue;
                }
                if !action
                    .get("completed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    continue;
                }
                saw_completed = true;
                let id = action.get("championId").and_then(value_u32).unwrap_or(0);
                let ally_action = action
                    .get("isAllyAction")
                    .and_then(Value::as_bool)
                    .unwrap_or_else(|| {
                        action
                            .get("actorCellId")
                            .and_then(value_i64)
                            .is_some_and(|cell| my_cells.contains(&cell))
                    });
                if ally_action {
                    ally.push(id);
                } else {
                    enemy.push(id);
                }
            }
        }
    }
    let listed_ally = champ_id_list(session.pointer("/bans/myTeamBans"));
    let listed_enemy = champ_id_list(session.pointer("/bans/theirTeamBans"));
    if !saw_completed {
        return (listed_ally, listed_enemy);
    }
    (
        pad_ban_slots(ally, listed_ally),
        pad_ban_slots(enemy, listed_enemy),
    )
}

fn pad_ban_slots(mut from_actions: Vec<u32>, from_array: Vec<u32>) -> Vec<u32> {
    if from_array.len() > from_actions.len() {
        from_actions.extend_from_slice(&from_array[from_actions.len()..]);
    }
    from_actions
}

fn champ_id_list(value: Option<&Value>) -> Vec<u32> {
    let Some(rows) = value.and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .map(|item| {
            if item.is_object() {
                item.get("championId").and_then(value_u32).unwrap_or(0)
            } else {
                value_u32(item).unwrap_or(0)
            }
        })
        .collect()
}

fn local_action_of(session: &Value, local_cell: Option<i64>) -> Option<ChampSelectAction> {
    let cell = local_cell?;
    let planning = session
        .pointer("/timer/phase")
        .and_then(Value::as_str)
        .is_some_and(|phase| phase.eq_ignore_ascii_case("PLANNING"));
    let groups = session.get("actions")?.as_array()?;
    let mut planning_pick = None;
    let mut in_progress = None;
    for group in groups {
        let Some(actions) = group.as_array() else {
            continue;
        };
        for action in actions {
            let actor = action
                .get("actorCellId")
                .or_else(|| action.get("cellId"))
                .and_then(value_i64);
            if actor != Some(cell) {
                continue;
            }
            let Some(parsed) = parse_select_action(action) else {
                continue;
            };
            if planning && parsed.kind == ChampSelectActionKind::Pick && !parsed.is_completed() {
                planning_pick = Some(parsed.clone());
            }
            if parsed.is_in_progress() {
                in_progress = Some(parsed);
            }
        }
    }
    if planning {
        planning_pick.or(in_progress)
    } else {
        in_progress
    }
}

fn parse_select_action(action: &Value) -> Option<ChampSelectAction> {
    let kind_raw = action.get("type").and_then(Value::as_str)?;
    let kind = if kind_raw.eq_ignore_ascii_case("ban") {
        ChampSelectActionKind::Ban
    } else if kind_raw.eq_ignore_ascii_case("pick") {
        ChampSelectActionKind::Pick
    } else {
        return None;
    };
    let in_progress = action
        .get("isInProgress")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let completed = action
        .get("completed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Some(ChampSelectAction {
        id: action.get("id").and_then(value_i64).unwrap_or(0),
        kind,
        champion_id: action.get("championId").and_then(value_u32).unwrap_or(0),
        phase: ChampSelectActionPhase::from_lcu_flags(in_progress, completed),
    })
}

fn timer_of(session: &Value) -> Option<ChampSelectTimer> {
    let timer = session.get("timer")?;
    if !timer.is_object() {
        return None;
    }
    let phase = timer
        .get("phase")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    if phase.is_empty() && timer.get("adjustedTimeLeftInPhase").is_none() {
        return None;
    }
    Some(ChampSelectTimer {
        phase,
        adjusted_time_left_ms: timer
            .get("adjustedTimeLeftInPhase")
            .and_then(value_u64)
            .unwrap_or(0),
        total_time_ms: timer
            .get("totalTimeInPhase")
            .and_then(value_u64)
            .unwrap_or(0),
        epoch_ms: timer
            .get("internalNowInEpochMs")
            .and_then(value_u64)
            .unwrap_or(0),
    })
}

fn bench_of(session: &Value) -> Vec<u32> {
    let Some(rows) = session.get("benchChampions").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|item| {
            if item.is_object() {
                nonzero_champ(item.get("championId"))
            } else {
                nonzero_champ(Some(item))
            }
        })
        .collect()
}

fn parse_owned_champion_ids(value: &Value) -> Vec<u32> {
    let Some(rows) = value.as_array() else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for row in rows {
        let id = row
            .get("championId")
            .or_else(|| row.get("id"))
            .and_then(value_u32)
            .unwrap_or(0);
        if id == 0 {
            continue;
        }
        let playable = row.get("owned").and_then(Value::as_bool).unwrap_or(false)
            || row.get("rented").and_then(Value::as_bool).unwrap_or(false)
            || row
                .get("freeToPlay")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            || row
                .get("freeToPlayForQueue")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        if playable {
            ids.push(id);
        }
    }
    ids
}

fn parse_local_mastery(value: &Value) -> Vec<LocalMasteryEntry> {
    let Some(rows) = value.as_array() else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|row| {
            let champion_id = row.get("championId").and_then(value_u32).unwrap_or(0);
            if champion_id == 0 {
                return None;
            }
            Some(LocalMasteryEntry {
                champion_id,
                level: row.get("championLevel").and_then(value_u32).unwrap_or(0),
                points: row.get("championPoints").and_then(value_u64).unwrap_or(0),
            })
        })
        .collect()
}

fn member_champion(session: &Value, member: &Value) -> Option<u32> {
    if let Some(id) = nonzero_champ(member.get("championId")) {
        return Some(id);
    }
    let cell = member.get("cellId").and_then(value_i64)?;
    hovered_champion(session, cell)
}

fn champions_of(session: &Value, team: &[Value]) -> Vec<u32> {
    team.iter()
        .filter_map(|member| member_champion(session, member))
        .collect()
}

fn hovered_champion(session: &Value, cell: i64) -> Option<u32> {
    let groups = session.get("actions")?.as_array()?;
    let mut found = None;
    for group in groups {
        let Some(actions) = group.as_array() else {
            continue;
        };
        for action in actions {
            let actor = action
                .get("actorCellId")
                .or_else(|| action.get("cellId"))
                .and_then(value_i64);
            if actor != Some(cell) {
                continue;
            }
            let kind = action.get("type").and_then(Value::as_str).unwrap_or("");
            if !kind.eq_ignore_ascii_case("pick") {
                continue;
            }
            if let Some(id) = nonzero_champ(action.get("championId")) {
                found = Some(id);
            }
        }
    }
    found
}

fn ally_names(team: &[Value], names: &[NamedSummoner]) -> Vec<String> {
    let mut out = Vec::new();
    for member in team {
        let Some(id) = member.get("summonerId").and_then(value_u64) else {
            continue;
        };
        if id == 0 {
            continue;
        }
        if let Some(named) = names.iter().find(|named| named.id == id)
            && !named.name.is_empty()
        {
            out.push(named.name.clone());
        }
    }
    out
}

fn my_team_summoner_ids(session: &Value) -> Vec<u64> {
    team_array(session, "myTeam")
        .iter()
        .filter_map(|member| member.get("summonerId").and_then(value_u64))
        .filter(|id| *id != 0)
        .collect()
}

fn team_array<'a>(session: &'a Value, key: &str) -> &'a [Value] {
    session
        .get(key)
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn is_lane(role: Role) -> bool {
    matches!(
        role,
        Role::Top | Role::Jungle | Role::Mid | Role::Adc | Role::Support
    )
}

fn nonzero_champ(value: Option<&Value>) -> Option<u32> {
    let id = value_u32(value?)?;
    (id != 0).then_some(id)
}

/// Item-set document written to `/lol-item-sets/v1/item-sets/{accountId}/sets`.
pub fn build_item_set_document(
    account_id: u64,
    build: &ChampionBuild,
    existing: Option<&Value>,
) -> Value {
    let title = format!("YumBao.gg - {}", build.champion_name);
    let map_id = build.queue.associated_map_id();
    let new_set = json!({
        "title": title,
        "type": "custom",
        "map": "any",
        "mode": "any",
        "sortrank": 0,
        "startedFrom": "blank",
        "uid": format!("yumyum-{}-{}", build.champion_id, map_id),
        "associatedChampions": [build.champion_id],
        "associatedMaps": [map_id],
        "preferredItemSlots": [],
        "blocks": [
            item_block("Starting Items", &build.starting_items, true),
            item_block("Core Items", &build.core_items, true),
            item_block("Fourth Item Options", &option_ids(&build.fourth_options), false),
            item_block("Fifth Item Options", &option_ids(&build.fifth_options), false),
            item_block("Sixth Item Options", &option_ids(&build.sixth_options), false),
        ],
    });

    let mut others = Vec::new();
    if let Some(existing_sets) = existing
        .and_then(|doc| doc.get("itemSets"))
        .and_then(Value::as_array)
    {
        for set in existing_sets {
            let set_title = set.get("title").and_then(Value::as_str).unwrap_or("");
            if set_title.contains(title.as_str()) {
                continue;
            }
            others.push(set.clone());
        }
    }
    if others.len() > 60 {
        others.truncate(60);
    }
    others.push(new_set);
    json!({
        "accountId": account_id,
        "itemSets": others,
        "timestamp": unix_millis(),
    })
}

fn option_ids(options: &[ItemOption]) -> Vec<u32> {
    options.iter().map(|option| option.item_id).collect()
}

fn item_block(title: &str, ids: &[u32], stack_duplicates: bool) -> Value {
    let mut rows: Vec<(u32, u32)> = Vec::new();
    for id in ids.iter().copied().filter(|id| *id != 0) {
        if let Some((_, count)) = rows.iter_mut().find(|(existing, _)| *existing == id) {
            if stack_duplicates {
                *count += 1;
            }
        } else {
            rows.push((id, 1));
        }
    }
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(id, count)| json!({ "id": id.to_string(), "count": count }))
        .collect();
    json!({
        "type": title,
        "hideIfSummonerSpell": "",
        "showIfSummonerSpell": "",
        "minSummonerLevel": -1,
        "maxSummonerLevel": -1,
        "items": items,
    })
}

fn unix_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

fn rune_page_body(build: &ChampionBuild) -> String {
    let mut perks = Vec::with_capacity(build.perk_ids.len() + build.stat_shards.len());
    perks.extend(build.perk_ids.iter().copied());
    perks.extend(build.stat_shards.iter().copied());
    json!({
        "name": format!("YumBao.gg - {}", build.champion_name),
        "primaryStyleId": build.primary_style_id,
        "subStyleId": build.sub_style_id,
        "selectedPerkIds": perks,
        "current": true,
    })
    .to_string()
}

fn yumyum_page_id(pages: &Value) -> Option<i64> {
    pages.as_array()?.iter().find_map(|page| {
        let name = page.get("name").and_then(Value::as_str).unwrap_or("");
        if name.contains("YumBao.gg -") || name.contains("YumYum.gg -") {
            page.get("id").and_then(value_i64)
        } else {
            None
        }
    })
}

fn first_editable_page_id(pages: &Value) -> Option<i64> {
    pages.as_array()?.iter().find_map(|page| {
        let editable = page
            .get("isEditable")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let deletable = page
            .get("isDeletable")
            .and_then(Value::as_bool)
            .unwrap_or(true);
        if editable && deletable {
            page.get("id").and_then(value_i64)
        } else {
            None
        }
    })
}

/// `None` when the queue is Ultimate Spellbook or either spell is still locked.
pub fn plan_summoner_spells(
    build: &ChampionBuild,
    summoner_level: u32,
    flash_on_f: bool,
    swap_other: bool,
) -> Option<(u32, u32)> {
    if build.queue.queue_id() == 1400 {
        return None;
    }
    let [first, second] = build.summoner_spells;
    if first == 0 || second == 0 {
        return None;
    }
    if summoner_spell_unlock_level(first) > summoner_level
        || summoner_spell_unlock_level(second) > summoner_level
    {
        return None;
    }
    Some(order_summoner_spells(
        [first, second],
        flash_on_f,
        swap_other,
    ))
}

/// One LCU websocket session. Emits [`AppRuntimeEvent::LcuDisconnected`] if it had connected.
pub async fn connect_lcu_ws(
    client: LcuClient,
    events: mpsc::Sender<AppRuntimeEvent>,
) -> Result<()> {
    let (queue_tx, queue_rx) = watch::channel(QueueType::Other(0));
    let result = connect_lcu_ws_with_queue(client, events, queue_tx).await;
    drop(queue_rx);
    result
}

pub(crate) async fn connect_lcu_ws_with_queue(
    client: LcuClient,
    events: mpsc::Sender<AppRuntimeEvent>,
    queue_tx: watch::Sender<QueueType>,
) -> Result<()> {
    match run_lcu_session(client, &events, &queue_tx).await {
        SessionExit::Announced(result) => {
            let _ = events.send(AppRuntimeEvent::LcuDisconnected).await;
            result
        }
        SessionExit::Silent(result) => result,
    }
}

enum SessionExit {
    Announced(Result<()>),
    Silent(Result<()>),
}

async fn run_lcu_session(
    client: LcuClient,
    events: &mpsc::Sender<AppRuntimeEvent>,
    queue_tx: &watch::Sender<QueueType>,
) -> SessionExit {
    let mut socket = match open_lcu_socket(&client).await {
        Ok(socket) => socket,
        Err(err) => return SessionExit::Silent(Err(err)),
    };
    if let Err(err) = subscribe(&mut socket).await {
        return SessionExit::Silent(Err(err));
    }
    let summoner = match wait_current_summoner(&client).await {
        Ok(summoner) => summoner,
        Err(err) => return SessionExit::Silent(Err(err)),
    };
    if let Err(err) = emit(events, AppRuntimeEvent::LcuConnected(summoner)).await {
        return SessionExit::Announced(Err(err));
    }
    tracing::info!(port = client.port(), "LCU connected");
    let mut state = WsState::default();
    if let Err(err) = state.bootstrap(&client, events, queue_tx).await {
        return SessionExit::Announced(Err(err));
    }
    loop {
        match socket.next().await {
            Some(Ok(message)) => {
                if let Some(text) = message_text(&message) {
                    let text = text.to_string();
                    if let Err(err) = state.handle_text(&client, events, queue_tx, &text).await {
                        return SessionExit::Announced(Err(err));
                    }
                }
                if matches!(message, Message::Close(_)) {
                    return SessionExit::Announced(Ok(()));
                }
            }
            Some(Err(err)) => return SessionExit::Announced(Err(err.into())),
            None => return SessionExit::Announced(Ok(())),
        }
    }
}

async fn wait_current_summoner(client: &LcuClient) -> Result<LocalSummoner> {
    let mut last_err = None;
    for attempt in 1..=15 {
        match client.fetch_local_summoner().await {
            Ok(summoner) => return Ok(summoner),
            Err(err) => {
                tracing::debug!("current summoner not ready (attempt {attempt}): {err:#}");
                last_err = Some(err);
                if attempt < 15 {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                }
            }
        }
    }
    match last_err {
        Some(err) => Err(err.context("LCU did not return the current summoner")),
        None => anyhow::bail!("LCU did not return the current summoner"),
    }
}

async fn open_lcu_socket(client: &LcuClient) -> Result<LcuSocket> {
    let tls = localhost_tls_config()?;
    let url = format!("wss://127.0.0.1:{}/", client.port());
    let mut request = url
        .into_client_request()
        .map_err(|err| anyhow!("invalid LCU websocket url: {err}"))?;
    let header = HeaderValue::from_str(&client.creds.basic_auth_header())
        .context("LCU authorization header")?;
    request.headers_mut().insert(AUTHORIZATION, header);
    let (socket, _response) =
        connect_async_tls_with_config(request, None, true, Some(Connector::Rustls(tls)))
            .await
            .context("connect LCU websocket")?;
    Ok(socket)
}

async fn subscribe(socket: &mut LcuSocket) -> Result<()> {
    let payload = json!([5, "OnJsonApiEvent"]).to_string();
    socket
        .send(Message::Text(payload.into()))
        .await
        .context("subscribe to LCU OnJsonApiEvent")?;
    Ok(())
}

fn message_text(message: &Message) -> Option<&str> {
    match message {
        Message::Text(text) => Some(std::ops::Deref::deref(text)),
        Message::Binary(bytes) => std::str::from_utf8(bytes.as_ref()).ok(),
        _ => None,
    }
}

fn localhost_tls_config() -> Result<Arc<ClientConfig>> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(Arc::clone(config));
    }
    let built = build_localhost_tls_config()?;
    Ok(Arc::clone(CONFIG.get_or_init(|| built)))
}

fn build_localhost_tls_config() -> Result<Arc<ClientConfig>> {
    // ring's bundled provider is deprecated because it has no post-quantum key exchange.
    // The League Client socket is loopback-only and does not rely on that.
    #[expect(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|err| anyhow!("tls protocol versions: {err}"))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(LocalhostVerifier))
        .with_no_client_auth();
    Ok(Arc::new(config))
}

#[derive(Debug)]
struct LocalhostVerifier;

impl ServerCertVerifier for LocalhostVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        if is_loopback(server_name) {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::InvalidCertificate(
                rustls::CertificateError::ApplicationVerificationFailure,
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Ok(HandshakeSignatureValid::assertion())
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::RSA_PKCS1_SHA1,
            SignatureScheme::ECDSA_SHA1_Legacy,
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
            SignatureScheme::ECDSA_NISTP521_SHA512,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::ED25519,
            SignatureScheme::ED448,
        ]
    }
}

fn is_loopback(server_name: &ServerName<'_>) -> bool {
    server_name.to_str().as_ref() == "127.0.0.1"
}

#[derive(Default)]
struct WsState {
    flow: FlowTracker,
    champ_select: ChampSelectTrack,
    lp_gate: LpPollGate,
}

/// Last gameflow pair published on the runtime channel.
///
/// Unpublished is not `QueueType`'s `Default` (ranked solo). The client starts
/// with no queue id: `QueueType::Other(0)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum FlowTracker {
    #[default]
    Unpublished,
    Published {
        phase: GameflowPhase,
        queue: QueueType,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FlowTransition {
    flow_changed: bool,
    queue_changed: bool,
    emit: bool,
}

impl FlowTracker {
    fn phase(&self) -> GameflowPhase {
        match self {
            Self::Unpublished => GameflowPhase::None,
            Self::Published { phase, .. } => *phase,
        }
    }

    fn queue(&self) -> QueueType {
        match self {
            Self::Unpublished => QueueType::Other(0),
            Self::Published { queue, .. } => *queue,
        }
    }

    fn update(&mut self, phase: GameflowPhase, queue: QueueType) -> FlowTransition {
        let (flow_changed, queue_changed) = match *self {
            Self::Unpublished => (true, true),
            Self::Published {
                phase: published_phase,
                queue: published_queue,
            } => (
                published_phase != phase || published_queue != queue,
                published_queue != queue,
            ),
        };
        if flow_changed {
            *self = Self::Published { phase, queue };
        }
        FlowTransition {
            flow_changed,
            queue_changed,
            emit: flow_changed,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ChampSig {
    local_champion_id: Option<u32>,
    local_role: Role,
    opponent_champion_id: Option<u32>,
    ally_champions: Vec<u32>,
    enemy_champions: Vec<u32>,
    queue: QueueType,
    local_cell: Option<i64>,
    ally_bans: Vec<u32>,
    enemy_bans: Vec<u32>,
    bench: Vec<u32>,
    seats: Vec<(i64, u32, u32, bool, bool)>,
    local_action: Option<(i64, u8, u32, ChampSelectActionPhase)>,
}

impl ChampSig {
    fn from_state(state: &ChampSelectState) -> Self {
        let mut seats = Vec::new();
        for seat in state.allies.iter().chain(state.enemies.iter()) {
            seats.push((
                seat.cell_id,
                seat.champion_id,
                seat.pick_intent,
                seat.locked,
                seat.is_local,
            ));
        }
        Self {
            local_champion_id: state.local_champion_id,
            local_role: state.local_role,
            opponent_champion_id: state.opponent_champion_id,
            ally_champions: state.ally_champions.clone(),
            enemy_champions: state.enemy_champions.clone(),
            queue: state.queue,
            local_cell: state.local_cell,
            ally_bans: state.ally_bans.clone(),
            enemy_bans: state.enemy_bans.clone(),
            bench: state.bench.clone(),
            seats,
            local_action: state.local_action.as_ref().map(|action| {
                let kind = match action.kind {
                    ChampSelectActionKind::Pick => 0,
                    ChampSelectActionKind::Ban => 1,
                };
                (action.id, kind, action.champion_id, action.phase)
            }),
        }
    }
}

/// Champ select is either off, or on with an optional last emitted signature.
/// A cached `ChampSig` cannot exist while the track is inactive.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum ChampSelectTrack {
    #[default]
    Inactive,
    Active {
        last_sig: Option<Box<ChampSig>>,
    },
}

impl ChampSelectTrack {
    /// Enters champ select. Returns whether this call left the inactive state.
    /// An existing signature is kept when the track is already active.
    fn enter(&mut self) -> bool {
        match self {
            Self::Inactive => {
                *self = Self::Active { last_sig: None };
                true
            }
            Self::Active { .. } => false,
        }
    }

    fn leave(&mut self) {
        *self = Self::Inactive;
    }

    fn is_active(&self) -> bool {
        matches!(self, Self::Active { .. })
    }

    fn matches_sig(&self, sig: &ChampSig) -> bool {
        match self {
            Self::Inactive => false,
            Self::Active { last_sig } => last_sig.as_deref() == Some(sig),
        }
    }

    fn record_emitted(&mut self, sig: ChampSig) {
        *self = Self::Active {
            last_sig: Some(Box::new(sig)),
        };
    }
}

/// One in-flight ranked LP poll. The flag clears when the guard drops, including
/// panic and task cancellation.
#[derive(Debug)]
struct LpPollGate {
    pending: Arc<AtomicBool>,
}

impl Default for LpPollGate {
    fn default() -> Self {
        Self {
            pending: Arc::new(AtomicBool::new(false)),
        }
    }
}

impl LpPollGate {
    fn try_acquire(&self) -> Option<LpPollGuard> {
        self.pending
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| LpPollGuard {
                flag: Arc::clone(&self.pending),
            })
    }
}

struct LpPollGuard {
    flag: Arc<AtomicBool>,
}

impl Drop for LpPollGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

impl WsState {
    async fn bootstrap(
        &mut self,
        client: &LcuClient,
        events: &mpsc::Sender<AppRuntimeEvent>,
        queue_tx: &watch::Sender<QueueType>,
    ) -> Result<()> {
        let mut phase = self.flow.phase();
        let mut queue = self.flow.queue();
        let mut known = false;
        if let Ok(next) = client.fetch_gameflow_phase().await {
            phase = next;
            known = true;
        }
        if let Ok(next) = client.fetch_gameflow_queue().await {
            queue = next;
            known = true;
        }
        if known {
            let transition = self.flow.update(phase, queue);
            self.publish_flow(events, queue_tx, transition).await?;
        }
        if self.flow.phase() == GameflowPhase::ChampSelect {
            self.champ_select.enter();
            self.refresh_champ_select(client, events).await?;
        }
        Ok(())
    }

    async fn handle_text(
        &mut self,
        client: &LcuClient,
        events: &mpsc::Sender<AppRuntimeEvent>,
        queue_tx: &watch::Sender<QueueType>,
        text: &str,
    ) -> Result<()> {
        match classify_lcu_message(text) {
            WsInterest::Ignore => Ok(()),
            WsInterest::Phase(phase) => {
                let queue = self.flow.queue();
                self.after_flow_change(client, events, queue_tx, phase, queue)
                    .await
            }
            WsInterest::Session(data) => {
                let mut phase = self.flow.phase();
                let mut queue = self.flow.queue();
                if let Some(next) = phase_from_session(&data) {
                    phase = next;
                }
                if let Some(next) = queue_from_session(&data) {
                    queue = next;
                }
                self.after_flow_change(client, events, queue_tx, phase, queue)
                    .await
            }
            WsInterest::ChampSelect(data) => self.ingest_champ_payload(client, events, &data).await,
            WsInterest::EndOfGame(data) => {
                self.publish_end_of_game(client, events, Some(&data)).await
            }
        }
    }

    async fn after_flow_change(
        &mut self,
        client: &LcuClient,
        events: &mpsc::Sender<AppRuntimeEvent>,
        queue_tx: &watch::Sender<QueueType>,
        phase: GameflowPhase,
        queue: QueueType,
    ) -> Result<()> {
        let transition = self.flow.update(phase, queue);
        self.publish_flow(events, queue_tx, transition).await?;
        if self.flow.phase() == GameflowPhase::ChampSelect
            && (!self.champ_select.is_active() || transition.queue_changed)
        {
            self.champ_select.enter();
            self.refresh_champ_select(client, events).await?;
        } else if self.flow.phase() != GameflowPhase::ChampSelect {
            self.champ_select.leave();
        }
        if self.flow.phase() == GameflowPhase::EndOfGame {
            self.publish_end_of_game(client, events, None).await?;
        }
        Ok(())
    }

    async fn publish_flow(
        &self,
        events: &mpsc::Sender<AppRuntimeEvent>,
        queue_tx: &watch::Sender<QueueType>,
        transition: FlowTransition,
    ) -> Result<()> {
        if !transition.emit || !transition.flow_changed {
            return Ok(());
        }
        let phase = self.flow.phase();
        let queue = self.flow.queue();
        let _ = queue_tx.send(queue);
        emit(
            events,
            AppRuntimeEvent::GameflowChanged {
                phase,
                queue,
                game_id: GameId::from_queue_id(queue.queue_id()),
            },
        )
        .await
    }

    async fn refresh_champ_select(
        &mut self,
        client: &LcuClient,
        events: &mpsc::Sender<AppRuntimeEvent>,
    ) -> Result<()> {
        match client.fetch_champ_select().await {
            Ok(Some(mut state)) => {
                if matches!(state.queue, QueueType::Other(0))
                    && !matches!(self.flow.queue(), QueueType::Other(0))
                {
                    state.queue = self.flow.queue();
                }
                self.emit_champ(events, state).await
            }
            Ok(None) => Ok(()),
            Err(err) => {
                tracing::debug!("champ-select refresh failed: {err:#}");
                Ok(())
            }
        }
    }

    async fn ingest_champ_payload(
        &mut self,
        client: &LcuClient,
        events: &mpsc::Sender<AppRuntimeEvent>,
        payload: &Value,
    ) -> Result<()> {
        let Some(partial) = assemble_champ_select(payload, self.flow.queue(), &[]) else {
            return Ok(());
        };
        let signature = ChampSig::from_state(&partial);
        if self.champ_select.matches_sig(&signature) {
            return Ok(());
        }
        let state = match client
            .champ_state_from_session(payload, self.flow.queue())
            .await
        {
            Ok(Some(state)) => state,
            Ok(None) => partial,
            Err(err) => {
                tracing::debug!("champ-select summoner names failed: {err:#}");
                partial
            }
        };
        self.emit_champ(events, state).await
    }

    async fn emit_champ(
        &mut self,
        events: &mpsc::Sender<AppRuntimeEvent>,
        state: ChampSelectState,
    ) -> Result<()> {
        let signature = ChampSig::from_state(&state);
        if self.champ_select.matches_sig(&signature) {
            return Ok(());
        }
        self.champ_select.record_emitted(signature);
        emit(events, AppRuntimeEvent::ChampSelectUpdated(state)).await
    }

    async fn publish_end_of_game(
        &self,
        client: &LcuClient,
        events: &mpsc::Sender<AppRuntimeEvent>,
        payload: Option<&Value>,
    ) -> Result<()> {
        self.spawn_lp_fetch(client, events);
        if let Some(summary) = payload.and_then(parse_eog_stats_block) {
            return emit(events, AppRuntimeEvent::PostGameReady(summary)).await;
        }
        match client.fetch_eog_stats_block().await {
            Ok(Some(summary)) => emit(events, AppRuntimeEvent::PostGameReady(summary)).await,
            Ok(None) => Ok(()),
            Err(err) => {
                tracing::debug!("end-of-game stats unavailable: {err:#}");
                Ok(())
            }
        }
    }

    fn spawn_lp_fetch(&self, client: &LcuClient, events: &mpsc::Sender<AppRuntimeEvent>) {
        let Some(guard) = self.lp_gate.try_acquire() else {
            return;
        };
        let client = client.clone();
        let events = events.clone();
        tokio::spawn(async move {
            for attempt in 0..5 {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                match client.fetch_lp_change_notification().await {
                    Ok(Some(delta)) => {
                        let _ = events
                            .send(AppRuntimeEvent::RankedLpNotification { delta })
                            .await;
                        break;
                    }
                    Ok(None) => {}
                    Err(err) => tracing::debug!("lp notification unavailable: {err:#}"),
                }
            }
            drop(guard);
        });
    }
}

#[derive(Debug)]
enum WsInterest {
    Phase(GameflowPhase),
    Session(Value),
    ChampSelect(Value),
    EndOfGame(Value),
    Ignore,
}

fn classify_lcu_message(text: &str) -> WsInterest {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return WsInterest::Ignore;
    };
    let event = if let Some(items) = value.as_array() {
        items.get(2).cloned().unwrap_or(Value::Null)
    } else {
        value
    };
    if !event.is_object() {
        return WsInterest::Ignore;
    }
    let uri = event.get("uri").and_then(Value::as_str).unwrap_or("");
    let uri = uri.split('?').next().unwrap_or(uri);
    let data = event.get("data").cloned().unwrap_or(Value::Null);
    match uri {
        "/lol-gameflow/v1/gameflow-phase" => data
            .as_str()
            .map(|phase| WsInterest::Phase(GameflowPhase::from_lcu_str(phase)))
            .unwrap_or(WsInterest::Ignore),
        "/lol-gameflow/v1/session" => {
            if data.is_object() {
                WsInterest::Session(data)
            } else {
                WsInterest::Ignore
            }
        }
        "/lol-champ-select/v1/session" => {
            if data.is_object() {
                WsInterest::ChampSelect(data)
            } else {
                WsInterest::Ignore
            }
        }
        "/lol-end-of-game/v1/eog-stats-block" => WsInterest::EndOfGame(data),
        _ => WsInterest::Ignore,
    }
}

async fn emit(events: &mpsc::Sender<AppRuntimeEvent>, event: AppRuntimeEvent) -> Result<()> {
    events
        .send(event)
        .await
        .map_err(|_| anyhow!("runtime event listener dropped"))
}

fn value_u32(value: &Value) -> Option<u32> {
    match value {
        Value::Number(number) => {
            if let Some(value) = number.as_u64() {
                u32::try_from(value).ok()
            } else if let Some(value) = number.as_i64() {
                u32::try_from(value).ok()
            } else {
                number.as_f64().map(|value| value.max(0.0) as u32)
            }
        }
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn value_u64(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number
            .as_u64()
            .or_else(|| number.as_i64().and_then(|value| u64::try_from(value).ok())),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn value_i64(value: &Value) -> Option<i64> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().and_then(|value| i64::try_from(value).ok()))
            .or_else(|| number.as_f64().map(|value| value as i64)),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn value_f64(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

fn value_bool(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(flag) => Some(*flag),
        Value::Number(number) => number
            .as_i64()
            .map(|value| value != 0)
            .or_else(|| number.as_f64().map(|value| value != 0.0)),
        Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "win" | "1" => Some(true),
            "false" | "fail" | "loss" | "0" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

fn value_i32(value: &Value) -> Option<i32> {
    match value {
        Value::Number(number) => {
            if let Some(value) = number.as_i64() {
                i32::try_from(value).ok()
            } else {
                number.as_f64().map(|value| value as i32)
            }
        }
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
}

#[cfg(test)]
use yumyum_core::BuildDamageStyle;

#[cfg(test)]
fn sample_build(queue: QueueType, spells: [u32; 2]) -> ChampionBuild {
    ChampionBuild {
        champion_id: 222,
        champion_name: "Jinx".into(),
        role: Role::Adc,
        queue,
        opponent_champion_id: None,
        style: BuildDamageStyle::Recommended,
        label: "Recommended".into(),
        patch: "15_24".into(),
        wins: 10,
        matches: 20,
        primary_style_id: 8000,
        sub_style_id: 8200,
        perk_ids: vec![8008, 9111, 9104, 8014, 8234, 8236],
        stat_shards: vec![5005, 5008, 5011],
        summoner_spells: spells,
        skill_order: "QWE".into(),
        skill_priority: "QWE".into(),
        starting_items: vec![2003, 2003, 1055],
        core_items: vec![3006, 3031],
        fourth_options: vec![ItemOption {
            item_id: 3036,
            wins: 1,
            matches: 2,
        }],
        fifth_options: vec![ItemOption {
            item_id: 3033,
            wins: 1,
            matches: 2,
        }],
        sixth_options: vec![ItemOption {
            item_id: 3072,
            wins: 1,
            matches: 2,
        }],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    struct TempTree(PathBuf);

    impl TempTree {
        fn new(label: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "yumyum-riot-{label}-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|elapsed| elapsed.as_nanos())
                    .unwrap_or(0)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempTree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn write_text(path: &Path, text: &str) {
        write_bytes(path, text.as_bytes());
    }

    fn write_bytes(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(path, bytes).unwrap();
    }

    fn set_age(path: &Path, ago: Duration) {
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - ago).unwrap();
    }

    #[test]
    fn parses_lockfile_and_basic_auth() {
        let creds = parse_lockfile("LeagueClient:42:5455:ab:cd:https\n").unwrap();
        assert_eq!(creds.port, 5455);
        assert_eq!(creds.token, "ab:cd");
        let header = creds.basic_auth_header();
        let encoded = header.strip_prefix("Basic ").unwrap();
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        assert_eq!(decoded, b"riot:ab:cd");
        assert!(parse_lockfile("nope").is_none());
        assert!(parse_lockfile("LeagueClient:1:0:tok:https").is_none());
    }

    #[test]
    fn log_parser_keeps_the_latest_port_and_token() {
        let text = r#"
            --app-port=1111 --remoting-auth-token=old-token
            later --app-port=2222 --remoting-auth-token="latest_token"
        "#;
        let creds = parse_ux_log_credentials(text).unwrap();
        assert_eq!(creds.port, 2222);
        assert_eq!(creds.token, "latest_token");
    }

    #[test]
    fn install_manifest_finds_the_league_root_only() {
        let raw = r#"{
            "associated_client": {
                "D:\\Games\\League of Legends\\LeagueClient.exe": "C:\\Riot Games\\Riot Client\\RiotClientServices.exe",
                "D:\\Games\\League of Legends\\Game\\League of Legends.exe": "ignored",
                "C:\\Riot Games\\VALORANT\\live\\VALORANT.exe": "x"
            }
        }"#;
        let roots = league_install_roots_from_json(raw);
        assert_eq!(roots.len(), 1);
        assert!(roots[0].ends_with("League of Legends"));
        assert!(league_install_roots_from_json("{}").is_empty());
    }

    #[test]
    fn window_mode_reads_game_cfg_and_falls_back_across_roots() {
        let _ = discover_league_install_roots();

        assert!(read_league_window_mode_from_roots(&[]).is_none());

        let missing = TempTree::new("wm-missing");
        assert!(read_league_window_mode_from_roots(&[missing.path().to_path_buf()]).is_none());

        let directory = TempTree::new("wm-dir");
        std::fs::create_dir_all(directory.path().join("Config").join("game.cfg")).unwrap();
        assert!(read_league_window_mode_from_roots(&[directory.path().to_path_buf()]).is_none());

        let garbage = TempTree::new("wm-garbage");
        write_text(
            &garbage.path().join("Config").join("game.cfg"),
            "[General]\nWindowMode=nope\n",
        );
        assert!(read_league_window_mode_from_roots(&[garbage.path().to_path_buf()]).is_none());

        let invalid_utf8 = TempTree::new("wm-utf8");
        let mut bytes = b"[General]\nWindowMode=0\n".to_vec();
        bytes.push(0xFF);
        write_bytes(&invalid_utf8.path().join("Config").join("game.cfg"), &bytes);
        assert!(read_league_window_mode_from_roots(&[invalid_utf8.path().to_path_buf()]).is_none());

        let fullscreen = TempTree::new("wm-full");
        write_text(
            &fullscreen.path().join("Config").join("game.cfg"),
            "[General]\r\nWindowMode=0\r\n",
        );
        assert_eq!(
            read_league_window_mode_from_roots(&[fullscreen.path().to_path_buf()]),
            Some(LeagueWindowMode::Fullscreen)
        );

        let windowed = TempTree::new("wm-win");
        write_text(
            &windowed.path().join("Config").join("game.cfg"),
            "[General]\nWindowMode=1\n",
        );
        assert_eq!(
            read_league_window_mode_from_roots(&[windowed.path().to_path_buf()]),
            Some(LeagueWindowMode::Windowed)
        );

        let borderless = TempTree::new("wm-border");
        write_text(
            &borderless.path().join("Config").join("game.cfg"),
            "[General]\nWindowMode=2\n",
        );
        assert_eq!(
            read_league_window_mode_from_roots(&[borderless.path().to_path_buf()]),
            Some(LeagueWindowMode::Borderless)
        );

        assert_eq!(
            read_league_window_mode_from_roots(&[
                missing.path().to_path_buf(),
                directory.path().to_path_buf(),
                garbage.path().to_path_buf(),
                invalid_utf8.path().to_path_buf(),
                borderless.path().to_path_buf(),
                fullscreen.path().to_path_buf(),
            ]),
            Some(LeagueWindowMode::Borderless)
        );
    }

    #[test]
    fn install_roots_include_lockfile_parents_and_manifest() {
        let tree = TempTree::new("roots");
        let league = tree.path().join("League of Legends");
        let lock = league.join("lockfile");
        write_text(&lock, "unused");
        let custom = tree.path().join("Custom League of Legends");
        let exe = custom.join("LeagueClient.exe");
        let manifest = tree.path().join("RiotClientInstalls.json");
        let body = json!({
            "associated_client": {
                exe.to_string_lossy().to_string(): "C:/Riot Games/Riot Client/RiotClientServices.exe"
            }
        });
        write_text(&manifest, &serde_json::to_string(&body).unwrap());
        let roots = install_roots_from_paths(&DiscoveryPaths {
            lockfiles: vec![lock],
            install_manifests: vec![manifest, tree.path().join("missing.json")],
        });
        assert!(roots.iter().any(|root| root.ends_with("League of Legends")));
        assert!(
            roots
                .iter()
                .any(|root| root.ends_with("Custom League of Legends"))
        );
    }

    #[test]
    fn discovery_prefers_lockfile_then_manifest_then_newest_log() {
        let tree = TempTree::new("lock");
        let root = tree.path().join("League");
        let lock = root.join("lockfile");
        write_text(&lock, "LeagueClient:1:5455:from-lock:https\n");
        let log = root
            .join("Logs")
            .join("LeagueClient Logs")
            .join("2026_LeagueClientUx.log");
        write_text(&log, "--app-port=9999 --remoting-auth-token=from-log\n");
        set_age(&log, Duration::from_secs(1));
        let found = discover_with_paths(&DiscoveryPaths {
            lockfiles: vec![lock],
            install_manifests: vec![],
        })
        .unwrap();
        assert_eq!(found.port, 5455);
        assert_eq!(found.token, "from-lock");

        let custom = TempTree::new("manifest");
        let install = custom.path().join("Custom League of Legends");
        write_text(
            &install.join("lockfile"),
            "LeagueClient:1:4242:from-manifest:https\n",
        );
        let exe = install.join("LeagueClient.exe");
        let manifest = custom.path().join("RiotClientInstalls.json");
        let body = json!({
            "associated_client": {
                exe.to_string_lossy().to_string(): "C:/Riot Games/Riot Client/RiotClientServices.exe",
                "C:/Riot Games/VALORANT/live/VALORANT.exe": "x"
            }
        });
        write_text(&manifest, &serde_json::to_string(&body).unwrap());
        let found = discover_with_paths(&DiscoveryPaths {
            lockfiles: vec![custom.path().join("missing").join("lockfile")],
            install_manifests: vec![manifest],
        })
        .unwrap();
        assert_eq!(found.port, 4242);
        assert_eq!(found.token, "from-manifest");

        let logs = TempTree::new("logs");
        let install = logs.path().join("League of Legends");
        let dir = install.join("Logs").join("LeagueClient Logs");
        let older = dir.join("2020_LeagueClientUx.log");
        let newer = dir.join("2026_LeagueClientUx.log");
        let decoy = dir.join("notes.log");
        write_text(&older, "--app-port=1111 --remoting-auth-token=old\n");
        write_text(&newer, "--app-port=2222 --remoting-auth-token=new\n");
        write_text(&decoy, "--app-port=3333 --remoting-auth-token=decoy\n");
        set_age(&older, Duration::from_secs(120));
        set_age(&newer, Duration::from_secs(30));
        set_age(&decoy, Duration::from_secs(1));
        let found = discover_with_paths(&DiscoveryPaths {
            lockfiles: vec![install.join("lockfile")],
            install_manifests: vec![],
        })
        .unwrap();
        assert_eq!(found.port, 2222);
        assert_eq!(found.token, "new");
    }

    #[test]
    fn parses_phase_queue_summoner_and_lp() {
        assert_eq!(
            parse_gameflow_phase_body(r#""ChampSelect""#),
            GameflowPhase::ChampSelect
        );
        assert_eq!(
            parse_gameflow_phase_body("InProgress"),
            GameflowPhase::InProgress
        );
        assert_eq!(parse_gameflow_phase_body("nope"), GameflowPhase::None);

        let session = json!({
            "phase": "InProgress",
            "gameData": {"queue": {"id": 1100}}
        });
        let queue = queue_from_session(&session).unwrap();
        assert_eq!(queue, QueueType::TftRanked);
        assert_eq!(
            phase_from_session(&session),
            Some(GameflowPhase::InProgress)
        );
        assert_eq!(GameId::from_queue_id(queue.queue_id()), GameId::Tft);
        assert_eq!(GameId::from_queue_id(420), GameId::Lol);

        let summoner = parse_local_summoner(
            r#"{"accountId":10,"summonerId":20,"summonerLevel":42,"gameName":"Yum","tagLine":"GG"}"#,
            r#"{"locale":"en_GB","region":"EUW","webRegion":"euw"}"#,
        )
        .unwrap();
        assert_eq!(summoner.account_id, 10);
        assert_eq!(summoner.summoner_id, 20);
        assert_eq!(summoner.summoner_level, 42);
        assert_eq!(summoner.riot_id.game_name, "Yum");
        assert_eq!(summoner.riot_id.tag_line, "GG");
        assert_eq!(summoner.riot_id.region, Region::Euw1);

        assert_eq!(
            parse_lp_notification(r#"{"leaguePointsDelta":18}"#),
            Some(18)
        );
        assert_eq!(
            parse_lp_notification(r#"{"leaguePointsDelta":-15}"#),
            Some(-15)
        );
        assert_eq!(parse_lp_notification("{}"), None);
    }

    #[test]
    fn assembles_champ_select_teams_roles_and_hovered_picks() {
        let session = json!({
            "localPlayerCellId": 1,
            "myTeam": [
                {"cellId": 0, "championId": 103, "summonerId": 10, "assignedPosition": "top"},
                {"cellId": 1, "championId": 222, "summonerId": 11, "assignedPosition": "bottom"}
            ],
            "theirTeam": [
                {"cellId": 5, "championId": 238, "summonerId": 0, "assignedPosition": "top"},
                {"cellId": 6, "championId": 51, "summonerId": 0, "assignedPosition": "bottom"}
            ]
        });
        let names = [
            NamedSummoner {
                id: 10,
                name: "Top#EUW".into(),
            },
            NamedSummoner {
                id: 11,
                name: "Jinx#EUW".into(),
            },
        ];
        let state = assemble_champ_select(&session, QueueType::RankedSolo, &names).unwrap();
        assert_eq!(state.local_champion_id, Some(222));
        assert_eq!(state.local_role, Role::Adc);
        assert_eq!(state.opponent_champion_id, Some(51));
        assert_eq!(state.ally_champions, vec![103, 222]);
        assert_eq!(state.enemy_champions, vec![238, 51]);
        assert_eq!(state.ally_names, vec!["Top#EUW", "Jinx#EUW"]);

        let hovered = json!({
            "localPlayerCellId": 0,
            "myTeam": [{"cellId": 0, "championId": 0, "summonerId": 9, "assignedPosition": "middle"}],
            "theirTeam": [{"cellId": 5, "championId": 0, "summonerId": 0, "assignedPosition": "middle"}],
            "actions": [[
                {"actorCellId": 0, "championId": 103, "type": "pick", "completed": true},
                {"actorCellId": 5, "championId": 238, "type": "pick", "completed": true}
            ]]
        });
        let state = assemble_champ_select(
            &hovered,
            QueueType::RankedSolo,
            &[NamedSummoner {
                id: 9,
                name: "Mid#EUW".into(),
            }],
        )
        .unwrap();
        assert_eq!(state.local_champion_id, Some(103));
        assert_eq!(state.local_role, Role::Mid);
        assert_eq!(state.opponent_champion_id, Some(238));
        assert_eq!(state.ally_names, vec!["Mid#EUW"]);
        assert!(!state.allies[0].locked);
        assert_eq!(state.allies[0].pick_intent, 103);
        assert_eq!(state.local_cell, Some(0));
    }

    #[test]
    fn assembles_bans_hover_lock_bench_and_timer() {
        let session = json!({
            "localPlayerCellId": 1,
            "timer": {
                "phase": "BAN_PICK",
                "adjustedTimeLeftInPhase": 18000,
                "totalTimeInPhase": 30000,
                "internalNowInEpochMs": 1_700_000_000_000u64
            },
            "bans": {
                "myTeamBans": [17, 0, 0, 0, 0],
                "theirTeamBans": [35, 0]
            },
            "benchChampions": [{"championId": 99}, 63, {"championId": 0}],
            "myTeam": [
                {"cellId": 0, "championId": 103, "championPickIntent": 0, "assignedPosition": "top"},
                {"cellId": 1, "championId": 0, "championPickIntent": 222, "assignedPosition": "bottom"}
            ],
            "theirTeam": [
                {"cellId": 5, "championId": 0, "assignedPosition": "bottom"}
            ],
            "actions": [
                [
                    {"id": 10, "actorCellId": 0, "championId": 17, "type": "ban", "completed": true, "isInProgress": false, "isAllyAction": true},
                    {"id": 11, "actorCellId": 5, "championId": 35, "type": "ban", "completed": true, "isInProgress": false, "isAllyAction": false}
                ],
                [
                    {"id": 20, "actorCellId": 1, "championId": 222, "type": "pick", "completed": false, "isInProgress": true},
                    {"id": 21, "actorCellId": 5, "championId": 51, "type": "pick", "completed": false, "isInProgress": true}
                ]
            ]
        });
        let state = assemble_champ_select(&session, QueueType::RankedSolo, &[]).unwrap();
        assert_eq!(state.local_cell, Some(1));
        assert_eq!(state.local_champion_id, Some(222));
        assert_eq!(state.local_role, Role::Adc);
        assert!(!state.allies[1].locked);
        assert_eq!(state.allies[1].pick_intent, 222);
        assert!(state.allies[1].is_local);
        assert!(state.allies[0].locked);
        assert_eq!(state.allies[0].champion_id, 103);
        assert_eq!(state.ally_bans[0], 17);
        assert_eq!(state.enemy_bans[0], 35);
        assert!(state.ally_bans.len() >= 5);
        assert_eq!(state.bench, vec![99, 63]);
        let action = state.local_action.clone().unwrap();
        assert_eq!(action.id, 20);
        assert_eq!(action.kind, ChampSelectActionKind::Pick);
        assert!(action.is_in_progress());
        assert!(!action.is_completed());
        assert_eq!(state.timer.as_ref().unwrap().phase, "BAN_PICK");
        assert_eq!(state.timer.as_ref().unwrap().adjusted_time_left_ms, 18000);
        assert_eq!(state.enemies[0].pick_intent, 51);

        let mut banned = state.clone();
        let before = super::ChampSig::from_state(&state);
        banned.ally_bans.push(1);
        assert_ne!(before, super::ChampSig::from_state(&banned));
        banned.ally_bans.pop();
        banned.local_action.as_mut().unwrap().champion_id = 51;
        assert_ne!(before, super::ChampSig::from_state(&banned));
    }

    #[test]
    fn parses_owned_grid_and_local_mastery() {
        let grid = json!([
            {"championId": 103, "owned": true},
            {"id": 222, "freeToPlay": true},
            {"championId": 238, "owned": false, "rented": false, "freeToPlay": false, "freeToPlayForQueue": false},
            {"championId": 412, "freeToPlayForQueue": true},
            {"championId": 0, "owned": true}
        ]);
        assert_eq!(parse_owned_champion_ids(&grid), vec![103, 222, 412]);
        let mastery = json!([
            {"championId": 103, "championLevel": 7, "championPoints": 250000},
            {"championId": 0, "championLevel": 1, "championPoints": 10},
            {"championId": 222, "championLevel": 5, "championPoints": 80000}
        ]);
        let rows = parse_local_mastery(&mastery);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].level, 7);
        assert_eq!(rows[0].points, 250000);
        assert_eq!(rows[1].champion_id, 222);
    }

    #[test]
    fn builds_item_set_payload_and_caps_other_sets() {
        let mut sets = vec![json!({"title": "YumBao.gg - Jinx", "blocks": []})];
        for index in 0..61 {
            sets.push(json!({"title": format!("Other {index}")}));
        }
        let existing = json!({"accountId": 1, "itemSets": sets, "timestamp": 0});
        let doc = build_item_set_document(
            42,
            &sample_build(QueueType::RankedSolo, [4, 7]),
            Some(&existing),
        );
        assert_eq!(doc["accountId"], 42);
        assert!(doc["timestamp"].as_u64().unwrap() > 0);
        let item_sets = doc["itemSets"].as_array().unwrap();
        assert_eq!(item_sets.len(), 61);
        let titles: Vec<&str> = item_sets
            .iter()
            .map(|set| set["title"].as_str().unwrap())
            .collect();
        assert_eq!(
            titles
                .iter()
                .filter(|title| **title == "YumBao.gg - Jinx")
                .count(),
            1
        );
        assert_eq!(titles[0], "Other 0");
        assert_eq!(titles.last().copied(), Some("YumBao.gg - Jinx"));
        assert!(!titles.contains(&"Other 60"));

        let ours = item_sets.last().unwrap();
        assert_eq!(ours["associatedChampions"], json!([222]));
        assert_eq!(ours["associatedMaps"], json!([11]));
        let blocks = ours["blocks"].as_array().unwrap();
        assert_eq!(
            blocks
                .iter()
                .map(|block| block["type"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec![
                "Starting Items",
                "Core Items",
                "Fourth Item Options",
                "Fifth Item Options",
                "Sixth Item Options",
            ]
        );
        assert_eq!(
            blocks[0]["items"],
            json!([
                {"id": "2003", "count": 2},
                {"id": "1055", "count": 1}
            ])
        );
        assert_eq!(
            blocks[1]["items"],
            json!([
                {"id": "3006", "count": 1},
                {"id": "3031", "count": 1}
            ])
        );
        assert_eq!(blocks[2]["items"], json!([{"id": "3036", "count": 1}]));

        let aram = build_item_set_document(9, &sample_build(QueueType::Aram, [4, 32]), None);
        assert_eq!(aram["itemSets"][0]["associatedMaps"], json!([12]));
        let blitz = build_item_set_document(9, &sample_build(QueueType::NexusBlitz, [4, 32]), None);
        assert_eq!(blitz["itemSets"][0]["associatedMaps"], json!([21]));
    }

    #[test]
    fn orders_spells_and_skips_locked_or_spellbook() {
        assert_eq!(order_summoner_spells([4, 21], true, false), (21, 4));
        assert_eq!(order_summoner_spells([32, 7], false, true), (7, 32));

        let mut build = sample_build(QueueType::RankedSolo, [14, 4]);
        assert_eq!(plan_summoner_spells(&build, 30, true, false), Some((14, 4)));
        assert_eq!(
            plan_summoner_spells(&build, 30, false, false),
            Some((4, 14))
        );
        build.summoner_spells = [11, 14];
        assert_eq!(
            plan_summoner_spells(&build, 30, false, true),
            Some((14, 11))
        );
        assert_eq!(plan_summoner_spells(&build, 8, false, false), None);
        build.summoner_spells = [4, 7];
        assert_eq!(plan_summoner_spells(&build, 6, true, false), None);
        assert_eq!(plan_summoner_spells(&build, 7, true, false), Some((7, 4)));
        build.queue = QueueType::UltimateSpellbook;
        assert_eq!(plan_summoner_spells(&build, 30, true, false), None);
    }

    #[test]
    fn selects_rune_pages_and_classifies_websocket_events() {
        let pages = json!([
            {"id": 1, "name": "Default", "isEditable": false, "isDeletable": false},
            {"id": 2, "name": "YumYum.gg - Jinx", "isEditable": true, "isDeletable": true},
            {"id": 3, "name": "Mine", "isEditable": true, "isDeletable": true}
        ]);
        assert_eq!(yumyum_page_id(&pages), Some(2));
        let bao_pages = json!([
            {"id": 1, "name": "Default", "isEditable": false, "isDeletable": false},
            {"id": 6, "name": "YumBao.gg - Jinx", "isEditable": true, "isDeletable": true},
            {"id": 3, "name": "Mine", "isEditable": true, "isDeletable": true}
        ]);
        assert_eq!(yumyum_page_id(&bao_pages), Some(6));
        assert_eq!(first_editable_page_id(&pages), Some(2));
        let pages = json!([
            {"id": 1, "name": "Default", "isEditable": false},
            {"id": 4, "name": "Custom", "isEditable": true, "isDeletable": false},
            {"id": 5, "name": "Alt", "isEditable": true}
        ]);
        assert_eq!(yumyum_page_id(&pages), None);
        assert_eq!(first_editable_page_id(&pages), Some(5));

        match classify_lcu_message(
            r#"[8,"OnJsonApiEvent",{"uri":"/lol-gameflow/v1/gameflow-phase","data":"ChampSelect"}]"#,
        ) {
            WsInterest::Phase(GameflowPhase::ChampSelect) => {}
            other => panic!("phase event: {other:?}"),
        }
        match classify_lcu_message(
            r#"{"uri":"/lol-gameflow/v1/session","data":{"phase":"InProgress","gameData":{"queue":{"id":1100}}}}"#,
        ) {
            WsInterest::Session(data) => {
                assert_eq!(queue_from_session(&data), Some(QueueType::TftRanked));
            }
            other => panic!("session event: {other:?}"),
        }
        assert!(matches!(
            classify_lcu_message(r#"{"uri":"/lol-champ-select/v1/session","data":{"myTeam":[]}}"#),
            WsInterest::ChampSelect(_)
        ));
        assert!(matches!(
            classify_lcu_message(r#"{"uri":"/lol-end-of-game/v1/eog-stats-block","data":{}}"#),
            WsInterest::EndOfGame(_)
        ));
        assert!(matches!(
            classify_lcu_message(r#"{"uri":"/lol-chat/v1/conversations","data":{}}"#),
            WsInterest::Ignore
        ));
    }

    #[test]
    fn parses_ranked_win_and_aram_remake_eog_blocks() {
        assert!(parse_eog_stats_block(&json!({})).is_none());
        assert!(parse_eog_stats_block(&Value::Null).is_none());

        let ranked: Value = serde_json::from_str(
            r#"{
            "gameId": 7788123456,
            "gameLength": 1834.4,
            "gameMode": "CLASSIC",
            "gameType": "MATCHED_GAME",
            "queueType": "RANKED_SOLO_5x5",
            "ranked": true,
            "localPlayer": {
                "puuid": "local-puuid",
                "summonerId": 42,
                "riotIdGameName": "Yuma",
                "riotIdTagLine": "EUW"
            },
            "teams": [
                {
                    "teamId": 200,
                    "isWinningTeam": false,
                    "players": [
                        {
                            "championId": 238,
                            "championName": "",
                            "puuid": "zed-puuid",
                            "summonerId": 7,
                            "summonerName": "Ren",
                            "riotIdGameName": "Ren",
                            "riotIdTagLine": "EUW",
                            "spell1Id": 4,
                            "spell2Id": 14,
                            "stats": {
                                "CHAMPIONS_KILLED": 10,
                                "NUM_DEATHS": 7,
                                "ASSISTS": 3,
                                "MINIONS_KILLED": 190,
                                "NEUTRAL_MINIONS_KILLED": 18,
                                "GOLD_EARNED": 14200,
                                "TOTAL_DAMAGE_DEALT_TO_CHAMPIONS": 27600,
                                "TOTAL_DAMAGE_TAKEN": 21400,
                                "VISION_SCORE": 14,
                                "LEVEL": 16,
                                "WIN": 0,
                                "ITEM0": 6693,
                                "ITEM1": 3142,
                                "ITEM2": 0,
                                "ITEM3": 0,
                                "ITEM4": 0,
                                "ITEM5": 0,
                                "ITEM6": 3340,
                                "TURRETS_KILLED": 1,
                                "BARRACKS_KILLED": 0,
                                "DRAGON_KILLS": 0,
                                "BARON_KILLS": 0,
                                "RIFT_HERALD_KILLS": 0
                            }
                        },
                        {
                            "championId": 51,
                            "championName": "Caitlyn",
                            "puuid": "cait-puuid",
                            "summonerName": "Bea",
                            "riotIdGameName": "Bea",
                            "riotIdTagLine": "EUW",
                            "spell1Id": 7,
                            "spell2Id": 4,
                            "items": [3031, 3006, 3094, 0, 0, 0, 3340],
                            "stats": {
                                "CHAMPIONS_KILLED": 4,
                                "NUM_DEATHS": 5,
                                "ASSISTS": 2,
                                "MINIONS_KILLED": 210,
                                "NEUTRAL_MINIONS_KILLED": 8,
                                "GOLD_EARNED": 12000,
                                "TOTAL_DAMAGE_DEALT_TO_CHAMPIONS": 18000,
                                "TOTAL_DAMAGE_TAKEN": 14000,
                                "VISION_SCORE": 12,
                                "LEVEL": 15,
                                "WIN": false
                            }
                        }
                    ]
                },
                {
                    "teamId": 100,
                    "isWinningTeam": true,
                    "stats": { "DRAGON_KILLS": 99 },
                    "players": [
                        {
                            "championId": 222,
                            "championName": "Jinx",
                            "puuid": "local-puuid",
                            "summonerId": 42,
                            "summonerName": "Yuma",
                            "riotIdGameName": "Yuma",
                            "riotIdTagLine": "EUW",
                            "spell1Id": 4,
                            "spell2Id": 7,
                            "stats": {
                                "CHAMPIONS_KILLED": 12,
                                "NUM_DEATHS": 0,
                                "ASSISTS": 6,
                                "MINIONS_KILLED": 240,
                                "NEUTRAL_MINIONS_KILLED": 12,
                                "GOLD_EARNED": 16400,
                                "TOTAL_DAMAGE_DEALT_TO_CHAMPIONS": 33800,
                                "TOTAL_DAMAGE_TAKEN": 16100,
                                "VISION_SCORE": 18,
                                "LEVEL": 17,
                                "WIN": 1,
                                "ITEM0": 3031,
                                "ITEM1": 3006,
                                "ITEM2": 3094,
                                "ITEM3": 3036,
                                "ITEM4": 3072,
                                "ITEM5": 0,
                                "ITEM6": 3340,
                                "TURRETS_KILLED": 3,
                                "BARRACKS_KILLED": 1,
                                "DRAGON_KILLS": 1,
                                "BARON_KILLS": 1,
                                "RIFT_HERALD_KILLS": 1
                            }
                        },
                        {
                            "championId": 103,
                            "riotId": "Mina#EUW",
                            "spell1Id": 4,
                            "spell2Id": 14,
                            "stats": {
                                "CHAMPIONS_KILLED": 5,
                                "NUM_DEATHS": 2,
                                "ASSISTS": 11,
                                "MINIONS_KILLED": 180,
                                "NEUTRAL_MINIONS_KILLED": 4,
                                "GOLD_EARNED": 13000,
                                "TOTAL_DAMAGE_DEALT_TO_CHAMPIONS": 21000,
                                "TOTAL_DAMAGE_TAKEN": 15000,
                                "VISION_SCORE": 24,
                                "LEVEL": 16,
                                "WIN": true,
                                "TURRETS_KILLED": 1
                            }
                        }
                    ]
                }
            ]
        }"#,
        )
        .expect("ranked json");
        let summary = parse_eog_stats_block(&ranked).expect("ranked block");
        assert_eq!(summary.game_id, 7_788_123_456);
        assert_eq!(summary.queue, QueueType::RankedSolo);
        assert!(summary.win);
        assert!(!summary.is_remake);
        assert!(summary.lp.is_pending());
        assert_eq!(summary.lp.delta(), None);
        assert_eq!(summary.duration_secs, 1834);
        assert_eq!(summary.teams[0].team_id, 100);
        assert_eq!(summary.teams[1].team_id, 200);
        assert!(summary.teams[0].win);
        assert!(!summary.teams[1].win);
        assert_eq!(summary.local_team_index, 0);
        assert_eq!(summary.local_player_index, 0);
        assert_eq!(summary.local_puuid.as_deref(), Some("local-puuid"));
        assert_eq!(summary.local_summoner_id, Some(42));
        assert_eq!(summary.local_riot_id.as_deref(), Some("Yuma#EUW"));
        let local = summary.local_player().expect("local");
        assert!(local.is_local);
        assert_eq!(local.champion_name, "Jinx");
        assert_eq!(local.deaths, 0);
        assert_eq!(local.cs, 252);
        assert_eq!(local.items[0], 3031);
        assert_eq!(local.trinket, 3340);
        assert_eq!(local.spell1_id, 4);
        assert!(local.carry_score <= 100);
        assert_eq!(summary.teams[0].kills, 17);
        assert_eq!(summary.teams[0].objectives.turrets, 4);
        assert_eq!(summary.teams[0].objectives.barons, 1);
        assert_eq!(summary.teams[0].objectives.dragons, 1);
        assert_ne!(summary.teams[0].objectives.dragons, 99);
        let cait = &summary.teams[1].players[1];
        assert_eq!(cait.champion_name, "Caitlyn");
        assert_eq!(cait.items[0], 3031);
        assert_eq!(cait.trinket, 3340);
        assert_eq!(cait.riot_id, "Bea#EUW");
        let ahri = &summary.teams[0].players[1];
        assert_eq!(ahri.riot_id, "Mina#EUW");
        assert_eq!(ahri.summoner_name, "Mina");
        assert!(
            summary.teams[0]
                .players
                .iter()
                .any(|player| player.badge == Some(yumyum_core::PostGameBadge::Mvp))
        );
        assert!(
            summary.teams[1]
                .players
                .iter()
                .any(|player| player.badge == Some(yumyum_core::PostGameBadge::Ace))
        );

        let millis = json!({
            "gameId": 9,
            "gameLength": 1_834_000,
            "queueId": 440,
            "teams": [{
                "teamId": 100,
                "isWinningTeam": false,
                "players": [{
                    "championId": 1,
                    "summonerName": "A",
                    "stats": { "CHAMPIONS_KILLED": 1, "NUM_DEATHS": 1, "ASSISTS": 0, "WIN": false }
                }]
            }]
        });
        let flex = parse_eog_stats_block(&millis).expect("flex");
        assert_eq!(flex.duration_secs, 1834);
        assert_eq!(flex.queue, QueueType::RankedFlex);
        assert!(!flex.win);
        assert_eq!(flex.teams[1].players.len(), 0);

        let remake = json!({
            "gameId": 55,
            "gameLength": 186,
            "gameMode": "ARAM",
            "queueType": "ARAM_UNRANKED_5x5",
            "gameEndedInEarlySurrender": true,
            "teams": [
                {
                    "teamId": 100,
                    "isWinningTeam": false,
                    "players": [{
                        "championId": 99,
                        "championName": "Lux",
                        "summonerName": "Sol",
                        "stats": {
                            "CHAMPIONS_KILLED": 0,
                            "NUM_DEATHS": 0,
                            "ASSISTS": 0,
                            "LEVEL": 3,
                            "WIN": false,
                            "MINIONS_KILLED": 4
                        }
                    }]
                },
                {
                    "teamId": 200,
                    "isWinningTeam": false,
                    "players": [{
                        "championId": 222,
                        "championName": "Jinx",
                        "summonerName": "Jules",
                        "stats": { "LEVEL": 3, "WIN": false, "MINIONS_KILLED": 2 }
                    }]
                }
            ]
        });
        let summary = parse_eog_stats_block(&remake).expect("remake");
        assert!(summary.is_remake);
        assert_eq!(summary.queue, QueueType::Aram);
        assert!(!summary.queue.is_ranked());
        assert!(!summary.lp.is_pending());
        assert_eq!(summary.outcome_label(), "Remake");
        assert_eq!(summary.duration_secs, 186);
        assert!(summary.teams.iter().all(|team| !team.win));
        assert!(
            summary
                .teams
                .iter()
                .flat_map(|team| team.players.iter())
                .all(|player| player.badge.is_none() && player.carry_score <= 100)
        );
    }

    #[test]
    fn tls_verifier_allows_only_ipv4_loopback() {
        let verifier = LocalhostVerifier;
        let now = UnixTime::now();
        let cert = CertificateDer::from(vec![0u8]);
        let loopback = ServerName::try_from("127.0.0.1").expect("loopback");
        assert!(
            verifier
                .verify_server_cert(&cert, &[], &loopback, &[], now)
                .is_ok()
        );
        let other = ServerName::try_from("10.0.0.1").expect("other address");
        assert!(
            verifier
                .verify_server_cert(&cert, &[], &other, &[], now)
                .is_err()
        );
        let dns = ServerName::try_from("localhost").expect("dns name");
        assert!(
            verifier
                .verify_server_cert(&cert, &[], &dns, &[], now)
                .is_err()
        );
    }

    fn sample_champ_sig(local: u32, queue: QueueType) -> ChampSig {
        ChampSig {
            local_champion_id: Some(local),
            local_role: Role::Mid,
            opponent_champion_id: None,
            ally_champions: vec![local],
            enemy_champions: Vec::new(),
            queue,
            local_cell: Some(0),
            ally_bans: Vec::new(),
            enemy_bans: Vec::new(),
            bench: Vec::new(),
            seats: Vec::new(),
            local_action: None,
        }
    }

    #[test]
    fn flow_tracker_publishes_phase_and_queue_without_treating_defaults_as_ranked() {
        let mut flow = FlowTracker::default();
        assert_eq!(flow, FlowTracker::Unpublished);
        assert_eq!(flow.phase(), GameflowPhase::None);
        assert_eq!(flow.queue(), QueueType::Other(0));
        assert_ne!(flow.queue(), QueueType::RankedSolo);

        let first = flow.update(GameflowPhase::None, QueueType::Other(0));
        assert!(first.flow_changed);
        assert!(first.queue_changed);
        assert!(first.emit);
        assert_eq!(
            flow,
            FlowTracker::Published {
                phase: GameflowPhase::None,
                queue: QueueType::Other(0),
            }
        );

        let same = flow.update(GameflowPhase::None, QueueType::Other(0));
        assert!(!same.flow_changed);
        assert!(!same.queue_changed);
        assert!(!same.emit);

        let phase_only = flow.update(GameflowPhase::ChampSelect, QueueType::Other(0));
        assert!(phase_only.flow_changed);
        assert!(phase_only.emit);
        assert!(!phase_only.queue_changed);
        assert_eq!(flow.phase(), GameflowPhase::ChampSelect);

        let queue_only = flow.update(GameflowPhase::ChampSelect, QueueType::RankedSolo);
        assert!(queue_only.flow_changed);
        assert!(queue_only.queue_changed);
        assert!(queue_only.emit);
        assert_eq!(flow.queue(), QueueType::RankedSolo);

        let repeat = flow.update(GameflowPhase::ChampSelect, QueueType::RankedSolo);
        assert!(!repeat.emit);
        assert_eq!(flow.phase(), GameflowPhase::ChampSelect);
    }

    #[test]
    fn champ_select_track_drops_its_signature_when_it_leaves() {
        let mut track = ChampSelectTrack::default();
        let ranked = sample_champ_sig(103, QueueType::RankedSolo);
        let aram = sample_champ_sig(103, QueueType::Aram);
        assert!(!track.is_active());
        assert!(!track.matches_sig(&ranked));

        assert!(track.enter());
        assert!(track.is_active());
        assert!(!track.enter());
        assert!(!track.matches_sig(&ranked));
        assert_eq!(track, ChampSelectTrack::Active { last_sig: None });

        track.record_emitted(ranked.clone());
        assert!(track.matches_sig(&ranked));
        assert!(!track.matches_sig(&aram));
        assert!(!track.enter());
        assert!(track.matches_sig(&ranked));

        track.leave();
        assert_eq!(track, ChampSelectTrack::Inactive);
        assert!(!track.is_active());
        assert!(!track.matches_sig(&ranked));

        track.record_emitted(aram.clone());
        assert!(track.is_active());
        assert!(track.matches_sig(&aram));
        track.leave();
        assert!(matches!(track, ChampSelectTrack::Inactive));
    }

    #[test]
    fn lp_poll_gate_resets_when_the_guard_drops_or_unwinds() {
        let gate = LpPollGate::default();
        let first = gate.try_acquire().expect("first acquire");
        assert!(gate.try_acquire().is_none());
        drop(first);
        let second = gate.try_acquire().expect("reacquire after drop");
        drop(second);

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = gate.try_acquire().expect("acquire before unwind");
            panic!("lp poll cancelled");
        }));
        assert!(result.is_err());
        assert!(
            gate.try_acquire().is_some(),
            "pending flag stays set after unwind"
        );
    }
}
