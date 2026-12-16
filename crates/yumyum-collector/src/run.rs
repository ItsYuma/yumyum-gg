//! Seed, walk, and export. Each regional routing cluster runs its own worker so
//! Europe, Asia, and Americas saturate their independent Riot rate limits.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use reqwest::StatusCode;
use serde_json::Value;
use yumyum_core::{ChampionCatalog, Region, patch_family};

use crate::Args;
use crate::aggregate::{AnalyticsAggregator, PairTotals};
use crate::export::{self, write_bytes};
use crate::items::{ItemClassifier, champions_from_ddragon};
use crate::limit::{RouteLimiter, retry_after, route_from_url};
use crate::parse::{self, ClassifyError, LeagueIdentity, SkipReason};
use crate::store::Checkpoint;
use crate::timeline::{apply_timeline, timeline_selected};

const VERSIONS_URL: &str = "https://ddragon.leagueoflegends.com/api/versions.json";
const DIVISIONS: &[&str] = &["I", "II", "III", "IV"];
const MIN_UNEXPANDED_BEFORE_SEED: u32 = 200;
const SEED_MAX_PAGES: u32 = 2;
const MATCH_LOOKBACK_SECS: i64 = 14 * 24 * 60 * 60;

pub async fn run(args: Args) -> Result<()> {
    let db = Checkpoint::open(&args.db)?;
    if args.export_only {
        let patch = args
            .patch
            .clone()
            .or(db.meta("patch")?)
            .unwrap_or_else(|| "unknown".to_string());
        let regions = args
            .regions
            .clone()
            .or(db.meta("regions")?.map(|value| split_csv(&value)))
            .unwrap_or_default();
        let totals = db.load_totals()?;
        return publish(&args, &db, &patch, &regions, &totals);
    }

    let key = std::env::var("RIOT_API_KEY").context(
        "Set RIOT_API_KEY to a Riot development key. The collector reads it from the environment and does not store it",
    )?;
    let key = key.trim().to_string();
    if key.is_empty() {
        bail!("RIOT_API_KEY is empty");
    }

    let regions = args
        .regions
        .clone()
        .unwrap_or_else(|| vec!["euw1".to_string()]);
    let parsed_regions = regions
        .iter()
        .map(|region| parse_region(region))
        .collect::<Result<Vec<_>>>()?;
    let tiers = args
        .tiers
        .clone()
        .unwrap_or_else(|| vec!["EMERALD".into(), "DIAMOND".into(), "MASTER".into()]);
    for tier in &tiers {
        normalize_tier(tier)?;
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .connect_timeout(Duration::from_secs(8))
        .user_agent("YumYum.gg-collector/0.1")
        .build()
        .context("build http client")?;
    let mut riot = Riot::new(client.clone(), key);

    let patch = if let Some(patch) = &args.patch {
        patch_family(patch)
    } else if let Some(saved) = db.meta("patch")? {
        saved
    } else {
        patch_family(&latest_patch(&client).await?)
    };
    if patch.is_empty() {
        bail!("could not determine a patch");
    }
    db.set_meta("patch", &patch)?;
    db.set_meta("regions", &regions.join(","))?;
    let (items, _) = ensure_catalogs(&client, &db).await;

    let already = db.collected_matches()?;
    println!(
        "yumyum-collector: patch {patch}, target {}, queues {}, regions {}, already {already} matches",
        args.target_matches,
        args.queues
            .iter()
            .map(u32::to_string)
            .collect::<Vec<_>>()
            .join(","),
        regions.join(","),
    );

    if already < args.target_matches {
        for region in &parsed_regions {
            let unexpanded = db.unexpanded_puuids_for_region(region.platform_id())?;
            if unexpanded >= MIN_UNEXPANDED_BEFORE_SEED {
                println!(
                    "yumyum-collector: {} already has {unexpanded} queued players; skipping re-seed",
                    region.platform_id()
                );
                continue;
            }
            seed_region(&mut riot, &db, *region, &tiers).await?;
        }
        let shared_db = Arc::new(Mutex::new(db));
        walk_regions_concurrent(
            client.clone(),
            riot.key.clone(),
            Arc::clone(&shared_db),
            &parsed_regions,
            &patch,
            args.target_matches,
            &args.queues,
            args.timeline_sample_rate,
            Arc::new(items),
        )
        .await?;
        let db = Arc::try_unwrap(shared_db)
            .map_err(|_| anyhow::anyhow!("collector db still held by worker"))?
            .into_inner()
            .unwrap_or_else(|err| err.into_inner());
        let totals = db.load_totals()?;
        return publish(&args, &db, &patch, &regions, &totals);
    }

    let totals = db.load_totals()?;
    publish(&args, &db, &patch, &regions, &totals)
}

fn publish(
    args: &Args,
    db: &Checkpoint,
    patch: &str,
    regions: &[String],
    totals: &PairTotals,
) -> Result<()> {
    let generated = unix_now();
    let matrix = totals.to_matrix(patch, regions, args.min_pair_games, generated);
    let bytes = if args
        .out
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gz"))
    {
        matrix.to_gzip_bytes().context("gzip draft matrix")?
    } else {
        serde_json::to_vec(&matrix).context("encode draft matrix")?
    };
    write_bytes(&args.out, &bytes)?;
    println!(
        "yumyum-collector: wrote {} (patch {}, {} matches, {} ally pairs, {} enemy pairs)",
        args.out.display(),
        matrix.patch,
        matrix.matches_analyzed,
        matrix.ally_pairs.len(),
        matrix.enemy_pairs.len()
    );
    let Some(dir) = &args.export_dir else {
        return Ok(());
    };
    let (items, champions) = catalogs_from_db(db)
        .unwrap_or_else(|| (ItemClassifier::fallback(), ChampionCatalog::default()));
    let games = db.load_rich_matches()?;
    let mut aggregator = AnalyticsAggregator::new(args.min_build_games, args.min_pair_games);
    for game in &games {
        aggregator.push(game);
    }
    let bundle = aggregator.finish(patch, regions, generated, &champions, &items);
    export::write_bundle(dir, &matrix, &bundle)?;
    println!(
        "yumyum-collector: wrote analytics in {} ({} meta slices, {} builds, {} matchup cards, {} timeline matches)",
        dir.display(),
        bundle.meta.buckets.len(),
        bundle.builds.entries.len(),
        bundle.matchups.entries.len(),
        bundle.builds.timeline_matches_analyzed
    );
    Ok(())
}

fn catalogs_from_db(db: &Checkpoint) -> Option<(ItemClassifier, ChampionCatalog)> {
    let items = db.meta("item_json").ok()??;
    let champions = db.meta("champion_json").ok()??;
    let classifier = ItemClassifier::from_ddragon_json(&items).ok()?;
    let catalog = champions_from_ddragon(&champions).ok()?;
    Some((classifier, catalog))
}

async fn ensure_catalogs(
    client: &reqwest::Client,
    db: &Checkpoint,
) -> (ItemClassifier, ChampionCatalog) {
    if let Some(cached) = catalogs_from_db(db) {
        return cached;
    }
    match fetch_catalogs(client).await {
        Ok((version, items_raw, champions_raw)) => {
            let _ = db.set_meta("ddragon_version", &version);
            let _ = db.set_meta("item_json", &items_raw);
            let _ = db.set_meta("champion_json", &champions_raw);
            match (
                ItemClassifier::from_ddragon_json(&items_raw),
                champions_from_ddragon(&champions_raw),
            ) {
                (Ok(items), Ok(champions)) => (items, champions),
                _ => {
                    eprintln!(
                        "yumyum-collector: Data Dragon payload could not be parsed; using item heuristics"
                    );
                    (ItemClassifier::fallback(), ChampionCatalog::default())
                }
            }
        }
        Err(err) => {
            eprintln!("yumyum-collector: Data Dragon unavailable ({err:#}); using item heuristics");
            (ItemClassifier::fallback(), ChampionCatalog::default())
        }
    }
}

async fn fetch_catalogs(client: &reqwest::Client) -> Result<(String, String, String)> {
    let version = latest_patch(client).await?;
    let items = client
        .get(format!(
            "https://ddragon.leagueoflegends.com/cdn/{version}/data/en_US/item.json"
        ))
        .send()
        .await
        .context("fetch Data Dragon items")?
        .error_for_status()
        .context("Data Dragon items status")?
        .text()
        .await
        .context("read Data Dragon items")?;
    let champions = client
        .get(format!(
            "https://ddragon.leagueoflegends.com/cdn/{version}/data/en_US/champion.json"
        ))
        .send()
        .await
        .context("fetch Data Dragon champions")?
        .error_for_status()
        .context("Data Dragon champions status")?
        .text()
        .await
        .context("read Data Dragon champions")?;
    Ok((version, items, champions))
}

fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

async fn latest_patch(client: &reqwest::Client) -> Result<String> {
    let versions: Vec<String> = client
        .get(VERSIONS_URL)
        .send()
        .await
        .context("fetch Data Dragon versions")?
        .error_for_status()
        .context("Data Dragon versions status")?
        .json()
        .await
        .context("decode Data Dragon versions")?;
    versions
        .into_iter()
        .next()
        .context("Data Dragon versions.json was empty")
}

async fn seed_region(
    riot: &mut Riot,
    db: &Checkpoint,
    region: Region,
    tiers: &[String],
) -> Result<()> {
    for tier in tiers {
        let tier = normalize_tier(tier)?;
        if is_apex(&tier) {
            let url = format!(
                "{}/lol/league/v4/{}/by-queue/RANKED_SOLO_5x5",
                platform_base(region),
                apex_path(&tier)
            );
            ingest_league_page(riot, db, region, &url, &tier).await?;
            continue;
        }
        for division in DIVISIONS {
            let mut page = 1;
            loop {
                if page > SEED_MAX_PAGES {
                    break;
                }
                let url = format!(
                    "{}/lol/league/v4/entries/RANKED_SOLO_5x5/{tier}/{division}?page={page}",
                    platform_base(region)
                );
                let count = ingest_league_page(riot, db, region, &url, &tier).await?;
                if count < 205 {
                    break;
                }
                page += 1;
            }
        }
    }
    Ok(())
}

async fn ingest_league_page(
    riot: &mut Riot,
    db: &Checkpoint,
    region: Region,
    url: &str,
    tier: &str,
) -> Result<usize> {
    let body = riot.get_text(url).await?;
    if body.is_empty() {
        return Ok(0);
    }
    let value: Value = serde_json::from_str(&body).with_context(|| format!("decode {url}"))?;
    let entries = parse::entry_list(&value);
    let mut count = 0;
    for entry in entries {
        count += 1;
        match parse::league_identity(entry) {
            Some(LeagueIdentity::Puuid(puuid)) => {
                db.enqueue_puuid_with_tier(&puuid, region.platform_id(), tier)?
            }
            Some(LeagueIdentity::SummonerId(summoner_id)) => {
                if let Some(puuid) = summoner_puuid(riot, region, &summoner_id).await? {
                    db.enqueue_puuid_with_tier(&puuid, region.platform_id(), tier)?;
                }
            }
            None => {}
        }
    }
    Ok(count)
}

async fn summoner_puuid(
    riot: &mut Riot,
    region: Region,
    summoner_id: &str,
) -> Result<Option<String>> {
    let url = format!(
        "{}/lol/summoner/v4/summoners/{}",
        platform_base(region),
        urlencoding::encode(summoner_id)
    );
    let body = riot.get_text(&url).await?;
    if body.is_empty() {
        return Ok(None);
    }
    let value: Value = serde_json::from_str(&body).context("decode summoner")?;
    Ok(value
        .get("puuid")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|puuid| !puuid.is_empty())
        .map(str::to_string))
}

