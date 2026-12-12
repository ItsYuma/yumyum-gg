//! Seed, walk, and export. Requests stay sequential so the rate limiter is the clock.

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use reqwest::StatusCode;
use serde_json::Value;
use yumyum_core::{Region, patch_family};

use crate::Args;
use crate::aggregate::PairTotals;
use crate::limit::{AppLimiter, retry_after};
use crate::parse::{self, ClassifyError, DraftRow, LeagueIdentity, SkipReason};
use crate::store::Checkpoint;

const VERSIONS_URL: &str = "https://ddragon.leagueoflegends.com/api/versions.json";
const DIVISIONS: &[&str] = &["I", "II", "III", "IV"];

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
        return write_matrix(&args, &patch, &regions, &totals);
    }

    let key = std::env::var("RIOT_API_KEY")
        .context("Set RIOT_API_KEY to a Riot development key. The collector reads it from the environment and does not store it")?;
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

    let already = db.collected_matches()?;
    println!(
        "yumyum-collector: patch {patch}, target {}, regions {}, already {already} matches",
        args.target_matches,
        regions.join(","),
    );

    if already < args.target_matches {
        for region in &parsed_regions {
            seed_region(&mut riot, &db, *region, &tiers).await?;
        }
        walk_players(&mut riot, &db, &patch, args.target_matches).await?;
    }

    let totals = db.load_totals()?;
    write_matrix(&args, &patch, &regions, &totals)
}

fn write_matrix(args: &Args, patch: &str, regions: &[String], totals: &PairTotals) -> Result<()> {
    let generated = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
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
    write_atomic(&args.out, &bytes)?;
    println!(
        "yumyum-collector: wrote {} (patch {}, {} matches, {} ally pairs, {} enemy pairs)",
        args.out.display(),
        matrix.patch,
        matrix.matches_analyzed,
        matrix.ally_pairs.len(),
        matrix.enemy_pairs.len()
    );
    Ok(())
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
            ingest_league_page(riot, db, region, &url).await?;
            continue;
        }
        for division in DIVISIONS {
            let mut page = 1;
            loop {
                if page > 20 {
                    break;
                }
                let url = format!(
                    "{}/lol/league/v4/entries/RANKED_SOLO_5x5/{tier}/{division}?page={page}",
                    platform_base(region)
                );
                let count = ingest_league_page(riot, db, region, &url).await?;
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
            Some(LeagueIdentity::Puuid(puuid)) => db.enqueue_puuid(&puuid, region.platform_id())?,
            Some(LeagueIdentity::SummonerId(summoner_id)) => {
                if let Some(puuid) = summoner_puuid(riot, region, &summoner_id).await? {
                    db.enqueue_puuid(&puuid, region.platform_id())?;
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

async fn walk_players(riot: &mut Riot, db: &Checkpoint, patch: &str, target: u32) -> Result<()> {
    let started = Instant::now();
    let baseline = db.collected_matches()?;
    let mut collected = baseline;
    let mut since_log = 0_u32;
    while collected < target {
        let Some((puuid, region_id)) = db.next_puuid()? else {
            println!(
                "yumyum-collector: stopped at {collected}/{target}; no unexpanded players left"
            );
            break;
        };
        let region = parse_region(&region_id)?;
        let ids = match_ids(riot, region, &puuid).await?;
        for match_id in ids {
            if collected >= target {
                break;
            }
            if db.has_seen(&match_id)? {
                continue;
            }
            match fetch_match(riot, region, &match_id, patch).await? {
                Fetch::Missing => db.remember_skipped(&match_id)?,
                Fetch::Skipped => db.remember_skipped(&match_id)?,
                Fetch::Kept(rows) => {
                    db.store_match(&match_id, &rows, region.platform_id())?;
                    collected = collected.saturating_add(1);
                    since_log = since_log.saturating_add(1);
                    if since_log >= 25 {
                        log_progress(collected, target, baseline, started);
                        since_log = 0;
                    }
                }
            }
        }
        db.mark_expanded(&puuid)?;
    }
    if collected > baseline {
        log_progress(collected, target, baseline, started);
    }
    Ok(())
}

enum Fetch {
    Missing,
    Skipped,
    Kept(Vec<DraftRow>),
}

async fn match_ids(riot: &mut Riot, region: Region, puuid: &str) -> Result<Vec<String>> {
    let url = format!(
        "{}/lol/match/v5/matches/by-puuid/{}/ids?queue=420&start=0&count=40",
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
    match parse::classify_match(&body, patch) {
        Ok(rows) => Ok(Fetch::Kept(rows)),
        Err(ClassifyError::Skip(
            SkipReason::Remake | SkipReason::Patch | SkipReason::Queue | SkipReason::Roster,
        )) => Ok(Fetch::Skipped),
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

struct Riot {
    client: reqwest::Client,
    key: String,
    limiter: AppLimiter,
}

impl Riot {
    fn new(client: reqwest::Client, key: String) -> Self {
        Self {
            client,
            key,
            limiter: AppLimiter::baseline(),
        }
    }

    async fn get_text(&mut self, url: &str) -> Result<String> {
        let mut server_errors = 0_u32;
        loop {
            self.limiter.acquire().await;
            let response = self
                .client
                .get(url)
                .header("X-Riot-Token", &self.key)
                .send()
                .await
                .with_context(|| format!("request {url}"))?;
            if let Some(limit) = response
                .headers()
                .get("x-app-rate-limit")
                .and_then(|value| value.to_str().ok())
            {
                self.limiter.observe_limit(limit);
            }
            let status = response.status();
            if status == StatusCode::TOO_MANY_REQUESTS {
                let retry = retry_after(
                    response
                        .headers()
                        .get("retry-after")
                        .and_then(|value| value.to_str().ok()),
                );
                eprintln!(
                    "yumyum-collector: rate limited, waiting {}s",
                    retry.as_secs()
                );
                self.limiter.penalize(retry).await;
                continue;
            }
            if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                bail!(
                    "Riot rejected the API key ({status}). Generate a new key in the developer portal."
                );
            }
            if status == StatusCode::NOT_FOUND {
                return Ok(String::new());
            }
            if status.is_server_error() {
                server_errors += 1;
                if server_errors >= 4 {
                    bail!("Riot API returned {status} for {url}");
                }
                tokio::time::sleep(Duration::from_secs(u64::from(server_errors))).await;
                continue;
            }
            if !status.is_success() {
                bail!("Riot API returned {status} for {url}");
            }
            return response.text().await.with_context(|| format!("read {url}"));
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

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
    }
    let temporary = path.with_extension("partial");
    std::fs::write(&temporary, bytes).with_context(|| format!("write {}", temporary.display()))?;
    if path.exists() {
        std::fs::remove_file(path).with_context(|| format!("replace {}", path.display()))?;
    }
    std::fs::rename(&temporary, path).with_context(|| format!("rename into {}", path.display()))?;
    Ok(())
}
