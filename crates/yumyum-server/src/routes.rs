//! HTTP surface. Analytics responses are pre-serialized bytes; player routes
//! go through the Goldilocks cache and singleflight.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{get, post};
use bytes::Bytes;
use serde::Deserialize;
use tower_http::compression::CompressionLayer;
use tower_http::cors::CorsLayer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::timeout::TimeoutLayer;
use tower_http::trace::TraceLayer;
use yumyum_core::{GameId, QueueType, RankBucket, Region, RiotId, Role};

use crate::AppState;
use crate::cache::{
    CACHE_CONTROL_ANALYTICS, CACHE_CONTROL_LIVE, CACHE_CONTROL_MATCH, CACHE_CONTROL_PROFILE,
    CACHE_CONTROL_SEARCH, CacheEntry, FlightError, Freshness, etag_matches,
};
use crate::metrics::route_label;
use crate::middleware::{
    admin_authorized, client_ip, configured_token, exempt_path, presented_token, tokens_match,
};
use crate::snapshots::SnapshotHit;

pub fn build_router(state: AppState) -> Router {
    let timeout = state.config.request_timeout;
    Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/metrics", get(metrics))
        .route("/v1/meta", get(meta))
        .route("/v1/builds/{champion_id}", get(builds))
        .route("/v1/matchups/{champion_id}", get(matchups))
        .route("/v1/draft-matrix", get(draft_matrix))
        .route("/v1/profiles/{region}/{game_name}/{tag_line}", get(profile))
        .route("/v1/matches/{region}/{match_id}", get(match_detail))
        .route("/v1/live/{region}/{game_name}/{tag_line}", get(live))
        .route("/v1/search", get(search))
        .route("/v1/admin/reload-snapshots", post(reload_snapshots))
        .layer(middleware::from_fn_with_state(state.clone(), guard))
        .layer(CompressionLayer::new())
        .layer(CorsLayer::permissive())
        .layer(RequestBodyLimitLayer::new(1024 * 1024))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::REQUEST_TIMEOUT,
            timeout,
        ))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}

async fn guard(
    State(state): State<AppState>,
    request: axum::http::Request<Body>,
    next: Next,
) -> Response {
    let path = request.uri().path().to_string();
    let route = route_label(&path);
    if !exempt_path(&path)
        && let Some(expected) = configured_token(&state.config.client_api_token)
    {
        let allowed =
            presented_token(request.headers()).is_some_and(|token| tokens_match(&token, expected));
        if !allowed {
            state.metrics.record_http(&route, 401);
            return error_response(StatusCode::UNAUTHORIZED, "client token required");
        }
    }
    if !exempt_path(&path) {
        let ip = client_ip(&request);
        if !state.limiter.allow(
            &ip,
            state.config.rate_limit_rps,
            state.config.rate_limit_burst,
        ) {
            state.metrics.record_http(&route, 429);
            return rate_limited();
        }
    }
    let response = next.run(request).await;
    state
        .metrics
        .record_http(&route, response.status().as_u16());
    response
}

async fn healthz() -> Response {
    json_status(StatusCode::OK, r#"{"status":"ok"}"#)
}

async fn readyz() -> Response {
    json_status(StatusCode::OK, r#"{"status":"ready"}"#)
}

async fn metrics(State(state): State<AppState>) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(
            header::CONTENT_TYPE,
            "text/plain; version=0.0.4; charset=utf-8",
        )
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(state.metrics.render()))
        .unwrap_or_else(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "metrics"))
}

#[derive(Debug, Deserialize, Default)]
struct AnalyticsQuery {
    rich: Option<bool>,
    role: Option<String>,
    queue: Option<String>,
    rank: Option<String>,
    opponent: Option<u32>,
}

async fn meta(
    State(state): State<AppState>,
    Query(query): Query<AnalyticsQuery>,
    headers: HeaderMap,
) -> Response {
    let rich = query.rich.unwrap_or(false);
    let hit = state.snapshots.load().meta(
        parse_queue(query.queue.as_deref()),
        parse_bucket(query.rank.as_deref()),
        rich,
    );
    serve_snapshot(&state, hit, &headers)
}