#[allow(clippy::too_many_arguments)]
async fn walk_regions_concurrent(
    client: reqwest::Client,
    key: String,
    db: Arc<Mutex<Checkpoint>>,
    parsed_regions: &[Region],
    patch: &str,
    target: u32,
    queues: &[u32],
    timeline_sample_rate: f32,
    items: Arc<ItemClassifier>,
) -> Result<()> {
    let started = Instant::now();
    let baseline = lock_db(&db).collected_matches()?;
    let collected = Arc::new(AtomicU32::new(baseline));
    let last_logged = Arc::new(AtomicU32::new(baseline));
    let stop = Arc::new(AtomicBool::new(false));
    let start_time = unix_now().saturating_sub(MATCH_LOOKBACK_SECS).max(0);

    let stop_signal = Arc::clone(&stop);
    let signal_task = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            eprintln!(
                "yumyum-collector: Ctrl+C received; finishing in-flight match and exporting snapshots..."
            );
            stop_signal.store(true, Ordering::SeqCst);
        }
    });

    // Group platform regions by Riot regional routing cluster (`europe`, `asia`, `americas`, `sea`).
    // Each cluster has its own independent Riot rate limit, so running one worker per cluster
    // scales throughput linearly with the number of clusters.
    let mut clusters: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
    for region in parsed_regions {
        clusters
            .entry(region.regional_routing())
            .or_default()
            .push(region.platform_id().to_string());
    }

    let mut handles = Vec::with_capacity(clusters.len());
    for (cluster, cluster_regions) in clusters {
        let mut riot = Riot::new(client.clone(), key.clone());
        let db = Arc::clone(&db);
        let collected = Arc::clone(&collected);
        let last_logged = Arc::clone(&last_logged);
        let stop = Arc::clone(&stop);
        let patch = patch.to_string();
        let queues = queues.to_vec();
        let items = Arc::clone(&items);
        handles.push(tokio::spawn(async move {
            walk_cluster(
                cluster,
                &cluster_regions,
                &mut riot,
                &db,
                &patch,
                target,
                baseline,
                started,
                start_time,
                &queues,
                timeline_sample_rate,
                &items,
                &collected,
                &last_logged,
                &stop,
            )
            .await
        }));
    }

    let mut first_error = None;
    for handle in handles {
        match handle.await {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                stop.store(true, Ordering::SeqCst);
                if first_error.is_none() {
                    first_error = Some(err);
                }
            }
            Err(err) => {
                stop.store(true, Ordering::SeqCst);
                if first_error.is_none() {
                    first_error = Some(anyhow::anyhow!("worker task failed: {err}"));
                }
            }
        }
    }
    signal_task.abort();
    if let Some(err) = first_error {
        return Err(err);
    }

    let final_collected = collected.load(Ordering::Acquire);
    if final_collected > baseline {
        log_progress(final_collected, target, baseline, started);
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn walk_cluster(
    cluster: &'static str,
    cluster_regions: &[String],
    riot: &mut Riot,
    db: &Arc<Mutex<Checkpoint>>,
    patch: &str,
    target: u32,
    baseline: u32,
    started: Instant,
    start_time: i64,
    queues: &[u32],
    timeline_sample_rate: f32,
    items: &ItemClassifier,
    collected: &Arc<AtomicU32>,
    last_logged: &Arc<AtomicU32>,
    stop: &Arc<AtomicBool>,
) -> Result<()> {
    while !stop.load(Ordering::Acquire) && collected.load(Ordering::Acquire) < target {
        let next = lock_db(db).next_puuid_for_regions(cluster_regions)?;
        let Some((puuid, region_id)) = next else {
            println!("yumyum-collector: [{cluster}] stopped; no unexpanded players left");
            break;
        };
        let region = parse_region(&region_id)?;
        for &queue in queues {
            if stop.load(Ordering::Acquire) || collected.load(Ordering::Acquire) >= target {
                break;
            }
            let ids = match_ids(riot, region, &puuid, queue, start_time).await?;
            for match_id in ids {
                if stop.load(Ordering::Acquire) || collected.load(Ordering::Acquire) >= target {
                    break;
                }
                if lock_db(db).has_seen(&match_id)? {
                    continue;
                }
                match fetch_match(riot, region, &match_id, patch, queues).await? {
                    Fetch::Missing => lock_db(db).remember_skipped(&match_id)?,
                    Fetch::OldPatch => {
                        lock_db(db).remember_skipped(&match_id)?;
                        // Riot returns match IDs newest-first; once a match is from an
                        // older patch, every remaining match in this queue is older too.
                        break;
                    }
                    Fetch::Skipped => lock_db(db).remember_skipped(&match_id)?,
                    Fetch::Kept(mut game) => {
                        if timeline_selected(&match_id, timeline_sample_rate) {
                            let url = format!(
                                "{}/lol/match/v5/matches/{}/timeline",
                                regional_base(region),
                                urlencoding::encode(&match_id)
                            );
                            let body = riot.get_text(&url).await?;
                            if !body.is_empty()
                                && let Err(err) = apply_timeline(&mut game, &body, items)
                            {
                                eprintln!("yumyum-collector: timeline {match_id}: {err}");
                            }
                        }
                        lock_db(db).store_rich_match(&match_id, &game, region.platform_id())?;
                        let now_collected = collected.fetch_add(1, Ordering::AcqRel) + 1;
                        let prev_logged = last_logged.load(Ordering::Acquire);
                        if now_collected.saturating_sub(prev_logged) >= 25
                            && last_logged
                                .compare_exchange(
                                    prev_logged,
                                    now_collected,
                                    Ordering::AcqRel,
                                    Ordering::Relaxed,
                                )
                                .is_ok()
                        {
                            log_progress(now_collected, target, baseline, started);
                        }
                    }
                }
            }
        }
        lock_db(db).mark_expanded(&puuid)?;
    }
    Ok(())
}

fn lock_db(db: &Arc<Mutex<Checkpoint>>) -> std::sync::MutexGuard<'_, Checkpoint> {
    db.lock().unwrap_or_else(|err| err.into_inner())
}

