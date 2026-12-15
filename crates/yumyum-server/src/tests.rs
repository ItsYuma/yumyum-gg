use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::get;
use http_body_util::BodyExt;
use serde_json::Value;
use tokio::net::TcpListener;
use tower::ServiceExt;
use yumyum_core::{
    ANALYTICS_SCHEMA_VERSION, BuildDamageStyle, BuildEntry, BuildQualityMeta, BuildsSnapshot,
    ChampionBuild, DRAFT_MATRIX_SCHEMA_VERSION, DamageType, DraftMatrix, MatchupsSnapshot,
    MatrixChampionRole, MetaBucketSlice, MetaSnapshot, QueueType, RankBucket, RichCounterEntry,
    RichLaneMetaChampion, RichMatchupEntry, Role,
};

use crate::cache::{
    CACHE_CONTROL_ANALYTICS, CACHE_CONTROL_LIVE, CACHE_CONTROL_MATCH, CACHE_CONTROL_PROFILE,
    CACHE_CONTROL_SEARCH,
};
use crate::{AppState, ServerConfig, build_router, catalog_from_champion_json};

#[derive(Clone)]
struct Mock {
    hits: Arc<dashmap::DashMap<String, AtomicU64>>,
    level: Arc<AtomicU32>,
    fail_summoner: Arc<AtomicBool>,
    match_ids: Arc<Mutex<Vec<String>>>,
    delay_ms: Arc<AtomicU64>,
}

impl Mock {
    fn new() -> Self {
        Self {
            hits: Arc::new(dashmap::DashMap::new()),
            level: Arc::new(AtomicU32::new(30)),
            fail_summoner: Arc::new(AtomicBool::new(false)),
            match_ids: Arc::new(Mutex::new(Vec::new())),
            delay_ms: Arc::new(AtomicU64::new(0)),
        }
    }

    fn count(&self, key: &str) -> u64 {
        self.hits
            .get(key)
            .map(|value| value.load(Ordering::SeqCst))
            .unwrap_or(0)
    }

    fn total(&self) -> u64 {
        self.hits
            .iter()
            .map(|entry| entry.value().load(Ordering::SeqCst))
            .sum()
    }
}

struct Harness {
    app: Router,
    state: AppState,
    mock: Mock,
}

async fn start(mut configure: impl FnMut(&mut ServerConfig), with_snapshots: bool) -> Harness {
    static NEXT_TEST_DIR: AtomicU64 = AtomicU64::new(0);
    let mock = Mock::new();
    let base = spawn_mock(mock.clone()).await;
    let seq = NEXT_TEST_DIR.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "yumyum-api-{}-{}-{}",
        std::process::id(),
        seq,
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(dir.join("snap")).unwrap();
    if with_snapshots {
        write_snapshots(&dir.join("snap"), "16.1");
    }
    let mut config = ServerConfig {
        database_path: dir.join("test.db").display().to_string(),
        snapshot_dir: dir.join("snap").display().to_string(),
        platform_base_override: Some(base.clone()),
        regional_base_override: Some(base),
        riot_api_key: "test-key".to_string(),
        admin_token: Some("admin-test".to_string()),
        rate_limit_rps: 10_000.0,
        rate_limit_burst: 10_000.0,
        snapshot_poll_secs: 86_400,
        max_ram_cache_mb: 64,
        ..ServerConfig::default()
    };
    configure(&mut config);
    let state = AppState::boot(config, yumyum_core::ChampionCatalog::default())
        .await
        .unwrap();
    let app = build_router(state.clone());
    Harness { app, state, mock }
}

async fn spawn_mock(mock: Mock) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = Router::new()
        .route(
            "/riot/account/v1/accounts/by-riot-id/{game}/{tag}",
            get(account),
        )
        .route("/lol/summoner/v4/summoners/by-puuid/{puuid}", get(summoner))
        .route("/lol/league/v4/entries/by-puuid/{puuid}", get(league))
        .route("/lol/match/v5/matches/by-puuid/{puuid}/ids", get(match_ids))
        .route("/lol/match/v5/matches/{match_id}/timeline", get(timeline))
        .route("/lol/match/v5/matches/{match_id}", get(match_body))
        .route(
            "/lol/spectator/v5/active-games/by-summoner/{puuid}",
            get(spectator),
        )
        .route(
            "/tft/summoner/v1/summoners/by-puuid/{puuid}",
            get(tft_summoner),
        )
        .route("/tft/league/v1/by-puuid/{puuid}", get(league))
        .route("/tft/match/v1/matches/by-puuid/{puuid}/ids", get(match_ids))
        .route("/tft/match/v1/matches/{match_id}", get(tft_match))
        .with_state(mock);
    tokio::spawn(async move {
        axum::serve(listener, app).await.ok();
    });
    format!("http://{addr}")
}

