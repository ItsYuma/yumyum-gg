//! Persistent local disk cache for Data Dragon and CommunityDragon icons.
//!
//! Renders stay strictly synchronous: `IconStore::path` performs an in-memory map
//! lookup for icons already present on disk, while missing icons are queued on
//! the Tokio runtime in batches and notify GPUI via `AppEvent::IconsReady`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use futures_util::stream::{self, StreamExt};
use rustc_hash::{FxHashMap, FxHashSet};
use tokio::runtime::Handle;
use tokio::sync::mpsc;
use yumyum_core::ChampionCatalog;

use crate::state::AppEvent;

const FETCH_CONCURRENCY: usize = 8;
const NOTIFY_STRIDE: usize = 8;

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IconKey {
    Champion(String),
    ChampionLoading(String),
    Item(u32),
    Profile(u32),
    Spell(u32),
    Rune(u32),
    Rank(String),
}

impl IconKey {
    pub fn rank(tier: &str) -> Self {
        Self::Rank(normalize_rank_tier(tier).to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum IconEntryState {
    InFlight,
    Ready(PathBuf),
    Failed,
}

#[derive(Default)]
struct IconIndex {
    entries: FxHashMap<IconKey, IconEntryState>,
}

impl IconIndex {
    fn ready_path(&self, key: &IconKey) -> Option<PathBuf> {
        match self.entries.get(key) {
            Some(IconEntryState::Ready(path)) => Some(path.clone()),
            _ => None,
        }
    }

    fn insert_hydrated(&mut self, key: IconKey, path: PathBuf) {
        self.entries.insert(key, IconEntryState::Ready(path));
    }

    /// Begins a fetch only from an absent key. Ready, in-flight, and failed entries stay put.
    fn try_begin_fetch(&mut self, key: IconKey) -> bool {
        use std::collections::hash_map::Entry;
        match self.entries.entry(key) {
            Entry::Vacant(slot) => {
                slot.insert(IconEntryState::InFlight);
                true
            }
            Entry::Occupied(_) => false,
        }
    }

    fn finish_fetch(&mut self, key: IconKey, result: Option<PathBuf>) {
        let Some(entry) = self.entries.get_mut(&key) else {
            return;
        };
        if !matches!(entry, IconEntryState::InFlight) {
            return;
        }
        *entry = match result {
            Some(path) => IconEntryState::Ready(path),
            None => IconEntryState::Failed,
        };
    }

    fn clear_failed(&mut self) {
        self.entries
            .retain(|_, state| !matches!(state, IconEntryState::Failed));
    }
}

struct IconStoreInner {
    root: PathBuf,
    client: reqwest::Client,
    state: RwLock<IconIndex>,
}

#[derive(Clone)]
pub struct IconStore {
    inner: Arc<IconStoreInner>,
}

impl IconStore {
    pub fn open_default() -> Self {
        let root = directories::ProjectDirs::from("gg", "yumyum", "YumYumGG")
            .map(|dirs| dirs.cache_dir().join("icons"))
            .unwrap_or_else(|| std::env::temp_dir().join("yumyum-gg-icons"));
        Self::open_in_dir(root)
    }

    pub fn open_in_dir(root: PathBuf) -> Self {
        let mut index = IconIndex::default();
        for sub in [
            "champ", "loading", "item", "profile", "spell", "rune", "rank",
        ] {
            let dir = root.join(sub);
            if let Err(err) = std::fs::create_dir_all(&dir) {
                tracing::warn!(dir = %dir.display(), error = %err, "failed to create icon cache dir");
                continue;
            }
            hydrate_subdir(sub, &dir, &mut index);
        }

        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(12))
            .connect_timeout(Duration::from_secs(6))
            .user_agent("YumBao/0.1")
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        Self {
            inner: Arc::new(IconStoreInner {
                root,
                client,
                state: RwLock::new(index),
            }),
        }
    }

    /// Synchronous in-memory lookup only. Never performs disk or network I/O.
    pub fn path(&self, key: &IconKey) -> Option<PathBuf> {
        let guard = self
            .inner
            .state
            .read()
            .unwrap_or_else(|err| err.into_inner());
        match key {
            IconKey::Rank(tier) => {
                let normalized = IconKey::rank(tier);
                guard.ready_path(&normalized)
            }
            _ => guard.ready_path(key),
        }
    }

    /// Clears cached download failures so icons can be retried after Data Dragon patch syncs.
    pub fn clear_failed(&self) {
        let mut guard = self
            .inner
            .state
            .write()
            .unwrap_or_else(|err| err.into_inner());
        guard.clear_failed();
    }

    pub fn ensure_batch(
        &self,
        keys: Vec<IconKey>,
        patch: &str,
        rt: &Handle,
        ui_tx: mpsc::Sender<AppEvent>,
    ) {
        if keys.is_empty() {
            return;
        }

        let mut seen = FxHashSet::default();
        let mut jobs: Vec<(IconKey, String, PathBuf)> = Vec::new();
        {
            let mut guard = self
                .inner
                .state
                .write()
                .unwrap_or_else(|err| err.into_inner());
            for raw_key in keys {
                let key = normalize_key(raw_key);
                if !seen.insert(key.clone()) {
                    continue;
                }
                let Some(url) = icon_url(&key, patch) else {
                    continue;
                };
                let Some(dest) = icon_dest_path(&self.inner.root, &key) else {
                    continue;
                };
                if !guard.try_begin_fetch(key.clone()) {
                    continue;
                }
                jobs.push((key, url, dest));
            }
        }

        if jobs.is_empty() {
            return;
        }

        let store = self.clone();
        rt.spawn(async move {
            let mut completed_since_notify = 0usize;
            let mut stream = stream::iter(jobs)
                .map(|(key, url, dest)| {
                    let store = store.clone();
                    async move {
                        let ok = store.fetch_and_store(&key, &url, &dest).await;
                        (key, dest, ok)
                    }
                })
                .buffer_unordered(FETCH_CONCURRENCY);

            while let Some((key, dest, ok)) = stream.next().await {
                {
                    let mut guard = store
                        .inner
                        .state
                        .write()
                        .unwrap_or_else(|err| err.into_inner());
                    guard.finish_fetch(key, ok.then_some(dest));
                }
                if ok {
                    completed_since_notify += 1;
                    if completed_since_notify >= NOTIFY_STRIDE {
                        completed_since_notify = 0;
                        let _ = ui_tx.send(AppEvent::IconsReady).await;
                    }
                }
            }

            if completed_since_notify > 0 {
                let _ = ui_tx.send(AppEvent::IconsReady).await;
            }
        });
    }

    async fn fetch_and_store(&self, key: &IconKey, url: &str, dest: &Path) -> bool {
        if tokio::fs::metadata(dest)
            .await
            .is_ok_and(|meta| meta.is_file() && meta.len() > 0)
        {
            return true;
        }

        let response = match self.inner.client.get(url).send().await {
            Ok(resp) => resp,
            Err(err) => {
                tracing::debug!(?key, url, error = %err, "icon download request failed");
                return false;
            }
        };
        if !response.status().is_success() {
            tracing::debug!(?key, url, status = %response.status(), "icon download returned non-200");
            return false;
        }
        let bytes = match response.bytes().await {
            Ok(bytes) if !bytes.is_empty() => bytes,
            Ok(_) => return false,
            Err(err) => {
                tracing::debug!(?key, url, error = %err, "icon download body failed");
                return false;
            }
        };

        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = dest.with_extension(format!("tmp.{}.{seq}", std::process::id()));
        if let Err(err) = tokio::fs::write(&tmp_path, &bytes).await {
            tracing::warn!(path = %tmp_path.display(), error = %err, "failed writing temp icon");
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return false;
        }
        if let Err(err) = tokio::fs::rename(&tmp_path, dest).await {
            tracing::warn!(
                from = %tmp_path.display(),
                to = %dest.display(),
                error = %err,
                "failed renaming icon file"
            );
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return false;
        }
        true
    }
}

pub fn resolve_champion_key(
    catalog: &ChampionCatalog,
    champion_id: u32,
    champion_name: &str,
) -> Option<String> {
    if champion_id != 0
        && let Some(key) = catalog.key(champion_id)
        && is_safe_token(key)
    {
        return Some(key.to_string());
    }
    if let Some(key) = catalog.find_key_by_name(champion_name)
        && is_safe_token(key)
    {
        return Some(key.to_string());
    }

    let trimmed = champion_name.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("Unknown") {
        return None;
    }

    let mapped = match trimmed.to_ascii_lowercase().as_str() {
        "wukong" | "monkeyking" => Some("MonkeyKing"),
        "kai'sa" | "kaisa" => Some("Kaisa"),
        "kha'zix" | "khazix" => Some("Khazix"),
        "cho'gath" | "chogath" => Some("Chogath"),
        "vel'koz" | "velkoz" => Some("Velkoz"),
        "bel'veth" | "belveth" => Some("Belveth"),
        "leblanc" => Some("Leblanc"),
        "k'sante" | "ksante" => Some("KSante"),
        "rek'sai" | "reksai" => Some("RekSai"),
        "nunu & willump" | "nunu" => Some("Nunu"),
        "renata glasc" | "renata" => Some("Renata"),
        "dr. mundo" | "drmundo" => Some("DrMundo"),
        "aurelion sol" | "aurelionsol" => Some("AurelionSol"),
        "jarvan iv" | "jarvaniv" => Some("JarvanIV"),
        "master yi" | "masteryi" => Some("MasterYi"),
        "miss fortune" | "missfortune" => Some("MissFortune"),
        "tahm kench" | "tahmkench" => Some("TahmKench"),
        "twisted fate" | "twistedfate" => Some("TwistedFate"),
        "xin zhao" | "xinzhao" => Some("XinZhao"),
        "lee sin" | "leesin" => Some("LeeSin"),
        "kog'maw" | "kogmaw" => Some("KogMaw"),
        "fiddlesticks" => Some("Fiddlesticks"),
        _ => None,
    };
    if let Some(key) = mapped {
        return Some(key.to_string());
    }

    let sanitized: String = trimmed
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect();
    if sanitized.is_empty() {
        None
    } else {
        Some(sanitized)
    }
}

pub fn icon_url(key: &IconKey, patch: &str) -> Option<String> {
    match key {
        IconKey::Champion(champ_key) => {
            if !is_valid_patch(patch) || !is_safe_token(champ_key) {
                return None;
            }
            Some(format!(
                "https://ddragon.leagueoflegends.com/cdn/{patch}/img/champion/{champ_key}.png"
            ))
        }
        IconKey::ChampionLoading(champ_key) => is_safe_token(champ_key).then(|| {
            format!(
                "https://ddragon.leagueoflegends.com/cdn/img/champion/loading/{champ_key}_0.jpg"
            )
        }),
        IconKey::Item(id) => {
            if *id == 0 || !is_valid_patch(patch) {
                return None;
            }
            Some(format!(
                "https://ddragon.leagueoflegends.com/cdn/{patch}/img/item/{id}.png"
            ))
        }
        IconKey::Profile(id) => {
            if !is_valid_patch(patch) {
                return None;
            }
            Some(format!(
                "https://ddragon.leagueoflegends.com/cdn/{patch}/img/profileicon/{id}.png"
            ))
        }
        IconKey::Spell(id) => {
            if !is_valid_patch(patch) {
                return None;
            }
            let spell = spell_ddragon_key(*id)?;
            Some(format!(
                "https://ddragon.leagueoflegends.com/cdn/{patch}/img/spell/{spell}.png"
            ))
        }
        IconKey::Rune(id) => {
            let path = rune_ddragon_path(*id)?;
            Some(format!(
                "https://ddragon.leagueoflegends.com/cdn/img/{path}"
            ))
        }
        IconKey::Rank(tier) => {
            let normalized = normalize_rank_tier(tier);
            Some(format!(
                "https://raw.communitydragon.org/latest/plugins/rcp-fe-lol-shared-components/global/default/{normalized}.png"
            ))
        }
    }
}

fn normalize_key(key: IconKey) -> IconKey {
    match key {
        IconKey::Rank(tier) => IconKey::rank(&tier),
        other => other,
    }
}

fn icon_dest_path(root: &Path, key: &IconKey) -> Option<PathBuf> {
    match key {
        IconKey::Champion(champ_key) => {
            is_safe_token(champ_key).then(|| root.join("champ").join(format!("{champ_key}.png")))
        }
        IconKey::ChampionLoading(champ_key) => {
            is_safe_token(champ_key).then(|| root.join("loading").join(format!("{champ_key}.jpg")))
        }
        IconKey::Item(id) => (*id > 0).then(|| root.join("item").join(format!("{id}.png"))),
        IconKey::Profile(id) => Some(root.join("profile").join(format!("{id}.png"))),
        IconKey::Spell(id) => (*id > 0).then(|| root.join("spell").join(format!("{id}.png"))),
        IconKey::Rune(id) => (*id > 0).then(|| root.join("rune").join(format!("{id}.png"))),
        IconKey::Rank(tier) => {
            let normalized = normalize_rank_tier(tier);
            Some(root.join("rank").join(format!("{normalized}.png")))
        }
    }
}

fn hydrate_subdir(sub: &str, dir: &Path, index: &mut IconIndex) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let extension_ok = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| {
                if sub == "loading" {
                    ext.eq_ignore_ascii_case("jpg")
                } else {
                    ext.eq_ignore_ascii_case("png")
                }
            });
        if !extension_ok {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() || meta.len() == 0 {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let key = match sub {
            "champ" if is_safe_token(stem) => Some(IconKey::Champion(stem.to_string())),
            "loading" if is_safe_token(stem) => Some(IconKey::ChampionLoading(stem.to_string())),
            "item" => stem
                .parse::<u32>()
                .ok()
                .filter(|id| *id > 0)
                .map(IconKey::Item),
            "profile" => stem.parse::<u32>().ok().map(IconKey::Profile),
            "spell" => stem
                .parse::<u32>()
                .ok()
                .filter(|id| *id > 0)
                .map(IconKey::Spell),
            "rune" => stem
                .parse::<u32>()
                .ok()
                .filter(|id| *id > 0)
                .map(IconKey::Rune),
            "rank" => parse_known_rank_tier(stem).map(|tier| IconKey::Rank(tier.to_string())),
            _ => None,
        };
        if let Some(key) = key {
            index.insert_hydrated(key, path);
        }
    }
}

fn is_valid_patch(patch: &str) -> bool {
    !patch.is_empty()
        && patch.contains('.')
        && !patch.eq_ignore_ascii_case("syncing")
        && !patch.eq_ignore_ascii_case("preview")
        && patch
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn is_safe_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn parse_known_rank_tier(tier: &str) -> Option<&'static str> {
    match tier.trim().to_ascii_lowercase().as_str() {
        "iron" => Some("iron"),
        "bronze" => Some("bronze"),
        "silver" => Some("silver"),
        "gold" => Some("gold"),
        "platinum" => Some("platinum"),
        "emerald" => Some("emerald"),
        "diamond" => Some("diamond"),
        "master" => Some("master"),
        "grandmaster" => Some("grandmaster"),
        "challenger" => Some("challenger"),
        "unranked" => Some("unranked"),
        _ => None,
    }
}

pub fn normalize_rank_tier(tier: &str) -> &'static str {
    parse_known_rank_tier(tier).unwrap_or("unranked")
}