enum Fetch {
    Missing,
    OldPatch,
    Skipped,
    Kept(crate::parse::RichMatch),
}

async fn match_ids(
    riot: &mut Riot,
    region: Region,
    puuid: &str,
    queue: u32,
    start_time: i64,
) -> Result<Vec<String>> {
    let url = format!(
        "{}/lol/match/v5/matches/by-puuid/{}/ids?queue={queue}&startTime={start_time}&start=0&count=20",
        regional_base(region),
        urlencoding::encode(puuid)
    );
    let body = riot.get_text(&url).await?;
    if body.is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(&body).context("decode match ids")
}

async fn fetch_match(
    riot: &mut Riot,
    region: Region,
    match_id: &str,
    patch: &str,
    queues: &[u32],
) -> Result<Fetch> {
    let url = format!(
        "{}/lol/match/v5/matches/{}",
        regional_base(region),
        urlencoding::encode(match_id)
    );
    let body = riot.get_text(&url).await?;
    if body.is_empty() {
        return Ok(Fetch::Missing);
    }
    match parse::parse_rich_match(&body, patch, queues) {
        Ok(game) => Ok(Fetch::Kept(game)),
        Err(ClassifyError::Skip(SkipReason::Patch)) => Ok(Fetch::OldPatch),
        Err(ClassifyError::Skip(_)) => Ok(Fetch::Skipped),
        Err(ClassifyError::Parse(message)) => {
            eprintln!("yumyum-collector: skip {match_id}: {message}");
            Ok(Fetch::Skipped)
        }
    }
}