fn bump(mock: &Mock, key: &str) {
    mock.hits
        .entry(key.to_string())
        .or_default()
        .fetch_add(1, Ordering::SeqCst);
}

async fn pause(mock: &Mock) {
    let delay = mock.delay_ms.load(Ordering::SeqCst);
    if delay > 0 {
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
}

async fn account(
    State(mock): State<Mock>,
    Path((game, _tag)): Path<(String, String)>,
) -> axum::response::Response {
    bump(&mock, "account");
    pause(&mock).await;
    let puuid = match game.to_ascii_lowercase().as_str() {
        "alpha" => "puuid-alpha".to_string(),
        "bravo" => "puuid-bravo".to_string(),
        other => format!("puuid-{other}"),
    };
    json(
        StatusCode::OK,
        serde_json::json!({"puuid": puuid, "gameName": game, "tagLine": "AAA"}),
    )
}

async fn summoner(
    State(mock): State<Mock>,
    Path(_puuid): Path<String>,
) -> axum::response::Response {
    bump(&mock, "summoner");
    if mock.fail_summoner.load(Ordering::SeqCst) {
        return json(
            StatusCode::INTERNAL_SERVER_ERROR,
            serde_json::json!({"status": {"message": "down"}}),
        );
    }
    json(
        StatusCode::OK,
        serde_json::json!({
            "summonerLevel": mock.level.load(Ordering::SeqCst),
            "profileIconId": 7
        }),
    )
}

async fn league(State(mock): State<Mock>, Path(_puuid): Path<String>) -> axum::response::Response {
    bump(&mock, "league");
    json(
        StatusCode::OK,
        serde_json::json!([{
            "queueType": "RANKED_SOLO_5x5",
            "tier": "GOLD",
            "rank": "I",
            "leaguePoints": 77,
            "wins": 10,
            "losses": 8
        }]),
    )
}

async fn match_ids(
    State(mock): State<Mock>,
    Path(_puuid): Path<String>,
) -> axum::response::Response {
    bump(&mock, "match_ids");
    let ids = mock.match_ids.lock().unwrap().clone();
    json(StatusCode::OK, serde_json::json!(ids))
}

async fn match_body(
    State(mock): State<Mock>,
    Path(match_id): Path<String>,
) -> axum::response::Response {
    bump(&mock, "match");
    pause(&mock).await;
    json(StatusCode::OK, sample_match(&match_id))
}

async fn timeline(
    State(mock): State<Mock>,
    Path(_match_id): Path<String>,
) -> axum::response::Response {
    bump(&mock, "timeline");
    pause(&mock).await;
    json(StatusCode::OK, sample_timeline())
}

async fn spectator(
    State(mock): State<Mock>,
    Path(puuid): Path<String>,
) -> axum::response::Response {
    bump(&mock, "spectator");
    pause(&mock).await;
    if puuid.to_ascii_lowercase().contains("ghost") {
        return json(
            StatusCode::NOT_FOUND,
            serde_json::json!({"status": {"message": "not in game"}}),
        );
    }
    json(
        StatusCode::OK,
        serde_json::json!({
            "gameId": 424242,
            "gameQueueConfigId": 420,
            "gameLength": 90,
            "participants": [
                {"puuid": "puuid-alpha", "championId": 103, "teamId": 100, "riotId": "Alpha#AAA"},
                {"puuid": "puuid-bravo", "championId": 238, "teamId": 100, "riotId": "Bravo#AAA"}
            ]
        }),
    )
}

async fn tft_summoner(
    State(mock): State<Mock>,
    Path(_puuid): Path<String>,
) -> axum::response::Response {
    bump(&mock, "tft_summoner");
    json(
        StatusCode::OK,
        serde_json::json!({"summonerLevel": 12, "profileIconId": 1}),
    )
}

async fn tft_match(
    State(mock): State<Mock>,
    Path(match_id): Path<String>,
) -> axum::response::Response {
    bump(&mock, "tft_match");
    json(
        StatusCode::OK,
        serde_json::json!({
            "metadata": {"match_id": match_id},
            "info": {
                "queue_id": 1100,
                "game_length": 1800,
                "game_datetime": 1_700_000_000_000_i64,
                "participants": [{
                    "puuid": "puuid-alpha",
                    "placement": 1,
                    "level": 8,
                    "players_eliminated": 2,
                    "gold_left": 5,
                    "total_damage_to_players": 90
                }]
            }
        }),
    )
}

fn json(status: StatusCode, body: Value) -> axum::response::Response {
    axum::response::Response::builder()
        .status(status)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap()
}

fn sample_match(match_id: &str) -> Value {
    let mut participants = Vec::new();
    for id in 1..=10 {
        let team = if id <= 5 { 100 } else { 200 };
        let role = match (id - 1) % 5 {
            0 => "TOP",
            1 => "JUNGLE",
            2 => "MIDDLE",
            3 => "BOTTOM",
            _ => "UTILITY",
        };
        let (name, tag, puuid) = if id == 1 {
            ("Alpha", "AAA", "puuid-alpha")
        } else if id == 2 {
            ("Bravo", "AAA", "puuid-bravo")
        } else {
            ("Player", "AAA", "puuid-other")
        };
        let name = if id <= 2 {
            name.to_string()
        } else {
            format!("Player{id}")
        };
        let puuid = if id <= 2 {
            puuid.to_string()
        } else {
            format!("puuid-{id}")
        };
        participants.push(serde_json::json!({
            "participantId": id,
            "puuid": puuid,
            "riotIdGameName": name,
            "riotIdTagline": tag,
            "teamId": team,
            "championId": 100 + id,
            "championName": format!("Champ{id}"),
            "individualPosition": role,
            "win": team == 100,
            "kills": if id == 1 { 12 } else { id },
            "deaths": 2,
            "assists": 5,
            "totalMinionsKilled": 160,
            "neutralMinionsKilled": 12,
            "goldEarned": 13000,
            "totalDamageDealtToChampions": 20000,
            "totalDamageTaken": 9000,
            "visionScore": 22,
            "champLevel": 16,
            "item0": 3006,
            "summoner1Id": 4,
            "summoner2Id": 14
        }));
    }
    serde_json::json!({
        "metadata": {"matchId": match_id},
        "info": {
            "gameDuration": 1800,
            "gameCreation": 1_700_000_000_000_i64,
            "queueId": 420,
            "gameVersion": "16.1.1.1",
            "participants": participants,
            "teams": [
                {"teamId": 100, "win": true, "objectives": {"champion": {"kills": 30}}},
                {"teamId": 200, "win": false, "objectives": {"champion": {"kills": 12}}}
            ]
        }
    })
}

fn sample_timeline() -> Value {
    let mut frames = Vec::new();
    for (minute, blue_gold, red_gold) in [(0_u64, 500, 500), (1, 1000, 800), (15, 5000, 4200)] {
        let mut participant_frames = serde_json::Map::new();
        for id in 1..=10 {
            let gold = if id <= 5 { blue_gold } else { red_gold };
            participant_frames.insert(
                id.to_string(),
                serde_json::json!({
                    "totalGold": gold,
                    "minionsKilled": if minute == 15 { 100 + id } else { minute * 6 },
                    "jungleMinionsKilled": 0,
                    "xp": if minute == 15 { 4000 } else { minute * 100 }
                }),
            );
        }
        let mut events = Vec::new();
        if minute == 0 {
            for (offset, slot) in [(10_000, 1), (20_000, 2), (30_000, 3), (40_000, 1)] {
                events.push(serde_json::json!({
                    "type": "SKILL_LEVEL_UP",
                    "participantId": 1,
                    "skillSlot": slot,
                    "timestamp": offset,
                    "levelUpType": "NORMAL"
                }));
            }
        }
        frames.push(serde_json::json!({
            "timestamp": minute * 60_000,
            "participantFrames": participant_frames,
            "events": events
        }));
    }
    serde_json::json!({"info": {"frames": frames}})
}

async fn call(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, String) {
    let response = app.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let text = String::from_utf8(bytes.to_vec()).unwrap_or_default();
    (status, headers, text)
}

fn get_req(uri: &str) -> Request<Body> {
    Request::builder().uri(uri).body(Body::empty()).unwrap()
}

fn header_of(headers: &HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string()
}

#[test]
fn champion_json_catalog_reads_numeric_keys() {
    let catalog = catalog_from_champion_json(
        r#"{"data":{"Annie":{"id":"Annie","key":"1","name":"Annie","tags":["Mage"],"info":{"attack":2,"defense":3,"magic":8,"difficulty":6}}}}"#,
    )
    .unwrap();
    assert_eq!(catalog.name(1), "Annie");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn singleflight_profile_is_one_riot_flight() {
    let harness = start(
        |config| {
            config.profile_fresh = Duration::from_secs(30);
        },
        false,
    )
    .await;
    harness.mock.level.store(42, Ordering::SeqCst);
    harness.mock.delay_ms.store(80, Ordering::SeqCst);
    let mut tasks = Vec::new();
    for _ in 0..20 {
        let app = harness.app.clone();
        tasks.push(tokio::spawn(async move {
            call(&app, get_req("/v1/profiles/euw1/Alpha/AAA")).await
        }));
    }
    let mut labels = Vec::new();
    for task in tasks {
        let (status, headers, body) = task.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("\"summoner_level\":42"), "{body}");
        labels.push(header_of(&headers, "x-cache"));
    }
    assert_eq!(harness.mock.count("account"), 1);
    assert_eq!(harness.mock.count("summoner"), 1);
    assert_eq!(harness.mock.count("league"), 1);
    assert_eq!(harness.mock.count("match_ids"), 1);
    assert!(labels.iter().any(|label| label == "COALESCED"));
    assert!(labels.iter().any(|label| label == "MISS"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn match_is_immutable_archived_and_enriched() {
    let harness = start(|_| {}, false).await;
    harness.mock.delay_ms.store(60, Ordering::SeqCst);
    let mut tasks = Vec::new();
    for _ in 0..20 {
        let app = harness.app.clone();
        tasks.push(tokio::spawn(async move {
            call(&app, get_req("/v1/matches/euw1/EUW1_9001")).await
        }));
    }
    let mut labels = Vec::new();
    let mut body = String::new();
    for task in tasks {
        let (status, headers, text) = task.await.unwrap();
        assert_eq!(status, StatusCode::OK, "{text}");
        assert_eq!(header_of(&headers, "cache-control"), CACHE_CONTROL_MATCH);
        labels.push(header_of(&headers, "x-cache"));
        body = text;
    }
    assert_eq!(harness.mock.count("match"), 1);
    assert_eq!(harness.mock.count("timeline"), 1);
    assert!(labels.iter().any(|label| label == "COALESCED"));
    let detail: yumyum_core::MatchDetail = serde_json::from_str(&body).unwrap();
    assert_eq!(detail.skill_path, vec!["1", "2", "3", "1"]);
    let minute_one = detail
        .gold_diff_frames
        .iter()
        .find(|point| (point.minute - 1.0).abs() < 0.01)
        .expect("minute 1 gold diff");
    assert_eq!(minute_one.diff, 1000);
    assert!(!detail.op_score_timeline.is_empty());
    assert_eq!(detail.players.len(), 10);
    for player in &detail.players {
        assert!(player.carry_score.is_some());
        assert!((1..=10).contains(&player.op_score_rank.unwrap()));
    }
    let etag = {
        let (status, headers, _) = call(&harness.app, get_req("/v1/matches/euw1/EUW1_9001")).await;
        assert_eq!(status, StatusCode::OK);
        header_of(&headers, "etag")
    };
    let (status, _, empty) = call(
        &harness.app,
        Request::builder()
            .uri("/v1/matches/euw1/EUW1_9001")
            .header("if-none-match", &etag)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(empty.is_empty());

    harness.state.cache.invalidate_matches().await;
    let (status, headers, _) = call(&harness.app, get_req("/v1/matches/euw1/EUW1_9001")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(header_of(&headers, "x-cache"), "L2");
    assert_eq!(header_of(&headers, "cache-control"), CACHE_CONTROL_MATCH);
    assert_eq!(harness.mock.count("match"), 1);
    assert_eq!(harness.mock.count("timeline"), 1);

    let (status, _, search) = call(&harness.app, get_req("/v1/search?q=alp&region=euw1")).await;
    assert_eq!(status, StatusCode::OK, "{search}");
    assert!(search.contains("Alpha"), "{search}");
    assert_eq!(
        header_of(
            &call(&harness.app, get_req("/v1/search?q=ALP&region=euw1"))
                .await
                .1,
            "cache-control"
        ),
        CACHE_CONTROL_SEARCH
    );

    *harness.mock.match_ids.lock().unwrap() = vec!["EUW1_9001".to_string()];
    let (status, headers, profile) =
        call(&harness.app, get_req("/v1/profiles/euw1/Alpha/AAA")).await;
    assert_eq!(status, StatusCode::OK, "{profile}");
    assert!(profile.contains("\"carry_score\""), "{profile}");
    assert_eq!(header_of(&headers, "cache-control"), CACHE_CONTROL_PROFILE);
    assert_eq!(
        harness.mock.count("match"),
        1,
        "archived match must not be fetched again"
    );
    assert_eq!(harness.mock.count("timeline"), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn profile_swr_serves_stale_when_riot_fails() {
    let harness = start(
        |config| {
            config.profile_fresh = Duration::from_millis(300);
            config.profile_swr = Duration::from_secs(5);
            config.profile_refresh_cooldown = Duration::from_secs(30);
        },
        false,
    )
    .await;
    harness.mock.level.store(5, Ordering::SeqCst);
    let (status, headers, body) = call(&harness.app, get_req("/v1/profiles/euw1/Alpha/AAA")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(header_of(&headers, "x-cache"), "MISS");
    let (status, headers, _) = call(&harness.app, get_req("/v1/profiles/euw1/Alpha/AAA")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(header_of(&headers, "x-cache"), "HIT");
    assert_eq!(harness.mock.count("summoner"), 1);

    harness.mock.fail_summoner.store(true, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(360)).await;
    let (status, headers, body) = call(&harness.app, get_req("/v1/profiles/euw1/Alpha/AAA")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(header_of(&headers, "x-cache"), "STALE");
    assert!(body.contains("\"summoner_level\":5"), "{body}");
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while harness.mock.count("summoner") < 2 && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        harness.mock.count("summoner") >= 2,
        "background refresh should hit Riot"
    );
    let (status, _, body) = call(&harness.app, get_req("/v1/profiles/euw1/Alpha/AAA")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"summoner_level\":5"), "{body}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn manual_refresh_respects_cooldown() {
    let harness = start(
        |config| {
            config.profile_fresh = Duration::from_secs(30);
            config.profile_swr = Duration::from_secs(30);
            config.profile_refresh_cooldown = Duration::from_millis(180);
        },
        false,
    )
    .await;
    let (status, _, _) = call(&harness.app, get_req("/v1/profiles/euw1/Alpha/AAA")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(harness.mock.count("summoner"), 1);
    let (status, _, _) = call(
        &harness.app,
        get_req("/v1/profiles/euw1/Alpha/AAA?refresh=true"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(harness.mock.count("summoner"), 2);
    let (status, headers, _) = call(
        &harness.app,
        get_req("/v1/profiles/euw1/Alpha/AAA?refresh=true"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(header_of(&headers, "x-cache"), "COOLDOWN");
    assert_eq!(harness.mock.count("summoner"), 2);
    tokio::time::sleep(Duration::from_millis(220)).await;
    let (status, _, _) = call(
        &harness.app,
        get_req("/v1/profiles/euw1/Alpha/AAA?refresh=true"),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(harness.mock.count("summoner"), 3);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_caches_positive_negative_and_shares_a_game() {
    let harness = start(
        |config| {
            config.live_positive_ttl = Duration::from_millis(280);
            config.live_negative_ttl = Duration::from_millis(220);
            config.profile_fresh = Duration::from_secs(30);
        },
        false,
    )
    .await;
    let (status, _, profile) = call(&harness.app, get_req("/v1/profiles/euw1/Alpha/AAA")).await;
    assert_eq!(status, StatusCode::OK, "{profile}");
    let (status, headers, body) = call(&harness.app, get_req("/v1/live/euw1/Alpha/AAA")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("GOLD"), "{body}");
    assert!(body.contains("Bravo"), "{body}");
    assert_eq!(header_of(&headers, "cache-control"), CACHE_CONTROL_LIVE);
    assert_eq!(harness.mock.count("spectator"), 1);
    let (status, headers, _) = call(&harness.app, get_req("/v1/live/euw1/Alpha/AAA")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(header_of(&headers, "x-cache"), "HIT");
    let before = harness.mock.total();
    let (status, headers, body) = call(&harness.app, get_req("/v1/live/euw1/Bravo/AAA")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(header_of(&headers, "x-cache"), "HIT");
    assert!(body.contains("Alpha"), "{body}");
    assert_eq!(
        harness.mock.total(),
        before,
        "the second player must reuse the game"
    );
    assert_eq!(harness.mock.count("spectator"), 1);

    let (status, _, body) = call(&harness.app, get_req("/v1/live/euw1/Ghost/AAA")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let spectators = harness.mock.count("spectator");
    let (status, headers, _) = call(&harness.app, get_req("/v1/live/euw1/Ghost/AAA")).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(header_of(&headers, "x-cache"), "HIT");
    assert_eq!(harness.mock.count("spectator"), spectators);

    tokio::time::sleep(Duration::from_millis(340)).await;
    let _ = call(&harness.app, get_req("/v1/live/euw1/Alpha/AAA")).await;
    assert!(harness.mock.count("spectator") > spectators);
    let after_positive = harness.mock.count("spectator");
    let _ = call(&harness.app, get_req("/v1/live/euw1/Ghost/AAA")).await;
    assert!(harness.mock.count("spectator") > after_positive);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn analytics_honor_etags_rich_queries_and_hot_reload() {
    let harness = start(|_| {}, true).await;
    let (status, headers, body) = call(&harness.app, get_req("/v1/meta")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("Ahri"), "{body}");
    assert!(!body.contains("ThinChamp"), "{body}");
    assert!(!body.contains("avg_gd15"), "{body}");
    assert_eq!(
        header_of(&headers, "cache-control"),
        CACHE_CONTROL_ANALYTICS
    );
    assert_eq!(header_of(&headers, "x-yumyum-fallback"), "all");
    let etag = header_of(&headers, "etag");
    let (status, _, empty) = call(
        &harness.app,
        Request::builder()
            .uri("/v1/meta")
            .header("if-none-match", &etag)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);
    assert!(empty.is_empty());
    let (status, _, rich) = call(&harness.app, get_req("/v1/meta?rich=true")).await;
    assert_eq!(status, StatusCode::OK, "{rich}");
    assert!(rich.contains("avg_gd15"), "{rich}");
    assert!(rich.contains("wr_ci_low"), "{rich}");

    let (status, _, general) = call(&harness.app, get_req("/v1/builds/103?role=mid")).await;
    assert_eq!(status, StatusCode::OK, "{general}");
    assert!(general.contains("general"), "{general}");
    assert!(!general.contains("wr_ci_low"), "{general}");
    let (status, headers, versus) = call(
        &harness.app,
        get_req("/v1/builds/103?role=mid&opponent=238"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{versus}");
    assert!(versus.contains("vs-238"), "{versus}");
    assert_eq!(header_of(&headers, "x-yumyum-matchup"), "true");
    let (status, _, rich_build) =
        call(&harness.app, get_req("/v1/builds/103?role=mid&rich=true")).await;
    assert_eq!(status, StatusCode::OK, "{rich_build}");
    assert!(rich_build.contains("wr_ci_low"), "{rich_build}");
    let (status, headers, garen) = call(
        &harness.app,
        get_req("/v1/builds/266?role=top&rank=master_plus"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{garen}");
    assert!(garen.contains("garen-all"), "{garen}");
    assert_eq!(header_of(&headers, "x-yumyum-fallback"), "all");

    let (status, _, intel) = call(&harness.app, get_req("/v1/matchups/103?role=mid")).await;
    assert_eq!(status, StatusCode::OK, "{intel}");
    assert!(intel.contains("Syndra"), "{intel}");
    assert!(!intel.contains("wr_ci_low"), "{intel}");
    let (status, _, rich_matchup) =
        call(&harness.app, get_req("/v1/matchups/103?role=mid&rich=true")).await;
    assert_eq!(status, StatusCode::OK, "{rich_matchup}");
    assert!(rich_matchup.contains("wr_ci_low"), "{rich_matchup}");
    let (status, headers, fallback) = call(
        &harness.app,
        get_req("/v1/matchups/11?role=mid&rank=master_plus"),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{fallback}");
    assert_eq!(header_of(&headers, "x-yumyum-fallback"), "all");

    let (status, headers, matrix) = call(&harness.app, get_req("/v1/draft-matrix")).await;
    assert_eq!(status, StatusCode::OK, "{matrix}");
    assert!(matrix.contains("16.1"), "{matrix}");
    let matrix_etag = header_of(&headers, "etag");
    let (status, _, _) = call(
        &harness.app,
        Request::builder()
            .uri("/v1/draft-matrix")
            .header("if-none-match", &matrix_etag)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_MODIFIED);

    let (status, _, denied) = call(
        &harness.app,
        Request::builder()
            .method("POST")
            .uri("/v1/admin/reload-snapshots")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{denied}");

    write_snapshots(
        std::path::Path::new(&harness.state.config.snapshot_dir),
        "16.2",
    );
    let (status, _, reloaded) = call(
        &harness.app,
        Request::builder()
            .method("POST")
            .uri("/v1/admin/reload-snapshots")
            .header("x-admin-token", "admin-test")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{reloaded}");
    assert!(reloaded.contains("16.2"), "{reloaded}");
    let (status, headers, body) = call(&harness.app, get_req("/v1/meta")).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("16.2"), "{body}");
    assert_ne!(header_of(&headers, "etag"), etag);
    let (status, _, body) = call(
        &harness.app,
        Request::builder()
            .uri("/v1/meta")
            .header("if-none-match", &etag)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("16.2"), "{body}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rate_limit_health_and_metrics() {
    let harness = start(
        |config| {
            config.rate_limit_rps = 0.0;
            config.rate_limit_burst = 2.0;
        },
        false,
    )
    .await;
    for _ in 0..6 {
        let (status, _, _) = call(&harness.app, get_req("/healthz")).await;
        assert_eq!(status, StatusCode::OK);
    }
    let (status, _, _) = call(&harness.app, get_req("/readyz")).await;
    assert_eq!(status, StatusCode::OK);
    let mut limited = 0;
    for _ in 0..3 {
        let request = Request::builder()
            .uri("/v1/search?q=a&region=na1")
            .header("x-forwarded-for", "203.0.113.9")
            .body(Body::empty())
            .unwrap();
        let (status, _, _) = call(&harness.app, request).await;
        if status == StatusCode::TOO_MANY_REQUESTS {
            limited += 1;
        }
    }
    assert_eq!(limited, 1);
    let (status, _, _) = call(
        &harness.app,
        Request::builder()
            .uri("/v1/search?q=a&region=na1")
            .header("x-forwarded-for", "203.0.113.10")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, metrics) = call(&harness.app, get_req("/metrics")).await;
    assert_eq!(status, StatusCode::OK, "{metrics}");
    assert!(metrics.contains("yumyum_http_requests_total"), "{metrics}");
    assert!(
        metrics.contains("# TYPE yumyum_http_requests_total counter"),
        "{metrics}"
    );
    assert!(metrics.contains("yumyum_uptime_seconds"), "{metrics}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn client_token_gates_v1_and_tft_profile_uses_tft_routes() {
    let harness = start(
        |config| {
            config.client_api_token = Some("client-token".to_string());
        },
        false,
    )
    .await;
    let (status, _, _) = call(&harness.app, get_req("/v1/search?q=a&region=na1")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = call(&harness.app, get_req("/healthz")).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, _) = call(
        &harness.app,
        Request::builder()
            .uri("/v1/search?q=a&region=na1")
            .header("x-api-token", "client-token")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, body) = call(
        &harness.app,
        Request::builder()
            .uri("/v1/profiles/euw1/Alpha/AAA?game=tft")
            .header("authorization", "Bearer client-token")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body.contains("\"game_id\":\"tft\""), "{body}");
    assert_eq!(harness.mock.count("tft_summoner"), 1);
    assert_eq!(harness.mock.count("summoner"), 0);
}

fn write_snapshots(dir: &std::path::Path, patch: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let meta = MetaSnapshot {
        schema_version: ANALYTICS_SCHEMA_VERSION,
        patch: patch.to_string(),
        generated_at_epoch: 10,
        matches_analyzed: 1000,
        regions: vec!["euw1".to_string()],
        buckets: vec![
            MetaBucketSlice {
                queue: QueueType::RankedSolo,
                rank_bucket: RankBucket::EmeraldPlus,
                matches_analyzed: 10,
                lanes: vec![lane(999, "ThinChamp")],
            },
            MetaBucketSlice {
                queue: QueueType::RankedSolo,
                rank_bucket: RankBucket::All,
                matches_analyzed: 1000,
                lanes: vec![lane(103, "Ahri")],
            },
        ],
    };
    let builds = BuildsSnapshot {
        schema_version: ANALYTICS_SCHEMA_VERSION,
        patch: patch.to_string(),
        generated_at_epoch: 10,
        matches_analyzed: 50,
        timeline_matches_analyzed: 10,
        entries: vec![
            BuildEntry {
                champion_id: 103,
                role: Role::Mid,
                queue: QueueType::RankedSolo,
                rank_bucket: RankBucket::EmeraldPlus,
                opponent_champion_id: None,
                builds: vec![champion_build(103, "general", None)],
                metadata: quality(200),
            },
            BuildEntry {
                champion_id: 103,
                role: Role::Mid,
                queue: QueueType::RankedSolo,
                rank_bucket: RankBucket::EmeraldPlus,
                opponent_champion_id: Some(238),
                builds: vec![champion_build(103, "vs-238", Some(238))],
                metadata: quality(80),
            },
            BuildEntry {
                champion_id: 266,
                role: Role::Top,
                queue: QueueType::RankedSolo,
                rank_bucket: RankBucket::All,
                opponent_champion_id: None,
                builds: vec![ChampionBuild {
                    role: Role::Top,
                    ..champion_build(266, "garen-all", None)
                }],
                metadata: quality(90),
            },
        ],
    };
    let matchups = MatchupsSnapshot {
        schema_version: ANALYTICS_SCHEMA_VERSION,
        patch: patch.to_string(),
        generated_at_epoch: 10,
        matches_analyzed: 40,
        entries: vec![
            RichMatchupEntry {
                champion_id: 103,
                role: Role::Mid,
                queue: QueueType::RankedSolo,
                rank_bucket: RankBucket::EmeraldPlus,
                damage_type: DamageType::Ap,
                physical_dmg_share: 0.1,
                magic_dmg_share: 0.8,
                true_dmg_share: 0.1,
                weak_counters: vec![counter(238, "Syndra")],
                strong_counters: Vec::new(),
                synergies: Vec::new(),
            },
            RichMatchupEntry {
                champion_id: 11,
                role: Role::Mid,
                queue: QueueType::RankedSolo,
                rank_bucket: RankBucket::All,
                damage_type: DamageType::Ad,
                physical_dmg_share: 0.7,
                magic_dmg_share: 0.2,
                true_dmg_share: 0.1,
                weak_counters: vec![counter(103, "Ahri")],
                strong_counters: Vec::new(),
                synergies: Vec::new(),
            },
        ],
    };
    let matrix = DraftMatrix {
        schema_version: DRAFT_MATRIX_SCHEMA_VERSION,
        patch: patch.to_string(),
        generated_at_epoch: 10,
        matches_analyzed: 20,
        regions: vec!["euw1".to_string()],
        champions: vec![MatrixChampionRole {
            champion_id: 103,
            role: Role::Mid,
            wins: 6,
            games: 10,
        }],
        ally_pairs: Vec::new(),
        enemy_pairs: Vec::new(),
    };
    std::fs::write(dir.join("meta.json.gz"), meta.to_gzip_bytes().unwrap()).unwrap();
    std::fs::write(dir.join("builds.json.gz"), builds.to_gzip_bytes().unwrap()).unwrap();
    std::fs::write(
        dir.join("matchups.json.gz"),
        matchups.to_gzip_bytes().unwrap(),
    )
    .unwrap();
    std::fs::write(
        dir.join("draft-matrix.json.gz"),
        matrix.to_gzip_bytes().unwrap(),
    )
    .unwrap();
}

fn lane(id: u32, name: &str) -> RichLaneMetaChampion {
    RichLaneMetaChampion {
        champion_id: id,
        champion_name: name.to_string(),
        role: Role::Mid,
        win_rate: 0.53,
        pick_rate: 0.1,
        ban_rate: 0.05,
        role_rate: 0.9,
        kda: 2.5,
        play: 500,
        wins: 260,
        tier: 1,
        rank: 1,
        is_rip: false,
        shrunk_win_rate: 0.52,
        wr_ci_low: 0.49,
        wr_ci_high: 0.56,
        presence: 0.15,
        power_score: 1.2,
        damage_type: DamageType::Ap,
        physical_dmg_share: 0.1,
        magic_dmg_share: 0.8,
        true_dmg_share: 0.1,
        avg_gd15: 12.5,
        avg_csd15: 3.0,
    }
}

fn counter(id: u32, name: &str) -> RichCounterEntry {
    RichCounterEntry {
        champion_id: id,
        champion_name: name.to_string(),
        my_win_rate: 0.47,
        counter_win_rate: 0.53,
        delta_win_rate: -0.04,
        wr_ci_low: 0.42,
        wr_ci_high: 0.52,
        play: 80,
        gd15: Some(-80.0),
        csd15: Some(-4.0),
        xpd15: Some(-120.0),
        solo_kill_diff15: None,
    }
}

fn quality(sample: u32) -> BuildQualityMeta {
    BuildQualityMeta {
        sample_matches: sample,
        timeline_matches: sample / 2,
        shrunk_win_rate: 0.53,
        wr_ci_low: 0.48,
        wr_ci_high: 0.58,
        avg_core_completion_secs: vec![700],
        avg_game_duration_secs: 1700,
        fallback_used: None,
    }
}

fn champion_build(id: u32, label: &str, opponent: Option<u32>) -> ChampionBuild {
    ChampionBuild {
        champion_id: id,
        champion_name: label.to_string(),
        role: Role::Mid,
        queue: QueueType::RankedSolo,
        opponent_champion_id: opponent,
        style: BuildDamageStyle::Recommended,
        label: label.to_string(),
        patch: "16.1".to_string(),
        wins: 40,
        matches: 80,
        primary_style_id: 8200,
        sub_style_id: 8300,
        perk_ids: vec![8112],
        stat_shards: vec![5008],
        summoner_spells: [4, 14],
        skill_order: "QWE".to_string(),
        skill_priority: "QWE".to_string(),
        starting_items: vec![1056],
        core_items: vec![if opponent.is_some() { 6655 } else { 3089 }],
        fourth_options: Vec::new(),
        fifth_options: Vec::new(),
        sixth_options: Vec::new(),
    }
}
