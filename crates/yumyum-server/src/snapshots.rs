//! Pre-serialized analytics. Readers take an `ArcSwap` guard and copy `Bytes`.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use arc_swap::ArcSwap;
use bytes::Bytes;
use rustc_hash::FxHashMap;
use serde::Serialize;
use yumyum_core::{
    BuildsSnapshot, DraftMatrix, MATCHUP_BUILD_MIN_GAMES, META_BUCKET_MIN_MATCHES,
    MatchupsSnapshot, MetaBucketSlice, MetaSnapshot, QueueType, RankBucket, RichLaneMetaChampion,
    RichMatchupEntry, Role,
};

use crate::cache::etag_for;

const BUCKETS: [RankBucket; 6] = [
    RankBucket::All,
    RankBucket::GoldPlus,
    RankBucket::PlatinumPlus,
    RankBucket::EmeraldPlus,
    RankBucket::DiamondPlus,
    RankBucket::MasterPlus,
];

#[derive(Debug, Clone)]
pub struct ReloadOutcome {
    pub changed: bool,
    pub patch: String,
}

#[derive(Clone)]
pub struct Doc {
    pub bytes: Bytes,
    pub etag: String,
}

#[derive(Clone)]
struct MetaDocs {
    plain: Doc,
    rich: Doc,
    fallback: Option<RankBucket>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct BuildKey {
    champion_id: u32,
    role: Role,
    queue: QueueType,
    bucket: RankBucket,
    opponent: u32,
}

struct BuildSlot {
    sample_matches: u32,
    bucket: RankBucket,
    plain: Doc,
    rich: Doc,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct MatchupKey {
    champion_id: u32,
    role: Role,
    queue: QueueType,
    bucket: RankBucket,
}

struct MatchupSlot {
    coverage: u32,
    bucket: RankBucket,
    plain: Doc,
    rich: Doc,
}

pub struct SnapshotHit {
    pub bytes: Bytes,
    pub etag: String,
    pub fallback: Option<RankBucket>,
    pub matchup_specific: bool,
}

pub struct LoadedSnapshots {
    patch: String,
    meta: FxHashMap<(QueueType, RankBucket), MetaDocs>,
    builds: FxHashMap<BuildKey, BuildSlot>,
    matchups: FxHashMap<MatchupKey, MatchupSlot>,
    matrix: Option<Doc>,
}

impl LoadedSnapshots {
    fn empty() -> Self {
        Self {
            patch: "unknown".to_string(),
            meta: FxHashMap::default(),
            builds: FxHashMap::default(),
            matchups: FxHashMap::default(),
            matrix: None,
        }
    }

    pub fn patch(&self) -> &str {
        &self.patch
    }

    pub fn meta(&self, queue: QueueType, bucket: RankBucket, rich: bool) -> Option<SnapshotHit> {
        let docs = self.meta.get(&(queue, bucket))?;
        let doc = if rich { &docs.rich } else { &docs.plain };
        Some(SnapshotHit {
            bytes: doc.bytes.clone(),
            etag: doc.etag.clone(),
            fallback: docs.fallback,
            matchup_specific: false,
        })
    }

    pub fn build(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        bucket: RankBucket,
        opponent: Option<u32>,
        rich: bool,
    ) -> Option<SnapshotHit> {
        let hit = lookup_build(&self.builds, champion_id, role, queue, bucket, opponent)?;
        let doc = if rich {
            &hit.slot.rich
        } else {
            &hit.slot.plain
        };
        Some(SnapshotHit {
            bytes: doc.bytes.clone(),
            etag: doc.etag.clone(),
            fallback: hit.fallback,
            matchup_specific: hit.matchup_specific,
        })
    }

    pub fn matchup(
        &self,
        champion_id: u32,
        role: Role,
        queue: QueueType,
        bucket: RankBucket,
        rich: bool,
    ) -> Option<SnapshotHit> {
        if champion_id == 0 {
            return None;
        }
        for candidate in bucket.fallback_chain() {
            let Some(slot) = self.matchups.get(&MatchupKey {
                champion_id,
                role,
                queue,
                bucket: *candidate,
            }) else {
                continue;
            };
            let doc = if rich { &slot.rich } else { &slot.plain };
            return Some(SnapshotHit {
                bytes: doc.bytes.clone(),
                etag: doc.etag.clone(),
                fallback: (slot.bucket != bucket).then_some(slot.bucket),
                matchup_specific: false,
            });
        }
        None
    }