fn log_progress(collected: u32, target: u32, baseline: u32, started: Instant) {
    let elapsed = started.elapsed().as_secs().max(1);
    let added = collected.saturating_sub(baseline);
    let rate = added as f64 / elapsed as f64;
    let eta = if rate > 0.0 {
        format_duration((target.saturating_sub(collected) as f64 / rate) as u64)
    } else {
        "unknown".to_string()
    };
    println!(
        "yumyum-collector: {collected}/{target} matches, elapsed {}, eta {eta}",
        format_duration(elapsed)
    );
}

fn format_duration(total: u64) -> String {
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m {seconds}s")
    } else {
        format!("{seconds}s")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ResponseDisposition {
    Success,
    NotFound,
    RateLimited { retry_after: Duration },
    AuthRejected { status: StatusCode },
    ClientError { status: StatusCode },
    ServerError { status: StatusCode },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RetryAction {
    ReturnBody,
    ReturnEmpty,
    WaitAndRetry(Duration),
    RateLimitAndRetry(Duration),
    Fail(String),
}

/// Server-error attempts are counted separately from rate-limit waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum HttpRetryState {
    #[default]
    Ready,
    RetryingServerError {
        attempts: u32,
    },
}

fn classify_status(status: StatusCode, retry_after_header: Option<&str>) -> ResponseDisposition {
    if status == StatusCode::TOO_MANY_REQUESTS {
        ResponseDisposition::RateLimited {
            retry_after: retry_after(retry_after_header),
        }
    } else if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        ResponseDisposition::AuthRejected { status }
    } else if status == StatusCode::NOT_FOUND {
        ResponseDisposition::NotFound
    } else if status.is_server_error() {
        ResponseDisposition::ServerError { status }
    } else if status.is_success() {
        ResponseDisposition::Success
    } else {
        ResponseDisposition::ClientError { status }
    }
}