async fn builds(
    State(state): State<AppState>,
    Path(champion_id): Path<u32>,
    Query(query): Query<AnalyticsQuery>,
    headers: HeaderMap,
) -> Response {
    let rich = query.rich.unwrap_or(false);
    let hit = state.snapshots.load().build(
        champion_id,
        parse_role(query.role.as_deref()),
        parse_queue(query.queue.as_deref()),
        parse_bucket(query.rank.as_deref()),
        query.opponent,
        rich,
    );
    serve_snapshot(&state, hit, &headers)
}

async fn matchups(
    State(state): State<AppState>,
    Path(champion_id): Path<u32>,
    Query(query): Query<AnalyticsQuery>,
    headers: HeaderMap,
) -> Response {
    let rich = query.rich.unwrap_or(false);
    let hit = state.snapshots.load().matchup(
        champion_id,
        parse_role(query.role.as_deref()),
        parse_queue(query.queue.as_deref()),
        parse_bucket(query.rank.as_deref()),
        rich,
    );
    serve_snapshot(&state, hit, &headers)
}

async fn draft_matrix(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let hit = state.snapshots.load().matrix();
    serve_snapshot(&state, hit, &headers)
}

fn serve_snapshot(state: &AppState, hit: Option<SnapshotHit>, headers: &HeaderMap) -> Response {
    let Some(hit) = hit else {
        return error_response(StatusCode::NOT_FOUND, "snapshot miss");
    };
    respond(
        state,
        CachedBody {
            status: StatusCode::OK,
            body: hit.bytes,
            etag: &hit.etag,
            cache_control: CACHE_CONTROL_ANALYTICS,
            x_cache: "HIT",
            headers,
            fallback: hit.fallback,
            matchup: Some(hit.matchup_specific),
        },
    )
}

#[derive(Debug, Deserialize, Default)]
struct ProfileQuery {
    refresh: Option<bool>,
    game: Option<String>,
}

async fn profile(
    State(state): State<AppState>,
    Path((region, game_name, tag_line)): Path<(String, String, String)>,
    Query(query): Query<ProfileQuery>,
    headers: HeaderMap,
) -> Response {
    let region = Region::normalize(&region);
    let game = parse_game(query.game.as_deref());
    let refresh = query.refresh.unwrap_or(false);
    let key = profile_key(region, game, &game_name, &tag_line);
    let riot_id = RiotId::new(game_name, tag_line, region);
    if refresh
        && state
            .cache
            .manual_refresh_blocked(&key, state.config.profile_refresh_cooldown)
        && let Some(entry) = usable_profile(&state, &key).await
    {
        return respond_entry(&state, &entry, "COOLDOWN", &headers);
    }
    if !refresh && let Some(entry) = usable_profile(&state, &key).await {
        if entry.freshness() == Freshness::Fresh {
            return respond_entry(&state, &entry, "HIT", &headers);
        }
        spawn_profile_refresh(state.clone(), key, riot_id, game);
        return respond_entry(&state, &entry, "STALE", &headers);
    }
    match load_profile(&state, &key, riot_id, game, refresh).await {
        Ok((entry, label)) => respond_entry(&state, &entry, label, &headers),
        Err(err) => {
            if let Some(entry) = usable_profile(&state, &key).await {
                return respond_entry(&state, &entry, "STALE", &headers);
            }
            error_response(status_from(err.status), &err.message)
        }
    }
}

fn spawn_profile_refresh(state: AppState, key: String, riot_id: RiotId, game: GameId) {
    if !state.cache.try_begin_refresh(&key) {
        return;
    }
    tokio::spawn(async move {
        let _ = load_profile(&state, &key, riot_id, game, false).await;
        state.cache.end_refresh(&key);
    });
}

async fn load_profile(
    state: &AppState,
    key: &str,
    riot_id: RiotId,
    game: GameId,
    refresh: bool,
) -> Result<(Arc<CacheEntry>, &'static str), FlightError> {
    let state_leader = state.clone();
    let key_owned = key.to_string();
    state
        .cache
        .singleflight(key, move || async move {
            let profile = state_leader
                .riot
                .fetch_profile(state_leader.store.as_ref(), &riot_id, game)
                .await?;
            let bytes = serde_json::to_vec(&profile)
                .map_err(|err| FlightError::unavailable(err.to_string()))?;
            let entry = CacheEntry::new(
                bytes,
                CACHE_CONTROL_PROFILE,
                state_leader.config.profile_fresh,
                state_leader.config.profile_swr,
                200,
            );
            state_leader
                .cache
                .insert_profile(key_owned.clone(), Arc::clone(&entry))
                .await;
            let _ = state_leader
                .store
                .put_cached_profile(&key_owned, &entry)
                .await;
            if refresh {
                state_leader.cache.mark_manual_refresh(&key_owned);
            }
            Ok(entry)
        })
        .await
}