    pub fn matrix(&self) -> Option<SnapshotHit> {
        self.matrix.as_ref().map(|doc| SnapshotHit {
            bytes: doc.bytes.clone(),
            etag: doc.etag.clone(),
            fallback: None,
            matchup_specific: false,
        })
    }
}

struct BuildHit<'a> {
    slot: &'a BuildSlot,
    fallback: Option<RankBucket>,
    matchup_specific: bool,
}

#[derive(Clone, Copy)]
struct BuildProbe<'a> {
    champion_id: u32,
    role: Role,
    queue: QueueType,
    chain: &'a [RankBucket],
    opponent: u32,
    requested: RankBucket,
    matchup_specific: bool,
}

fn lookup_build(
    map: &FxHashMap<BuildKey, BuildSlot>,
    champion_id: u32,
    role: Role,
    queue: QueueType,
    bucket: RankBucket,
    opponent: Option<u32>,
) -> Option<BuildHit<'_>> {
    if champion_id == 0 {
        return None;
    }
    let chain = bucket.fallback_chain();
    let opponent = opponent.filter(|id| *id != 0);
    let probe = BuildProbe {
        champion_id,
        role,
        queue,
        chain,
        opponent: 0,
        requested: bucket,
        matchup_specific: false,
    };
    if let Some(opponent_id) = opponent
        && let Some(hit) = find_build(
            map,
            BuildProbe {
                opponent: opponent_id,
                matchup_specific: true,
                ..probe
            },
            |slot| slot.sample_matches >= MATCHUP_BUILD_MIN_GAMES,
        )
    {
        return Some(hit);
    }
    if let Some(hit) = find_build(map, probe, |slot| slot.sample_matches > 0) {
        return Some(hit);
    }
    if let Some(opponent_id) = opponent
        && let Some(hit) = find_build(
            map,
            BuildProbe {
                opponent: opponent_id,
                matchup_specific: true,
                ..probe
            },
            |_| true,
        )
    {
        return Some(hit);
    }
    find_build(map, probe, |_| true)
}

fn find_build<'a>(
    map: &'a FxHashMap<BuildKey, BuildSlot>,
    probe: BuildProbe<'_>,
    accept: impl Fn(&BuildSlot) -> bool,
) -> Option<BuildHit<'a>> {
    let BuildProbe {
        champion_id,
        role,
        queue,
        chain,
        opponent,
        requested,
        matchup_specific,
    } = probe;
    for candidate in chain {
        let Some(slot) = map.get(&BuildKey {
            champion_id,
            role,
            queue,
            bucket: *candidate,
            opponent,
        }) else {
            continue;
        };
        if !accept(slot) {
            continue;
        }
        return Some(BuildHit {
            slot,
            fallback: (slot.bucket != requested).then_some(slot.bucket),
            matchup_specific,
        });
    }
    None
}

#[derive(Serialize)]
struct RichMetaBody<'a> {
    patch: &'a str,
    generated_at_epoch: i64,
    queue: QueueType,
    rank_bucket: RankBucket,
    matches_analyzed: u32,
    lanes: &'a [RichLaneMetaChampion],
}

fn from_parts(
    meta: Option<MetaSnapshot>,
    builds: Option<BuildsSnapshot>,
    matchups: Option<MatchupsSnapshot>,
    matrix: Option<DraftMatrix>,
) -> Result<LoadedSnapshots> {
    let patch = meta
        .as_ref()
        .map(|meta| meta.patch.clone())
        .or_else(|| builds.as_ref().map(|builds| builds.patch.clone()))
        .or_else(|| matrix.as_ref().map(|matrix| matrix.patch.clone()))
        .unwrap_or_else(|| "unknown".to_string());
    let mut loaded = LoadedSnapshots::empty();
    loaded.patch = patch;
    if let Some(meta) = meta.as_ref() {
        index_meta(&mut loaded, meta)?;
    }
    if let Some(builds) = builds.as_ref() {
        index_builds(&mut loaded, builds)?;
    }
    if let Some(matchups) = matchups.as_ref() {
        index_matchups(&mut loaded, matchups)?;
    }
    if let Some(matrix) = matrix.as_ref() {
        loaded.matrix = Some(doc_from(matrix)?);
    }
    Ok(loaded)
}