impl HttpRetryState {
    fn on_response(&mut self, disposition: ResponseDisposition, url: &str) -> RetryAction {
        match disposition {
            ResponseDisposition::Success => {
                *self = Self::Ready;
                RetryAction::ReturnBody
            }
            ResponseDisposition::NotFound => {
                *self = Self::Ready;
                RetryAction::ReturnEmpty
            }
            ResponseDisposition::RateLimited { retry_after } => {
                RetryAction::RateLimitAndRetry(retry_after)
            }
            ResponseDisposition::AuthRejected { status } => RetryAction::Fail(format!(
                "Riot rejected the API key ({status}). Generate a new key in the developer portal."
            )),
            ResponseDisposition::ServerError { status } => {
                let attempts = match *self {
                    Self::Ready => 1,
                    Self::RetryingServerError { attempts } => attempts.saturating_add(1),
                };
                if attempts >= 4 {
                    RetryAction::Fail(format!("Riot API returned {status} for {url}"))
                } else {
                    *self = Self::RetryingServerError { attempts };
                    RetryAction::WaitAndRetry(Duration::from_secs(u64::from(attempts)))
                }
            }
            ResponseDisposition::ClientError { status } => {
                RetryAction::Fail(format!("Riot API returned {status} for {url}"))
            }
        }
    }
}