async fn usable_profile(state: &AppState, key: &str) -> Option<Arc<CacheEntry>> {
    if let Some(entry) = state.cache.profile(key).await {
        return Some(entry);
    }
    match state.store.get_cached_profile(key).await {
        Ok(Some(entry)) => {
            state
                .cache
                .insert_profile(key.to_string(), Arc::clone(&entry))
                .await;
            Some(entry)
        }
        _ => None,
    }
}

#[derive(Debug, Deserialize, Default)]
struct MatchQuery {
    focus: Option<u32>,
}

async fn match_detail(
    State(state): State<AppState>,
    Path((region, match_id)): Path<(String, String)>,
    Query(query): Query<MatchQuery>,
    headers: HeaderMap,
) -> Response {
    let region = Region::normalize(&region);
    let key = format!("match:{match_id}");
    if let Some(entry) = state.cache.match_entry(&key).await {
        return respond_entry(&state, &entry, "HIT", &headers);
    }
    if let Ok(Some(archived)) = state.store.get_archived_match(&match_id).await
        && archived.kind == "lol"
    {
        let entry = CacheEntry::new(
            archived.body,
            CACHE_CONTROL_MATCH,
            Duration::from_secs(365 * 24 * 60 * 60),
            Duration::ZERO,
            200,
        );
        state.cache.insert_match(key, Arc::clone(&entry)).await;
        return respond_entry(&state, &entry, "L2", &headers);
    }
    let focus = u8::try_from(query.focus.unwrap_or(1).clamp(1, 10)).unwrap_or(1);
    let state_leader = state.clone();
    let key_owned = key.clone();
    let match_owned = match_id.clone();
    match state
        .cache
        .singleflight(&key, move || async move {
            let prepared = state_leader
                .riot
                .fetch_lol_match(state_leader.store.as_ref(), region, &match_owned, focus)
                .await?;
            let entry = CacheEntry::new(
                prepared.body,
                CACHE_CONTROL_MATCH,
                Duration::from_secs(365 * 24 * 60 * 60),
                Duration::ZERO,
                200,
            );
            state_leader
                .cache
                .insert_match(key_owned, Arc::clone(&entry))
                .await;
            Ok(entry)
        })
        .await
    {
        Ok((entry, label)) => respond_entry(&state, &entry, label, &headers),
        Err(err) => {
            if let Ok(Some(archived)) = state.store.get_archived_match(&match_id).await
                && archived.kind == "lol"
            {
                let entry = CacheEntry::new(
                    archived.body,
                    CACHE_CONTROL_MATCH,
                    Duration::from_secs(365 * 24 * 60 * 60),
                    Duration::ZERO,
                    200,
                );
                return respond_entry(&state, &entry, "STALE", &headers);
            }
            error_response(status_from(err.status), &err.message)
        }
    }
}