fn index_meta(loaded: &mut LoadedSnapshots, meta: &MetaSnapshot) -> Result<()> {
    let mut queues = Vec::new();
    for slice in &meta.buckets {
        if !queues.contains(&slice.queue) {
            queues.push(slice.queue);
        }
    }
    for queue in queues {
        for bucket in BUCKETS {
            let Some(table) = meta.to_draft_meta_table(queue, bucket) else {
                continue;
            };
            let selected = select_meta_slice(meta, queue, bucket);
            let fallback = selected
                .and_then(|slice| (slice.rank_bucket != bucket).then_some(slice.rank_bucket));
            let rich = match selected {
                Some(slice) => doc_from(&RichMetaBody {
                    patch: &meta.patch,
                    generated_at_epoch: meta.generated_at_epoch,
                    queue,
                    rank_bucket: slice.rank_bucket,
                    matches_analyzed: slice.matches_analyzed,
                    lanes: &slice.lanes,
                })?,
                None => doc_from(&table)?,
            };
            loaded.meta.insert(
                (queue, bucket),
                MetaDocs {
                    plain: doc_from(&table)?,
                    rich,
                    fallback,
                },
            );
        }
    }
    Ok(())
}

fn select_meta_slice(
    meta: &MetaSnapshot,
    queue: QueueType,
    bucket: RankBucket,
) -> Option<&MetaBucketSlice> {
    let chain = bucket.fallback_chain();
    let adequate = chain.iter().find_map(|candidate| {
        best_slice(meta, queue, *candidate).filter(|slice| {
            slice.matches_analyzed >= META_BUCKET_MIN_MATCHES && !slice.lanes.is_empty()
        })
    });
    adequate.or_else(|| {
        chain.iter().find_map(|candidate| {
            best_slice(meta, queue, *candidate).filter(|slice| !slice.lanes.is_empty())
        })
    })
}

fn best_slice(
    meta: &MetaSnapshot,
    queue: QueueType,
    bucket: RankBucket,
) -> Option<&MetaBucketSlice> {
    meta.buckets
        .iter()
        .filter(|slice| slice.queue == queue && slice.rank_bucket == bucket)
        .max_by_key(|slice| slice.matches_analyzed)
}

fn index_builds(loaded: &mut LoadedSnapshots, snapshot: &BuildsSnapshot) -> Result<()> {
    for entry in &snapshot.entries {
        if entry.champion_id == 0 || entry.builds.is_empty() {
            continue;
        }
        let key = BuildKey {
            champion_id: entry.champion_id,
            role: entry.role,
            queue: entry.queue,
            bucket: entry.rank_bucket,
            opponent: entry
                .opponent_champion_id
                .filter(|id| *id != 0)
                .unwrap_or(0),
        };
        let sample_matches = entry.metadata.sample_matches;
        if let Some(current) = loaded.builds.get(&key)
            && current.sample_matches > sample_matches
        {
            continue;
        }
        loaded.builds.insert(
            key,
            BuildSlot {
                sample_matches,
                bucket: entry.rank_bucket,
                plain: doc_from(&entry.builds)?,
                rich: doc_from(entry)?,
            },
        );
    }
    Ok(())
}

fn index_matchups(loaded: &mut LoadedSnapshots, snapshot: &MatchupsSnapshot) -> Result<()> {
    for entry in &snapshot.entries {
        if entry.champion_id == 0 {
            continue;
        }
        let key = MatchupKey {
            champion_id: entry.champion_id,
            role: entry.role,
            queue: entry.queue,
            bucket: entry.rank_bucket,
        };
        let coverage = matchup_coverage(entry);
        if let Some(current) = loaded.matchups.get(&key)
            && current.coverage > coverage
        {
            continue;
        }
        loaded.matchups.insert(
            key,
            MatchupSlot {
                coverage,
                bucket: entry.rank_bucket,
                plain: doc_from(&entry.to_champion_matchup_intel())?,
                rich: doc_from(entry)?,
            },
        );
    }
    Ok(())
}

fn matchup_coverage(entry: &RichMatchupEntry) -> u32 {
    entry
        .weak_counters
        .iter()
        .map(|row| row.play)
        .chain(entry.strong_counters.iter().map(|row| row.play))
        .chain(entry.synergies.iter().map(|row| row.play))
        .fold(0, u32::saturating_add)
}

fn doc_from(value: &impl Serialize) -> Result<Doc> {
    let bytes = Bytes::from(serde_json::to_vec(value).context("serialize snapshot view")?);
    let etag = etag_for(&bytes);
    Ok(Doc { bytes, etag })
}