struct Riot {
    client: reqwest::Client,
    key: String,
    limiter: RouteLimiter,
}

impl Riot {
    fn new(client: reqwest::Client, key: String) -> Self {
        Self {
            client,
            key,
            limiter: RouteLimiter::new(),
        }
    }

    async fn get_text(&mut self, url: &str) -> Result<String> {
        let (host, method) = route_from_url(url);
        let mut retry_state = HttpRetryState::Ready;
        loop {
            self.limiter.acquire(&host, &method).await;
            let response = self
                .client
                .get(url)
                .header("X-Riot-Token", &self.key)
                .send()
                .await
                .with_context(|| format!("request {url}"))?;
            let headers = response.headers();
            if let Some(limit) = headers
                .get("x-app-rate-limit")
                .and_then(|value| value.to_str().ok())
            {
                self.limiter.observe_app_limit(&host, limit);
            }
            if let Some(count) = headers
                .get("x-app-rate-limit-count")
                .and_then(|value| value.to_str().ok())
            {
                self.limiter.observe_app_count(&host, count);
            }
            if let Some(limit) = headers
                .get("x-method-rate-limit")
                .and_then(|value| value.to_str().ok())
            {
                self.limiter.observe_method_limit(&host, &method, limit);
            }
            if let Some(count) = headers
                .get("x-method-rate-limit-count")
                .and_then(|value| value.to_str().ok())
            {
                self.limiter.observe_method_count(&host, &method, count);
            }
            let retry_after_header = headers
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let disposition = classify_status(response.status(), retry_after_header.as_deref());
            match retry_state.on_response(disposition, url) {
                RetryAction::ReturnBody => {
                    return response.text().await.with_context(|| format!("read {url}"));
                }
                RetryAction::ReturnEmpty => return Ok(String::new()),
                RetryAction::WaitAndRetry(delay) => {
                    tokio::time::sleep(delay).await;
                }
                RetryAction::RateLimitAndRetry(delay) => {
                    eprintln!(
                        "yumyum-collector: rate limited on {host}/{method}, waiting {}s",
                        delay.as_secs()
                    );
                    self.limiter.penalize(&host, &method, delay).await;
                }
                RetryAction::Fail(message) => bail!("{message}"),
            }
        }
    }
}