async fn live(
    State(state): State<AppState>,
    Path((region, game_name, tag_line)): Path<(String, String, String)>,
    headers: HeaderMap,
) -> Response {
    let region = Region::normalize(&region);
    let riot_id = RiotId::new(game_name, tag_line, region);
    if let Ok(Some(found)) = state
        .store
        .find_directory(region.platform_id(), &riot_id.game_name, &riot_id.tag_line)
        .await
        && let Some(entry) = state.cache.live_for_puuid(&found.puuid).await
    {
        return respond_entry(&state, &entry, "HIT", &headers);
    }
    let flight_key = format!(
        "live:{}:{}:{}",
        region.platform_id(),
        riot_id.game_name.to_ascii_lowercase(),
        riot_id.tag_line.to_ascii_lowercase()
    );
    let state_leader = state.clone();
    let riot_for_flight = riot_id.clone();
    match state
        .cache
        .singleflight(&flight_key, move || async move {
            match state_leader
                .riot
                .fetch_live(state_leader.store.as_ref(), &riot_for_flight)
                .await?
            {
                Some(fetched) => {
                    let created = CacheEntry::new(
                        fetched.body,
                        CACHE_CONTROL_LIVE,
                        state_leader.config.live_positive_ttl,
                        Duration::ZERO,
                        200,
                    );
                    let entry = CacheEntry::with_game_id(&created, fetched.game_id.clone());
                    state_leader
                        .cache
                        .insert_live_game(&fetched.game_id, &fetched.puuids, Arc::clone(&entry))
                        .await;
                    Ok(entry)
                }
                None => {
                    let entry = CacheEntry::new(
                        Bytes::from(r#"{"error":"not in game"}"#),
                        CACHE_CONTROL_LIVE,
                        state_leader.config.live_negative_ttl,
                        Duration::ZERO,
                        404,
                    );
                    if let Ok(Some(found)) = state_leader
                        .store
                        .find_directory(
                            riot_for_flight.region.platform_id(),
                            &riot_for_flight.game_name,
                            &riot_for_flight.tag_line,
                        )
                        .await
                    {
                        state_leader
                            .cache
                            .insert_live_negative(&found.puuid, Arc::clone(&entry))
                            .await;
                    }
                    Ok(entry)
                }
            }
        })
        .await
    {
        Ok((entry, label)) => respond_entry(&state, &entry, label, &headers),
        Err(err) => error_response(status_from(err.status), &err.message),
    }
}

#[derive(Debug, Deserialize, Default)]
struct SearchQuery {
    q: Option<String>,
    region: Option<String>,
    limit: Option<usize>,
}

#[derive(serde::Serialize)]
struct SearchHit {
    game_name: String,
    tag_line: String,
    region: String,
    puuid: String,
}

async fn search(
    State(state): State<AppState>,
    Query(query): Query<SearchQuery>,
    headers: HeaderMap,
) -> Response {
    let region = query
        .region
        .as_deref()
        .map(|value| Region::normalize(value).platform_id().to_string());
    let hits = state
        .store
        .search_directory(
            region.as_deref(),
            query.q.as_deref().unwrap_or(""),
            query.limit.unwrap_or(20),
        )
        .await
        .unwrap_or_default();
    let body = serde_json::to_vec(
        &hits
            .into_iter()
            .map(|hit| SearchHit {
                game_name: hit.game_name,
                tag_line: hit.tag_line,
                region: hit.region,
                puuid: hit.puuid,
            })
            .collect::<Vec<_>>(),
    )
    .unwrap_or_else(|_| b"[]".to_vec());
    let entry = CacheEntry::new(
        body,
        CACHE_CONTROL_SEARCH,
        Duration::from_secs(120),
        Duration::ZERO,
        200,
    );
    respond_entry(&state, &entry, "HIT", &headers)
}

async fn reload_snapshots(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let Some(expected) = configured_token(&state.config.admin_token) else {
        return error_response(StatusCode::UNAUTHORIZED, "admin token is not configured");
    };
    if !admin_authorized(&headers, expected) {
        return error_response(StatusCode::UNAUTHORIZED, "admin token rejected");
    }
    match state.snapshots.reload().await {
        Ok(outcome) => {
            if outcome.changed {
                state.metrics.record_reload();
            }
            let body = serde_json::json!({
                "reloaded": true,
                "changed": outcome.changed,
                "patch": outcome.patch,
                "reloaded_at": chrono::Utc::now().timestamp(),
            });
            Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::CACHE_CONTROL, "no-store")
                .body(Body::from(body.to_string()))
                .unwrap_or_else(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "reload"))
        }
        Err(err) => error_response(StatusCode::INTERNAL_SERVER_ERROR, &err.to_string()),
    }
}

fn respond_entry(
    state: &AppState,
    entry: &CacheEntry,
    x_cache: &str,
    headers: &HeaderMap,
) -> Response {
    respond(
        state,
        CachedBody {
            status: StatusCode::from_u16(entry.status).unwrap_or(StatusCode::OK),
            body: entry.body.clone(),
            etag: &entry.etag,
            cache_control: entry.cache_control,
            x_cache,
            headers,
            fallback: None,
            matchup: None,
        },
    )
}

struct CachedBody<'a> {
    status: StatusCode,
    body: Bytes,
    etag: &'a str,
    cache_control: &'static str,
    x_cache: &'a str,
    headers: &'a HeaderMap,
    fallback: Option<RankBucket>,
    matchup: Option<bool>,
}