struct RawFiles {
    meta: Option<Vec<u8>>,
    builds: Option<Vec<u8>>,
    matchups: Option<Vec<u8>>,
    matrix: Option<Vec<u8>>,
}

fn read_raw(dir: &Path) -> RawFiles {
    RawFiles {
        meta: read_named(dir, &["meta.json.gz", "meta-latest.json.gz"]),
        builds: read_named(dir, &["builds.json.gz", "builds-latest.json.gz"]),
        matchups: read_named(dir, &["matchups.json.gz", "matchups-latest.json.gz"]),
        matrix: read_named(
            dir,
            &["draft-matrix.json.gz", "draft-matrix-latest.json.gz"],
        ),
    }
}

fn read_named(dir: &Path, names: &[&str]) -> Option<Vec<u8>> {
    for name in names {
        let path = dir.join(name);
        if let Ok(bytes) = std::fs::read(&path)
            && !bytes.is_empty()
        {
            return Some(bytes);
        }
    }
    None
}

fn parse_raw(raw: RawFiles) -> Result<LoadedSnapshots> {
    let meta = raw
        .meta
        .as_deref()
        .map(MetaSnapshot::from_bytes)
        .transpose()
        .context("meta snapshot")?;
    let builds = raw
        .builds
        .as_deref()
        .map(BuildsSnapshot::from_bytes)
        .transpose()
        .context("builds snapshot")?;
    let matchups = raw
        .matchups
        .as_deref()
        .map(MatchupsSnapshot::from_bytes)
        .transpose()
        .context("matchups snapshot")?;
    let matrix = raw
        .matrix
        .as_deref()
        .map(DraftMatrix::from_bytes)
        .transpose()
        .context("draft matrix")?;
    from_parts(meta, builds, matchups, matrix)
}

fn fingerprint(raw: &RawFiles) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    hash_part(&mut hasher, raw.meta.as_deref());
    hash_part(&mut hasher, raw.builds.as_deref());
    hash_part(&mut hasher, raw.matchups.as_deref());
    hash_part(&mut hasher, raw.matrix.as_deref());
    hasher.finish()
}

fn hash_part(hasher: &mut impl Hasher, bytes: Option<&[u8]>) {
    match bytes {
        Some(bytes) => {
            true.hash(hasher);
            bytes.hash(hasher);
        }
        None => false.hash(hasher),
    }
}

enum SnapshotStoreState {
    Unbooted,
    Booted { fingerprint: u64, patch: String },
}

impl SnapshotStoreState {
    fn unchanged_patch(&self, fingerprint: u64) -> Option<String> {
        match self {
            Self::Booted {
                fingerprint: current,
                patch,
            } if *current == fingerprint => Some(patch.clone()),
            _ => None,
        }
    }

    fn mark_booted(&mut self, fingerprint: u64, patch: String) {
        *self = Self::Booted { fingerprint, patch };
    }
}

pub struct SnapshotStore {
    dir: PathBuf,
    current: ArcSwap<LoadedSnapshots>,
    state: Mutex<SnapshotStoreState>,
}

impl SnapshotStore {
    pub fn new(dir: impl Into<PathBuf>) -> Arc<Self> {
        Arc::new(Self {
            dir: dir.into(),
            current: ArcSwap::from_pointee(LoadedSnapshots::empty()),
            state: Mutex::new(SnapshotStoreState::Unbooted),
        })
    }

    pub fn load(&self) -> arc_swap::Guard<Arc<LoadedSnapshots>> {
        self.current.load()
    }