fn platform_base(region: Region) -> String {
    format!("https://{}.api.riotgames.com", region.platform_id())
}

fn regional_base(region: Region) -> String {
    format!("https://{}.api.riotgames.com", region.regional_routing())
}

fn parse_region(raw: &str) -> Result<Region> {
    let trimmed = raw.trim();
    Region::ALL
        .iter()
        .copied()
        .find(|region| {
            region.platform_id().eq_ignore_ascii_case(trimmed)
                || region.short_label().eq_ignore_ascii_case(trimmed)
        })
        .with_context(|| format!("unknown region '{trimmed}'"))
}

fn normalize_tier(raw: &str) -> Result<String> {
    let tier = raw.trim().to_ascii_uppercase();
    match tier.as_str() {
        "IRON" | "BRONZE" | "SILVER" | "GOLD" | "PLATINUM" | "EMERALD" | "DIAMOND" | "MASTER"
        | "GRANDMASTER" | "CHALLENGER" => Ok(tier),
        _ => bail!("unknown tier '{raw}'"),
    }
}

fn is_apex(tier: &str) -> bool {
    matches!(tier, "MASTER" | "GRANDMASTER" | "CHALLENGER")
}

fn apex_path(tier: &str) -> &'static str {
    match tier {
        "GRANDMASTER" => "grandmasterleagues",
        "CHALLENGER" => "challengerleagues",
        _ => "masterleagues",
    }
}