fn spell_ddragon_key(spell_id: u32) -> Option<&'static str> {
    match spell_id {
        1 | 71 => Some("SummonerBoost"),
        3 | 73 => Some("SummonerExhaust"),
        4 | 74 => Some("SummonerFlash"),
        6 | 76 => Some("SummonerHaste"),
        7 | 77 => Some("SummonerHeal"),
        11 | 711 => Some("SummonerSmite"),
        12 | 712 => Some("SummonerTeleport"),
        13 | 713 => Some("SummonerMana"),
        14 | 714 => Some("SummonerDot"),
        21 | 721 => Some("SummonerBarrier"),
        30 => Some("SummonerPoroRecall"),
        31 => Some("SummonerPoroThrow"),
        32 => Some("SummonerSnowball"),
        39 => Some("SummonerSnowURFSnowball_Mark"),
        54 => Some("Summoner_UltBookPlaceholder"),
        55 => Some("Summoner_UltBookSmitePlaceholder"),
        2201 => Some("SummonerCherryHold"),
        2202 => Some("SummonerCherryFlash"),
        _ => None,
    }
}

fn rune_ddragon_path(rune_id: u32) -> Option<&'static str> {
    match rune_id {
        // Primary & Secondary Trees
        8000 => Some("perk-images/Styles/7201_Precision.png"),
        8100 => Some("perk-images/Styles/7200_Domination.png"),
        8200 => Some("perk-images/Styles/7202_Sorcery.png"),
        8300 => Some("perk-images/Styles/7203_Whimsy.png"),
        8400 => Some("perk-images/Styles/7204_Resolve.png"),
        // Precision Keystones
        8005 => Some("perk-images/Styles/Precision/PressTheAttack/PressTheAttack.png"),
        8008 => Some("perk-images/Styles/Precision/LethalTempo/LethalTempoTemp.png"),
        8010 => Some("perk-images/Styles/Precision/Conqueror/Conqueror.png"),
        8021 => Some("perk-images/Styles/Precision/FleetFootwork/FleetFootwork.png"),
        // Domination Keystones
        8112 => Some("perk-images/Styles/Domination/Electrocute/Electrocute.png"),
        8128 => Some("perk-images/Styles/Domination/DarkHarvest/DarkHarvest.png"),
        9923 => Some("perk-images/Styles/Domination/HailOfBlades/HailOfBlades.png"),
        // Sorcery Keystones
        8214 => Some("perk-images/Styles/Sorcery/SummonAery/SummonAery.png"),
        8229 => Some("perk-images/Styles/Sorcery/ArcaneComet/ArcaneComet.png"),
        8230 => Some("perk-images/Styles/Sorcery/PhaseRush/StormraidersSurgeRuneIcon2.png"),
        8992 => Some("perk-images/Styles/Sorcery/DeathfireTouch/DEATHFIRE_TOUCH_KEYSTONE.png"),
        // Inspiration Keystones
        8351 => Some("perk-images/Styles/Inspiration/GlacialAugment/GlacialAugment.png"),
        8360 => Some("perk-images/Styles/Inspiration/UnsealedSpellbook/UnsealedSpellbook.png"),
        8369 => Some("perk-images/Styles/Inspiration/FirstStrike/FirstStrike.png"),
        // Resolve Keystones
        8437 => Some("perk-images/Styles/Resolve/GraspOfTheUndying/GraspOfTheUndying.png"),
        8439 => Some("perk-images/Styles/Resolve/VeteranAftershock/VeteranAftershock.png"),
        8465 => Some("perk-images/Styles/Resolve/Guardian/Guardian.png"),
        // Precision Minor Runes
        9101 => Some("perk-images/Styles/Precision/AbsorbLife/AbsorbLife.png"),
        9111 => Some("perk-images/Styles/Precision/Triumph.png"),
        8009 => Some("perk-images/Styles/Precision/PresenceOfMind/PresenceOfMind.png"),
        9104 => Some("perk-images/Styles/Precision/LegendAlacrity/LegendAlacrity.png"),
        9105 => Some("perk-images/Styles/Precision/LegendHaste/LegendHaste.png"),
        9103 => Some("perk-images/Styles/Precision/LegendBloodline/LegendBloodline.png"),
        8014 => Some("perk-images/Styles/Precision/CoupDeGrace/CoupDeGrace.png"),
        8017 => Some("perk-images/Styles/Precision/CutDown/CutDown.png"),
        8299 => Some("perk-images/Styles/Sorcery/LastStand/LastStand.png"),
        // Domination Minor Runes
        8126 => Some("perk-images/Styles/Domination/CheapShot/CheapShot.png"),
        8139 => Some("perk-images/Styles/Domination/TasteOfBlood/GreenTerror_TasteOfBlood.png"),
        8143 => Some("perk-images/Styles/Domination/SuddenImpact/SuddenImpact.png"),
        8137 => Some("perk-images/Styles/Domination/SixthSense/SixthSense.png"),
        8140 => Some("perk-images/Styles/Domination/GrislyMementos/GrislyMementos.png"),
        8141 => Some("perk-images/Styles/Domination/DeepWard/DeepWard.png"),
        8135 => Some("perk-images/Styles/Domination/TreasureHunter/TreasureHunter.png"),
        8105 => Some("perk-images/Styles/Domination/RelentlessHunter/RelentlessHunter.png"),
        8106 => Some("perk-images/Styles/Domination/UltimateHunter/UltimateHunter.png"),
        // Sorcery Minor Runes
        8224 => Some("perk-images/Styles/Sorcery/NullifyingOrb/Axiom_Arcanist.png"),
        8226 => Some("perk-images/Styles/Sorcery/ManaflowBand/ManaflowBand.png"),
        8275 => Some("perk-images/Styles/Sorcery/NimbusCloak/6361.png"),
        8210 => Some("perk-images/Styles/Sorcery/Transcendence/Transcendence.png"),
        8234 => Some("perk-images/Styles/Sorcery/Celerity/CelerityTemp.png"),
        8233 => Some("perk-images/Styles/Sorcery/AbsoluteFocus/AbsoluteFocus.png"),
        8237 => Some("perk-images/Styles/Sorcery/Scorch/Scorch.png"),
        8232 => Some("perk-images/Styles/Sorcery/Waterwalking/Waterwalking.png"),
        8236 => Some("perk-images/Styles/Sorcery/GatheringStorm/GatheringStorm.png"),
        // Inspiration Minor Runes
        8306 => {
            Some("perk-images/Styles/Inspiration/HextechFlashtraption/HextechFlashtraption.png")
        }
        8304 => Some("perk-images/Styles/Inspiration/MagicalFootwear/MagicalFootwear.png"),
        8321 => Some("perk-images/Styles/Inspiration/CashBack/CashBack2.png"),
        8313 => Some("perk-images/Styles/Inspiration/PerfectTiming/AlchemistCabinet.png"),
        8352 => Some("perk-images/Styles/Inspiration/TimeWarpTonic/TimeWarpTonic.png"),
        8345 => Some("perk-images/Styles/Inspiration/BiscuitDelivery/BiscuitDelivery.png"),
        8347 => Some("perk-images/Styles/Inspiration/CosmicInsight/CosmicInsight.png"),
        8410 => Some("perk-images/Styles/Resolve/ApproachVelocity/ApproachVelocity.png"),
        8316 => Some("perk-images/Styles/Inspiration/JackOfAllTrades/JackofAllTrades2.png"),
        // Resolve Minor Runes
        8446 => Some("perk-images/Styles/Resolve/Demolish/Demolish.png"),
        8463 => Some("perk-images/Styles/Resolve/FontOfLife/FontOfLife.png"),
        8401 => Some("perk-images/Styles/Resolve/MirrorShell/MirrorShell.png"),
        8429 => Some("perk-images/Styles/Resolve/Conditioning/Conditioning.png"),
        8444 => Some("perk-images/Styles/Resolve/SecondWind/SecondWind.png"),
        8473 => Some("perk-images/Styles/Resolve/BonePlating/BonePlating.png"),
        8451 => Some("perk-images/Styles/Resolve/Overgrowth/Overgrowth.png"),
        8453 => Some("perk-images/Styles/Resolve/Revitalize/Revitalize.png"),
        8242 => Some("perk-images/Styles/Sorcery/Unflinching/Unflinching.png"),
        // Stat Shards
        5001 => Some("perk-images/StatMods/StatModsHealthScalingIcon.png"),
        5005 => Some("perk-images/StatMods/StatModsAttackSpeedIcon.png"),
        5007 => Some("perk-images/StatMods/StatModsCDRScalingIcon.png"),
        5008 => Some("perk-images/StatMods/StatModsAdaptiveForceIcon.png"),
        5010 => Some("perk-images/StatMods/StatModsMovementSpeedIcon.png"),
        5011 => Some("perk-images/StatMods/StatModsHealthPlusIcon.png"),
        5013 => Some("perk-images/StatMods/StatModsTenacityIcon.png"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yumyum_core::ChampionInfo;

    #[test]
    fn maps_verified_urls_and_skips_unsynced_patches() {
        assert_eq!(icon_url(&IconKey::Champion("Ahri".into()), "syncing"), None);
        assert_eq!(
            icon_url(&IconKey::Champion("MonkeyKing".into()), "16.24.1").as_deref(),
            Some("https://ddragon.leagueoflegends.com/cdn/16.24.1/img/champion/MonkeyKing.png")
        );
        assert_eq!(icon_url(&IconKey::Item(0), "16.24.1"), None);
        assert_eq!(
            icon_url(&IconKey::Item(3089), "16.24.1").as_deref(),
            Some("https://ddragon.leagueoflegends.com/cdn/16.24.1/img/item/3089.png")
        );
        assert_eq!(
            icon_url(&IconKey::Profile(29), "16.24.1").as_deref(),
            Some("https://ddragon.leagueoflegends.com/cdn/16.24.1/img/profileicon/29.png")
        );
        assert_eq!(
            icon_url(&IconKey::Spell(4), "16.24.1").as_deref(),
            Some("https://ddragon.leagueoflegends.com/cdn/16.24.1/img/spell/SummonerFlash.png")
        );
        assert_eq!(
            icon_url(&IconKey::Rune(8230), "syncing").as_deref(),
            Some(
                "https://ddragon.leagueoflegends.com/cdn/img/perk-images/Styles/Sorcery/PhaseRush/StormraidersSurgeRuneIcon2.png"
            )
        );
        assert_eq!(
            icon_url(&IconKey::Rune(8400), "syncing").as_deref(),
            Some("https://ddragon.leagueoflegends.com/cdn/img/perk-images/Styles/7204_Resolve.png")
        );
        assert_eq!(
            icon_url(&IconKey::Rune(9111), "syncing").as_deref(),
            Some(
                "https://ddragon.leagueoflegends.com/cdn/img/perk-images/Styles/Precision/Triumph.png"
            )
        );
        assert_eq!(
            icon_url(&IconKey::Rune(5008), "syncing").as_deref(),
            Some(
                "https://ddragon.leagueoflegends.com/cdn/img/perk-images/StatMods/StatModsAdaptiveForceIcon.png"
            )
        );
        assert_eq!(
            icon_url(&IconKey::Rank("EMERALD".into()), "syncing").as_deref(),
            Some(
                "https://raw.communitydragon.org/latest/plugins/rcp-fe-lol-shared-components/global/default/emerald.png"
            )
        );
        assert_eq!(
            icon_url(&IconKey::ChampionLoading("Ahri".into()), "syncing").as_deref(),
            Some("https://ddragon.leagueoflegends.com/cdn/img/champion/loading/Ahri_0.jpg")
        );
        assert_eq!(
            icon_url(&IconKey::ChampionLoading("MonkeyKing".into()), "16.24.1").as_deref(),
            Some("https://ddragon.leagueoflegends.com/cdn/img/champion/loading/MonkeyKing_0.jpg")
        );
        assert_eq!(
            icon_url(&IconKey::ChampionLoading("../Ahri".into()), "syncing"),
            None
        );
        assert_eq!(
            icon_url(&IconKey::ChampionLoading(String::new()), "preview"),
            None
        );
    }

    #[test]
    fn resolves_champion_keys_from_catalog_and_special_names() {
        let catalog =
            ChampionCatalog::from_entries(vec![ChampionInfo::new(62, "MonkeyKing", "Wukong")]);
        assert_eq!(
            resolve_champion_key(&catalog, 62, "Unknown").as_deref(),
            Some("MonkeyKing")
        );
        assert_eq!(
            resolve_champion_key(&ChampionCatalog::default(), 0, "Kai'Sa").as_deref(),
            Some("Kaisa")
        );
        assert_eq!(
            resolve_champion_key(&ChampionCatalog::default(), 0, "Wukong").as_deref(),
            Some("MonkeyKing")
        );
        assert_eq!(
            resolve_champion_key(&ChampionCatalog::default(), 0, "Lee Sin").as_deref(),
            Some("LeeSin")
        );
        assert_eq!(
            resolve_champion_key(&ChampionCatalog::default(), 0, "Unknown"),
            None
        );
    }

    #[test]
    fn hydrates_existing_non_empty_png_files_on_open() {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "yumyum_icon_cache_test_{}_{}",
            std::process::id(),
            seq
        ));
        std::fs::create_dir_all(dir.join("champ")).unwrap();
        std::fs::create_dir_all(dir.join("loading")).unwrap();
        std::fs::create_dir_all(dir.join("item")).unwrap();
        std::fs::create_dir_all(dir.join("rank")).unwrap();
        std::fs::write(dir.join("champ").join("Ahri.png"), b"pngdata").unwrap();
        std::fs::write(dir.join("loading").join("Ahri.jpg"), b"jpgdata").unwrap();
        std::fs::write(dir.join("loading").join("Yasuo.png"), b"pngdata").unwrap();
        std::fs::write(dir.join("loading").join("empty.jpg"), b"").unwrap();
        std::fs::write(dir.join("loading").join("not safe.jpg"), b"jpgdata").unwrap();
        std::fs::write(dir.join("item").join("3089.png"), b"pngdata").unwrap();
        std::fs::write(dir.join("item").join("0.png"), b"pngdata").unwrap();
        std::fs::write(dir.join("item").join("empty.png"), b"").unwrap();
        std::fs::write(dir.join("rank").join("emerald.png"), b"pngdata").unwrap();

        let store = IconStore::open_in_dir(dir.clone());
        assert_eq!(
            store.path(&IconKey::Champion("Ahri".into())),
            Some(dir.join("champ").join("Ahri.png"))
        );
        assert_eq!(
            store.path(&IconKey::ChampionLoading("Ahri".into())),
            Some(dir.join("loading").join("Ahri.jpg"))
        );
        assert_eq!(store.path(&IconKey::ChampionLoading("Yasuo".into())), None);
        assert_eq!(store.path(&IconKey::ChampionLoading("empty".into())), None);
        assert_eq!(
            store.path(&IconKey::ChampionLoading("not safe".into())),
            None
        );
        assert_eq!(
            store.path(&IconKey::Item(3089)),
            Some(dir.join("item").join("3089.png"))
        );
        assert_eq!(store.path(&IconKey::Item(0)), None);
        assert_eq!(
            store.path(&IconKey::Rank("EMERALD".into())),
            Some(dir.join("rank").join("emerald.png"))
        );
        assert_eq!(
            store.path(&IconKey::Rank("emerald".into())),
            Some(dir.join("rank").join("emerald.png"))
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn icon_index_reaches_ready_from_absent() {
        let mut index = IconIndex::default();
        let key = IconKey::Item(3089);
        let path = PathBuf::from("item/3089.png");
        assert_eq!(index.ready_path(&key), None);
        assert!(index.try_begin_fetch(key.clone()));
        assert!(!index.try_begin_fetch(key.clone()));
        assert_eq!(index.ready_path(&key), None);
        index.finish_fetch(key.clone(), Some(path.clone()));
        assert_eq!(index.ready_path(&key), Some(path));
        assert!(!index.try_begin_fetch(key));
    }

    #[test]
    fn icon_index_retries_after_failed_fetch_is_cleared() {
        let mut index = IconIndex::default();
        let key = IconKey::Champion("Ahri".into());
        let kept = IconKey::Spell(4);
        let inflight = IconKey::Rune(8005);
        index.insert_hydrated(kept.clone(), PathBuf::from("spell/4.png"));
        assert!(!index.try_begin_fetch(kept.clone()));
        assert!(index.try_begin_fetch(inflight.clone()));
        assert!(index.try_begin_fetch(key.clone()));
        index.finish_fetch(key.clone(), None);
        assert_eq!(index.ready_path(&key), None);
        assert!(!index.try_begin_fetch(key.clone()));

        index.clear_failed();
        assert_eq!(
            index.ready_path(&kept).as_deref(),
            Some(Path::new("spell/4.png"))
        );
        assert!(!index.try_begin_fetch(inflight.clone()));
        assert!(index.try_begin_fetch(key.clone()));
        index.finish_fetch(key.clone(), Some(PathBuf::from("champ/Ahri.png")));
        assert_eq!(
            index.ready_path(&key).as_deref(),
            Some(Path::new("champ/Ahri.png"))
        );
        index.finish_fetch(inflight, Some(PathBuf::from("rune/8005.png")));
        assert_eq!(
            index.ready_path(&IconKey::Rune(8005)).as_deref(),
            Some(Path::new("rune/8005.png"))
        );
    }

    #[test]
    fn icon_index_does_not_start_a_duplicate_inflight_fetch() {
        let mut index = IconIndex::default();
        let key = IconKey::Profile(29);
        assert!(index.try_begin_fetch(key.clone()));
        assert!(!index.try_begin_fetch(key.clone()));
        index.finish_fetch(key.clone(), None);
        assert!(!index.try_begin_fetch(key.clone()));
        index.clear_failed();
        assert!(index.try_begin_fetch(key.clone()));
        assert!(!index.try_begin_fetch(key));
    }
}