    fn unchanged_patch(&self, fingerprint: u64) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .unchanged_patch(fingerprint)
    }

    fn mark_booted(&self, fingerprint: u64, patch: String) {
        self.state
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .mark_booted(fingerprint, patch);
    }

    pub async fn reload(&self) -> Result<ReloadOutcome> {
        let dir = self.dir.clone();
        let raw = tokio::task::spawn_blocking(move || read_raw(&dir))
            .await
            .context("snapshot read task")?;
        let fp = fingerprint(&raw);
        if let Some(patch) = self.unchanged_patch(fp) {
            return Ok(ReloadOutcome {
                changed: false,
                patch,
            });
        }
        let loaded = tokio::task::spawn_blocking(move || parse_raw(raw))
            .await
            .context("snapshot parse task")??;
        let patch = loaded.patch.clone();
        self.current.store(Arc::new(loaded));
        self.mark_booted(fp, patch.clone());
        Ok(ReloadOutcome {
            changed: true,
            patch,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yumyum_core::{
        ANALYTICS_SCHEMA_VERSION, BuildDamageStyle, BuildEntry, BuildQualityMeta,
        BuildsSnapshotIndex, ChampionBuild, DamageType, DraftCounterEntry, LaneMetaChampion,
        RankBucket, RichCounterEntry, RichLaneMetaChampion, RichMatchupEntry, Role,
    };

    fn quality(sample: u32) -> BuildQualityMeta {
        BuildQualityMeta {
            sample_matches: sample,
            timeline_matches: sample,
            shrunk_win_rate: 0.53,
            wr_ci_low: 0.48,
            wr_ci_high: 0.58,
            avg_core_completion_secs: vec![720],
            avg_game_duration_secs: 1800,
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
            wins: 50,
            matches: 100,
            primary_style_id: 8200,
            sub_style_id: 8300,
            perk_ids: vec![8112],
            stat_shards: vec![5008],
            summoner_spells: [4, 14],
            skill_order: "Q".to_string(),
            skill_priority: "QWE".to_string(),
            starting_items: vec![1056],
            core_items: vec![if opponent.is_some() { 6655 } else { 3089 }],
            fourth_options: Vec::new(),
            fifth_options: Vec::new(),
            sixth_options: Vec::new(),
        }
    }

    fn lane(id: u32, name: &str, gd15: f32) -> RichLaneMetaChampion {
        RichLaneMetaChampion {
            champion_id: id,
            champion_name: name.to_string(),
            role: Role::Mid,
            win_rate: 0.52,
            pick_rate: 0.08,
            ban_rate: 0.04,
            role_rate: 0.9,
            kda: 2.4,
            play: 400,
            wins: 210,
            tier: 1,
            rank: 1,
            is_rip: false,
            shrunk_win_rate: 0.515,
            wr_ci_low: 0.49,
            wr_ci_high: 0.55,
            presence: 0.12,
            power_score: 1.1,
            damage_type: DamageType::Ap,
            physical_dmg_share: 0.1,
            magic_dmg_share: 0.8,
            true_dmg_share: 0.1,
            avg_gd15: gd15,
            avg_csd15: 2.0,
        }
    }

    #[test]
    fn build_lookup_matches_the_core_index_and_meta_falls_back() {
        let builds = BuildsSnapshot {
            schema_version: ANALYTICS_SCHEMA_VERSION,
            patch: "16.1".to_string(),
            generated_at_epoch: 1,
            matches_analyzed: 10,
            timeline_matches_analyzed: 4,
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
                    metadata: quality(100),
                },
            ],
        };
        let loaded = from_parts(None, Some(builds.clone()), None, None).unwrap();
        let index = BuildsSnapshotIndex::build(&builds);
        for bucket in BUCKETS {
            for opponent in [None, Some(238), Some(1)] {
                let core = index.lookup(103, Role::Mid, QueueType::RankedSolo, bucket, opponent);
                let ours = lookup_build(
                    &loaded.builds,
                    103,
                    Role::Mid,
                    QueueType::RankedSolo,
                    bucket,
                    opponent,
                );
                assert_eq!(
                    core.map(|hit| (
                        hit.entry.rank_bucket,
                        hit.matchup_specific,
                        hit.fallback_bucket
                    )),
                    ours.map(|hit| (hit.slot.bucket, hit.matchup_specific, hit.fallback))
                );
            }
        }
        let garen = loaded
            .build(
                266,
                Role::Top,
                QueueType::RankedSolo,
                RankBucket::MasterPlus,
                None,
                false,
            )
            .unwrap();
        assert_eq!(garen.fallback, Some(RankBucket::All));
        assert!(
            String::from_utf8(garen.bytes.to_vec())
                .unwrap()
                .contains("garen-all")
        );

        let meta = MetaSnapshot {
            schema_version: ANALYTICS_SCHEMA_VERSION,
            patch: "16.1".to_string(),
            generated_at_epoch: 1,
            matches_analyzed: 1000,
            regions: vec!["euw1".to_string()],
            buckets: vec![
                MetaBucketSlice {
                    queue: QueueType::RankedSolo,
                    rank_bucket: RankBucket::EmeraldPlus,
                    matches_analyzed: 10,
                    lanes: vec![lane(999, "ThinChamp", 0.0)],
                },
                MetaBucketSlice {
                    queue: QueueType::RankedSolo,
                    rank_bucket: RankBucket::All,
                    matches_analyzed: 1000,
                    lanes: vec![lane(103, "Ahri", 12.5)],
                },
            ],
        };
        let loaded = from_parts(Some(meta), None, None, None).unwrap();
        let plain = loaded
            .meta(QueueType::RankedSolo, RankBucket::EmeraldPlus, false)
            .unwrap();
        let body = String::from_utf8(plain.bytes.to_vec()).unwrap();
        assert!(body.contains("Ahri"));
        assert!(!body.contains("ThinChamp"));
        assert!(!body.contains("avg_gd15"));
        assert_eq!(plain.fallback, Some(RankBucket::All));
        let rich = loaded
            .meta(QueueType::RankedSolo, RankBucket::EmeraldPlus, true)
            .unwrap();
        let rich_body = String::from_utf8(rich.bytes.to_vec()).unwrap();
        assert!(rich_body.contains("avg_gd15"));
        assert!(rich_body.contains("wr_ci_low"));

        let matchups = MatchupsSnapshot {
            schema_version: ANALYTICS_SCHEMA_VERSION,
            patch: "16.1".to_string(),
            generated_at_epoch: 1,
            matches_analyzed: 20,
            entries: vec![RichMatchupEntry {
                champion_id: 11,
                role: Role::Mid,
                queue: QueueType::RankedSolo,
                rank_bucket: RankBucket::All,
                damage_type: DamageType::Ad,
                physical_dmg_share: 0.8,
                magic_dmg_share: 0.1,
                true_dmg_share: 0.1,
                weak_counters: vec![RichCounterEntry {
                    champion_id: 103,
                    champion_name: "Ahri".to_string(),
                    my_win_rate: 0.47,
                    counter_win_rate: 0.53,
                    delta_win_rate: -0.04,
                    wr_ci_low: 0.42,
                    wr_ci_high: 0.52,
                    play: 80,
                    gd15: Some(-120.0),
                    csd15: None,
                    xpd15: None,
                    solo_kill_diff15: None,
                }],
                strong_counters: Vec::new(),
                synergies: Vec::new(),
            }],
        };
        let loaded = from_parts(None, None, Some(matchups), None).unwrap();
        let intel = loaded
            .matchup(
                11,
                Role::Mid,
                QueueType::RankedSolo,
                RankBucket::MasterPlus,
                false,
            )
            .unwrap();
        assert_eq!(intel.fallback, Some(RankBucket::All));
        let text = String::from_utf8(intel.bytes.to_vec()).unwrap();
        assert!(text.contains("Ahri"));
        assert!(!text.contains("wr_ci_low"));
        let _ = DraftCounterEntry {
            champion_id: 1,
            champion_name: String::new(),
            my_win_rate: 0.0,
            counter_win_rate: 0.0,
            play: 0,
        };
        let _ = LaneMetaChampion {
            champion_id: 1,
            champion_name: String::new(),
            role: Role::Mid,
            win_rate: 0.0,
            pick_rate: 0.0,
            ban_rate: 0.0,
            role_rate: 0.0,
            kda: 0.0,
            play: 0,
            wins: 0,
            tier: 1,
            rank: 1,
            is_rip: false,
        };
    }

    #[test]
    fn snapshot_store_boots_once_per_fingerprint() {
        let mut state = SnapshotStoreState::Unbooted;
        assert_eq!(state.unchanged_patch(7), None);
        state.mark_booted(7, "16.1".to_string());
        assert_eq!(state.unchanged_patch(7).as_deref(), Some("16.1"));
        assert_eq!(state.unchanged_patch(8), None);
        state.mark_booted(8, "16.2".to_string());
        assert_eq!(state.unchanged_patch(8).as_deref(), Some("16.2"));
        assert_eq!(state.unchanged_patch(7), None);

        let store = SnapshotStore::new(std::env::temp_dir());
        assert!(matches!(
            *store.state.lock().expect("state"),
            SnapshotStoreState::Unbooted
        ));
        assert_eq!(store.unchanged_patch(0), None);
        store.mark_booted(4, "16.3".to_string());
        assert_eq!(store.unchanged_patch(4).as_deref(), Some("16.3"));
        assert_eq!(store.unchanged_patch(5), None);
    }
}