fn split_csv(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://europe.api.riotgames.com/lol/match/v5/matches/EUW1_1";

    fn fail_message(action: RetryAction) -> String {
        match action {
            RetryAction::Fail(message) => message,
            other => panic!("expected failure, got {other:?}"),
        }
    }

    #[test]
    fn http_retry_classifies_statuses_and_backs_off_server_errors() {
        assert_eq!(
            classify_status(StatusCode::OK, None),
            ResponseDisposition::Success
        );
        assert_eq!(
            classify_status(StatusCode::NO_CONTENT, Some("9")),
            ResponseDisposition::Success
        );
        assert_eq!(
            classify_status(StatusCode::NOT_FOUND, None),
            ResponseDisposition::NotFound
        );
        assert_eq!(
            classify_status(StatusCode::TOO_MANY_REQUESTS, Some("8")),
            ResponseDisposition::RateLimited {
                retry_after: Duration::from_secs(8)
            }
        );
        assert_eq!(
            classify_status(StatusCode::TOO_MANY_REQUESTS, None),
            ResponseDisposition::RateLimited {
                retry_after: Duration::from_secs(1)
            }
        );
        assert_eq!(
            classify_status(StatusCode::TOO_MANY_REQUESTS, Some("nope")),
            ResponseDisposition::RateLimited {
                retry_after: Duration::from_secs(1)
            }
        );
        assert_eq!(
            classify_status(StatusCode::UNAUTHORIZED, None),
            ResponseDisposition::AuthRejected {
                status: StatusCode::UNAUTHORIZED
            }
        );
        assert_eq!(
            classify_status(StatusCode::FORBIDDEN, None),
            ResponseDisposition::AuthRejected {
                status: StatusCode::FORBIDDEN
            }
        );
        assert_eq!(
            classify_status(StatusCode::BAD_REQUEST, None),
            ResponseDisposition::ClientError {
                status: StatusCode::BAD_REQUEST
            }
        );
        for status in [
            StatusCode::INTERNAL_SERVER_ERROR,
            StatusCode::BAD_GATEWAY,
            StatusCode::SERVICE_UNAVAILABLE,
            StatusCode::GATEWAY_TIMEOUT,
        ] {
            assert_eq!(
                classify_status(status, Some("3")),
                ResponseDisposition::ServerError { status }
            );
        }

        let mut state = HttpRetryState::Ready;
        assert_eq!(
            state.on_response(ResponseDisposition::Success, URL),
            RetryAction::ReturnBody
        );
        assert_eq!(state, HttpRetryState::Ready);
        assert_eq!(
            state.on_response(ResponseDisposition::NotFound, URL),
            RetryAction::ReturnEmpty
        );
        assert_eq!(
            state.on_response(
                ResponseDisposition::RateLimited {
                    retry_after: Duration::from_secs(3)
                },
                URL
            ),
            RetryAction::RateLimitAndRetry(Duration::from_secs(3))
        );
        assert_eq!(state, HttpRetryState::Ready);

        let unauthorized = fail_message(state.on_response(
            ResponseDisposition::AuthRejected {
                status: StatusCode::UNAUTHORIZED,
            },
            URL,
        ));
        assert_eq!(
            unauthorized,
            format!(
                "Riot rejected the API key ({}). Generate a new key in the developer portal.",
                StatusCode::UNAUTHORIZED
            )
        );
        let forbidden = fail_message(state.on_response(
            ResponseDisposition::AuthRejected {
                status: StatusCode::FORBIDDEN,
            },
            URL,
        ));
        assert_eq!(
            forbidden,
            format!(
                "Riot rejected the API key ({}). Generate a new key in the developer portal.",
                StatusCode::FORBIDDEN
            )
        );

        let rejected = fail_message(state.on_response(
            ResponseDisposition::ClientError {
                status: StatusCode::BAD_REQUEST,
            },
            URL,
        ));
        assert_eq!(
            rejected,
            format!("Riot API returned {} for {URL}", StatusCode::BAD_REQUEST)
        );

        let mut retrying = HttpRetryState::Ready;
        for attempt in 1..=3 {
            assert_eq!(
                retrying.on_response(
                    ResponseDisposition::ServerError {
                        status: StatusCode::BAD_GATEWAY
                    },
                    URL
                ),
                RetryAction::WaitAndRetry(Duration::from_secs(attempt))
            );
            assert_eq!(
                retrying,
                HttpRetryState::RetryingServerError {
                    attempts: attempt as u32
                }
            );
        }
        assert_eq!(
            retrying.on_response(
                ResponseDisposition::RateLimited {
                    retry_after: Duration::from_secs(2)
                },
                URL
            ),
            RetryAction::RateLimitAndRetry(Duration::from_secs(2))
        );
        assert_eq!(
            retrying,
            HttpRetryState::RetryingServerError { attempts: 3 }
        );
        assert_eq!(
            fail_message(retrying.on_response(
                ResponseDisposition::ServerError {
                    status: StatusCode::SERVICE_UNAVAILABLE
                },
                URL
            )),
            format!(
                "Riot API returned {} for {URL}",
                StatusCode::SERVICE_UNAVAILABLE
            )
        );

        let mut recovered = HttpRetryState::RetryingServerError { attempts: 2 };
        assert_eq!(
            recovered.on_response(ResponseDisposition::Success, URL),
            RetryAction::ReturnBody
        );
        assert_eq!(recovered, HttpRetryState::Ready);
    }
}
