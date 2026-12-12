//! Gzipped snapshot files written next to the draft matrix.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use yumyum_core::DraftMatrix;

use crate::aggregate::AnalyticsBundle;

pub fn draft_matrix_path(dir: &Path) -> PathBuf {
    dir.join("draft-matrix.json.gz")
}

pub fn meta_path(dir: &Path) -> PathBuf {
    dir.join("meta.json.gz")
}

pub fn builds_path(dir: &Path) -> PathBuf {
    dir.join("builds.json.gz")
}

pub fn matchups_path(dir: &Path) -> PathBuf {
    dir.join("matchups.json.gz")
}

pub fn write_bundle(dir: &Path, matrix: &DraftMatrix, bundle: &AnalyticsBundle) -> Result<()> {
    if !dir.as_os_str().is_empty() {
        std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    }
    write_bytes(
        &draft_matrix_path(dir),
        &matrix.to_gzip_bytes().context("gzip draft matrix")?,
    )?;
    write_bytes(
        &meta_path(dir),
        &bundle.meta.to_gzip_bytes().context("gzip meta snapshot")?,
    )?;
    write_bytes(
        &builds_path(dir),
        &bundle
            .builds
            .to_gzip_bytes()
            .context("gzip builds snapshot")?,
    )?;
    write_bytes(
        &matchups_path(dir),
        &bundle
            .matchups
            .to_gzip_bytes()
            .context("gzip matchups snapshot")?,
    )?;
    Ok(())
}

pub fn write_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aggregate::AnalyticsAggregator;
    use crate::items::ItemClassifier;
    use crate::parse::{RichMatch, RichParticipant};
    use yumyum_core::{ChampionCatalog, DraftMatrix, Role};

    #[test]
    fn export_dir_round_trips_all_four_gzip_artifacts() {
        let mut player = RichParticipant {
            participant_id: 1,
            champion_id: 103,
            champion_name: "Ahri".into(),
            role: Role::Mid,
            team_id: 100,
            win: true,
            magic_damage: 4_000,
            physical_damage: 1_000,
            total_damage: 5_000,
            champ_level: 14,
            ..RichParticipant::default()
        };
        player.completed_items = vec![(3089, 800)];
        let enemy = RichParticipant {
            participant_id: 2,
            champion_id: 134,
            champion_name: "Syndra".into(),
            role: Role::Mid,
            team_id: 200,
            win: false,
            ..RichParticipant::default()
        };
        let mut aggregator = AnalyticsAggregator::new(1, 1);
        for _ in 0..4 {
            aggregator.push(&RichMatch {
                queue_id: 420,
                duration_secs: 1_500,
                patch: "15.24".into(),
                participants: vec![player.clone(), enemy.clone()],
                avg_tier: "DIAMOND".into(),
                has_timeline: true,
                ..RichMatch::default()
            });
        }
        let bundle = aggregator.finish(
            "15.24",
            &["euw1".into()],
            7,
            &ChampionCatalog::default(),
            &ItemClassifier::fallback(),
        );
        let matrix = DraftMatrix {
            schema_version: yumyum_core::DRAFT_MATRIX_SCHEMA_VERSION,
            patch: "15.24".into(),
            generated_at_epoch: 7,
            matches_analyzed: 0,
            regions: vec!["euw1".into()],
            champions: Vec::new(),
            ally_pairs: Vec::new(),
            enemy_pairs: Vec::new(),
        };
        let dir = std::env::temp_dir().join(format!("yumyum-export-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write_bundle(&dir, &matrix, &bundle).unwrap();
        let matrix_bytes = std::fs::read(draft_matrix_path(&dir)).unwrap();
        let meta_bytes = std::fs::read(meta_path(&dir)).unwrap();
        let builds_bytes = std::fs::read(builds_path(&dir)).unwrap();
        let matchups_bytes = std::fs::read(matchups_path(&dir)).unwrap();
        assert_eq!(DraftMatrix::from_bytes(&matrix_bytes).unwrap(), matrix);
        assert_eq!(
            yumyum_core::MetaSnapshot::from_bytes(&meta_bytes).unwrap(),
            bundle.meta
        );
        assert_eq!(
            yumyum_core::BuildsSnapshot::from_bytes(&builds_bytes).unwrap(),
            bundle.builds
        );
        assert_eq!(
            yumyum_core::MatchupsSnapshot::from_bytes(&matchups_bytes).unwrap(),
            bundle.matchups
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