fn respond(state: &AppState, cached: CachedBody<'_>) -> Response {
    let CachedBody {
        status,
        body,
        etag,
        cache_control,
        x_cache,
        headers,
        fallback,
        matchup,
    } = cached;
    state.metrics.record_cache(x_cache);
    if headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| etag_matches(value, etag))
    {
        return not_modified(etag, cache_control, x_cache, fallback, matchup);
    }
    let mut builder = Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, cache_control)
        .header("x-cache", x_cache);
    if let Some(bucket) = fallback {
        builder = builder.header("x-yumyum-fallback", bucket.as_slug());
    }
    if let Some(matchup) = matchup {
        builder = builder.header("x-yumyum-matchup", if matchup { "true" } else { "false" });
    }
    builder
        .body(Body::from(body))
        .unwrap_or_else(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "encode"))
}

fn not_modified(
    etag: &str,
    cache_control: &str,
    x_cache: &str,
    fallback: Option<RankBucket>,
    matchup: Option<bool>,
) -> Response {
    let mut builder = Response::builder()
        .status(StatusCode::NOT_MODIFIED)
        .header(header::ETAG, etag)
        .header(header::CACHE_CONTROL, cache_control)
        .header("x-cache", x_cache);
    if let Some(bucket) = fallback {
        builder = builder.header("x-yumyum-fallback", bucket.as_slug());
    }
    if let Some(matchup) = matchup {
        builder = builder.header("x-yumyum-matchup", if matchup { "true" } else { "false" });
    }
    builder
        .body(Body::empty())
        .unwrap_or_else(|_| error_response(StatusCode::INTERNAL_SERVER_ERROR, "encode"))
}

fn error_response(status: StatusCode, message: &str) -> Response {
    let body = serde_json::json!({ "error": message }).to_string();
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .unwrap_or_else(|_| Response::new(Body::from(message.to_string())))
}

fn rate_limited() -> Response {
    Response::builder()
        .status(StatusCode::TOO_MANY_REQUESTS)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::RETRY_AFTER, "1")
        .body(Body::from(r#"{"error":"rate limit exceeded"}"#))
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

fn json_status(status: StatusCode, body: &'static str) -> Response {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from(body))
        .unwrap_or_else(|_| Response::new(Body::from(body)))
}

fn status_from(status: u16) -> StatusCode {
    StatusCode::from_u16(status).unwrap_or(StatusCode::SERVICE_UNAVAILABLE)
}

fn profile_key(region: Region, game: GameId, game_name: &str, tag_line: &str) -> String {
    format!(
        "profile:{}:{}:{}:{}",
        region.platform_id(),
        game.as_str(),
        game_name.trim().to_ascii_lowercase(),
        tag_line.trim().to_ascii_lowercase()
    )
}

fn parse_game(raw: Option<&str>) -> GameId {
    match raw.unwrap_or("lol").trim().to_ascii_lowercase().as_str() {
        "tft" => GameId::Tft,
        _ => GameId::Lol,
    }
}

fn parse_role(raw: Option<&str>) -> Role {
    match raw.unwrap_or("mid").trim().to_ascii_lowercase().as_str() {
        "top" => Role::Top,
        "jungle" | "jng" | "jg" => Role::Jungle,
        "mid" | "middle" => Role::Mid,
        "adc" | "bot" | "bottom" => Role::Adc,
        "support" | "sup" | "utility" => Role::Support,
        "all" => Role::All,
        other => Role::from_riot_str(other),
    }
}

fn parse_queue(raw: Option<&str>) -> QueueType {
    match raw
        .unwrap_or("ranked_solo")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "ranked_solo" | "ranked_solo_5x5" | "solo" | "420" => QueueType::RankedSolo,
        "ranked_flex" | "flex" | "440" => QueueType::RankedFlex,
        "aram" | "450" => QueueType::Aram,
        "normal" | "400" => QueueType::NormalDraft,
        other => other
            .parse::<u32>()
            .map(QueueType::from_queue_id)
            .unwrap_or(QueueType::RankedSolo),
    }
}

fn parse_bucket(raw: Option<&str>) -> RankBucket {
    let Some(raw) = raw else {
        return RankBucket::EmeraldPlus;
    };
    if let Some(bucket) = RankBucket::parse_slug(raw) {
        return bucket;
    }
    raw.trim()
        .parse::<u8>()
        .map(RankBucket::from_u8)
        .unwrap_or(RankBucket::EmeraldPlus)
}
