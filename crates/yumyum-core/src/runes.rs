//! Patch rune trees and an editor that only produces LCU-valid pages.
//!
//! Row names come from Data Dragon `runesReforged.json`. [`RuneTreeCatalog::builtin`]
//! matches patch 16.24.1 so the editor still works before that file arrives.

use crate::ChampionBuild;
use anyhow::{Context, Result, bail};
use serde::Deserialize;

/// Offense, flex, and defense stat shards. The same id can appear on two rows.
pub const STAT_SHARD_ROWS: [&[StatShardOption]; 3] = [
    &[
        StatShardOption {
            id: 5008,
            name: "Adaptive Force",
            short: "Adaptive",
        },
        StatShardOption {
            id: 5005,
            name: "Attack Speed",
            short: "AS",
        },
        StatShardOption {
            id: 5007,
            name: "Ability Haste",
            short: "AH",
        },
    ],
    &[
        StatShardOption {
            id: 5008,
            name: "Adaptive Force",
            short: "Adaptive",
        },
        StatShardOption {
            id: 5010,
            name: "Move Speed",
            short: "MS",
        },
        StatShardOption {
            id: 5001,
            name: "Health Scaling",
            short: "HP+",
        },
    ],
    &[
        StatShardOption {
            id: 5011,
            name: "Health",
            short: "HP",
        },
        StatShardOption {
            id: 5013,
            name: "Tenacity & Slow Resist",
            short: "Tenacity",
        },
        StatShardOption {
            id: 5001,
            name: "Health Scaling",
            short: "HP+",
        },
    ],
];

const STYLE_ORDER: [u32; 5] = [8000, 8100, 8200, 8400, 8300];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatShardOption {
    pub id: u32,
    pub name: &'static str,
    pub short: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuneOption {
    pub id: u32,
    pub name: String,
    pub short: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuneTree {
    pub id: u32,
    pub name: String,
    pub keystones: Vec<RuneOption>,
    /// Three minor rows. Secondary pages pick one perk from each of two different rows.
    pub rows: [Vec<RuneOption>; 3],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuneTreeCatalog {
    trees: Vec<RuneTree>,
}

impl RuneTreeCatalog {
    pub fn trees(&self) -> &[RuneTree] {
        &self.trees
    }

    pub fn tree(&self, id: u32) -> Option<&RuneTree> {
        self.trees.iter().find(|tree| tree.id == id)
    }

    /// Precision, Domination, Sorcery, Resolve, and Inspiration as of patch 16.24.1.
    pub fn builtin() -> Self {
        Self {
            trees: vec![
                tree(
                    8000,
                    "Precision",
                    &[
                        (8005, "Press the Attack"),
                        (8008, "Lethal Tempo"),
                        (8021, "Fleet Footwork"),
                        (8010, "Conqueror"),
                    ],
                    &[
                        &[
                            (9101, "Absorb Life"),
                            (9111, "Triumph"),
                            (8009, "Presence of Mind"),
                        ],
                        &[
                            (9104, "Legend: Alacrity"),
                            (9105, "Legend: Haste"),
                            (9103, "Legend: Bloodline"),
                        ],
                        &[
                            (8014, "Coup de Grace"),
                            (8017, "Cut Down"),
                            (8299, "Last Stand"),
                        ],
                    ],
                ),
                tree(
                    8100,
                    "Domination",
                    &[
                        (8112, "Electrocute"),
                        (8128, "Dark Harvest"),
                        (9923, "Hail of Blades"),
                    ],
                    &[
                        &[
                            (8126, "Cheap Shot"),
                            (8139, "Taste of Blood"),
                            (8143, "Sudden Impact"),
                        ],
                        &[
                            (8137, "Sixth Sense"),
                            (8140, "Grisly Mementos"),
                            (8141, "Deep Ward"),
                        ],
                        &[
                            (8135, "Treasure Hunter"),
                            (8105, "Relentless Hunter"),
                            (8106, "Ultimate Hunter"),
                        ],
                    ],
                ),
                tree(
                    8200,
                    "Sorcery",
                    &[
                        (8214, "Summon Aery"),
                        (8229, "Arcane Comet"),
                        (8230, "Stormraider's Surge"),
                        (8992, "Deathfire Touch"),
                    ],
                    &[
                        &[
                            (8224, "Axiom Arcanist"),
                            (8226, "Manaflow Band"),
                            (8275, "Nimbus Cloak"),
                        ],
                        &[
                            (8210, "Transcendence"),
                            (8234, "Celerity"),
                            (8233, "Absolute Focus"),
                        ],
                        &[
                            (8237, "Scorch"),
                            (8232, "Waterwalking"),
                            (8236, "Gathering Storm"),
                        ],
                    ],
                ),
                tree(
                    8400,
                    "Resolve",
                    &[
                        (8437, "Grasp of the Undying"),
                        (8439, "Aftershock"),
                        (8465, "Guardian"),
                    ],
                    &[
                        &[
                            (8446, "Demolish"),
                            (8463, "Font of Life"),
                            (8401, "Shield Bash"),
                        ],
                        &[
                            (8429, "Conditioning"),
                            (8444, "Second Wind"),
                            (8473, "Bone Plating"),
                        ],
                        &[
                            (8451, "Overgrowth"),
                            (8453, "Revitalize"),
                            (8242, "Unflinching"),
                        ],
                    ],
                ),
                tree(
                    8300,
                    "Inspiration",
                    &[
                        (8351, "Glacial Augment"),
                        (8360, "Unsealed Spellbook"),
                        (8369, "First Strike"),
                    ],
                    &[
                        &[
                            (8306, "Hextech Flashtraption"),
                            (8304, "Magical Footwear"),
                            (8321, "Cash Back"),
                        ],
                        &[
                            (8313, "Triple Tonic"),
                            (8352, "Time Warp Tonic"),
                            (8345, "Biscuit Delivery"),
                        ],
                        &[
                            (8347, "Cosmic Insight"),
                            (8410, "Approach Velocity"),
                            (8316, "Jack Of All Trades"),
                        ],
                    ],
                ),
            ],
        }
    }

    /// Parses Data Dragon `runesReforged.json`. The first slot is the keystone row.
    pub fn from_ddragon_json(raw: &str) -> Result<Self> {
        let raw_trees: Vec<RawTree> =
            serde_json::from_str(raw).context("parse runesReforged.json")?;
        let mut trees = Vec::new();
        for raw_tree in raw_trees {
            let Some(tree) = raw_tree.into_tree() else {
                continue;
            };
            if trees
                .iter()
                .any(|existing: &RuneTree| existing.id == tree.id)
            {
                continue;
            }
            trees.push(tree);
        }
        if trees.len() < 2 {
            bail!("runesReforged.json did not contain two rune trees");
        }
        trees.sort_by_key(|tree| (style_rank(tree.id), tree.id));
        Ok(Self { trees })
    }
}

/// A rune page that stays inside Riot's selection rules.
///
/// `secondary_perks` is oldest-first. Picking a new row drops index 0.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditableRunePage {
    pub primary_style_id: u32,
    pub sub_style_id: u32,
    pub primary_perks: [u32; 4],
    pub secondary_perks: [u32; 2],
    pub stat_shards: [u32; 3],
}

impl EditableRunePage {
    pub fn from_build(build: &ChampionBuild, catalog: &RuneTreeCatalog) -> Self {
        let Some(primary) = resolve_tree(catalog, build.primary_style_id) else {
            return Self::blank();
        };
        let sub = if build.sub_style_id != primary.id {
            catalog.tree(build.sub_style_id)
        } else {
            None
        };
        let Some(sub) = sub.or_else(|| other_tree(catalog, primary.id)) else {
            return Self::blank();
        };
        let perks = build.perk_ids.as_slice();
        Self {
            primary_style_id: primary.id,
            sub_style_id: sub.id,
            primary_perks: [
                pick_slot(&primary.keystones, perks.first().copied(), perks),
                pick_slot(&primary.rows[0], perks.get(1).copied(), perks),
                pick_slot(&primary.rows[1], perks.get(2).copied(), perks),
                pick_slot(&primary.rows[2], perks.get(3).copied(), perks),
            ],
            secondary_perks: secondary_from(sub, perks),
            stat_shards: [
                pick_shard(0, build.stat_shards.first().copied()),
                pick_shard(1, build.stat_shards.get(1).copied()),
                pick_shard(2, build.stat_shards.get(2).copied()),
            ],
        }
    }

    pub fn apply_to_build(&self, build: &ChampionBuild) -> ChampionBuild {
        let mut next = build.clone();
        next.primary_style_id = self.primary_style_id;
        next.sub_style_id = self.sub_style_id;
        next.perk_ids = self
            .primary_perks
            .into_iter()
            .chain(self.secondary_perks)
            .collect();
        next.stat_shards = self.stat_shards.to_vec();
        next
    }

    pub fn select_primary_tree(&mut self, style_id: u32, catalog: &RuneTreeCatalog) {
        if style_id == self.primary_style_id {
            return;
        }
        let Some(tree) = catalog.tree(style_id).filter(|tree| tree_ready(tree)) else {
            return;
        };
        self.primary_style_id = style_id;
        self.primary_perks = default_primary(tree);
        if self.sub_style_id == style_id {
            let Some(other) = other_tree(catalog, style_id) else {
                return;
            };
            self.sub_style_id = other.id;
            self.secondary_perks = default_secondary(other);
        }
    }

    /// Sets the keystone (`row_idx == 0`) or a primary minor row (`1..=3`).
    ///
    /// The perk is ignored unless it belongs to that row, so the page cannot
    /// leave the tree the LCU will accept.
    pub fn select_primary_perk(&mut self, row_idx: usize, perk_id: u32, catalog: &RuneTreeCatalog) {
        let Some(tree) = catalog.tree(self.primary_style_id) else {
            return;
        };
        let options = match row_idx {
            0 => tree.keystones.as_slice(),
            1..=3 => tree.rows.get(row_idx - 1).map(Vec::as_slice).unwrap_or(&[]),
            _ => return,
        };
        if options.iter().any(|opt| opt.id == perk_id) {
            self.primary_perks[row_idx] = perk_id;
        }
    }

    pub fn select_secondary_tree(&mut self, style_id: u32, catalog: &RuneTreeCatalog) {
        if style_id == self.primary_style_id || style_id == self.sub_style_id {
            return;
        }
        let Some(tree) = catalog.tree(style_id).filter(|tree| tree_ready(tree)) else {
            return;
        };
        self.sub_style_id = style_id;
        self.secondary_perks = default_secondary(tree);
    }

    /// Keeps the two secondary perks on two different minor rows.
    ///
    /// A click in an already chosen row replaces that row's perk. A click in the
    /// remaining row drops the oldest pick (`secondary_perks[0]`).
    pub fn select_secondary_perk(
        &mut self,
        row_idx: usize,
        perk_id: u32,
        catalog: &RuneTreeCatalog,
    ) {
        let Some(tree) = catalog.tree(self.sub_style_id) else {
            return;
        };
        let Some(row) = tree.rows.get(row_idx) else {
            return;
        };
        if !row.iter().any(|opt| opt.id == perk_id) || self.secondary_perks.contains(&perk_id) {
            return;
        }
        if let Some(slot) = self
            .secondary_perks
            .iter()
            .position(|id| minor_row(tree, *id) == Some(row_idx))
        {
            self.secondary_perks[slot] = perk_id;
            return;
        }
        self.secondary_perks = [self.secondary_perks[1], perk_id];
    }

    pub fn select_stat_shard(&mut self, row_idx: usize, shard_id: u32) {
        let Some(row) = STAT_SHARD_ROWS.get(row_idx) else {
            return;
        };
        if row.iter().any(|opt| opt.id == shard_id) {
            self.stat_shards[row_idx] = shard_id;
        }
    }

    pub fn is_valid(&self, catalog: &RuneTreeCatalog) -> bool {
        let Some(primary) = catalog.tree(self.primary_style_id) else {
            return false;
        };
        let Some(secondary) = catalog.tree(self.sub_style_id) else {
            return false;
        };
        if primary.id == secondary.id || !tree_ready(primary) || !tree_ready(secondary) {
            return false;
        }
        if !slot_contains(&primary.keystones, self.primary_perks[0]) {
            return false;
        }
        for (idx, perk) in self.primary_perks[1..].iter().enumerate() {
            if !slot_contains(&primary.rows[idx], *perk) {
                return false;
            }
        }
        let Some(row_a) = minor_row(secondary, self.secondary_perks[0]) else {
            return false;
        };
        let Some(row_b) = minor_row(secondary, self.secondary_perks[1]) else {
            return false;
        };
        if row_a == row_b || self.secondary_perks[0] == self.secondary_perks[1] {
            return false;
        }
        self.stat_shards
            .iter()
            .enumerate()
            .all(|(idx, shard)| STAT_SHARD_ROWS[idx].iter().any(|opt| opt.id == *shard))
    }

    pub fn differs_from_build(&self, build: &ChampionBuild, catalog: &RuneTreeCatalog) -> bool {
        self != &Self::from_build(build, catalog)
    }

    fn blank() -> Self {
        Self {
            primary_style_id: 0,
            sub_style_id: 0,
            primary_perks: [0; 4],
            secondary_perks: [0; 2],
            stat_shards: [5008, 5008, 5011],
        }
    }
}

fn tree(id: u32, name: &str, keystones: &[(u32, &str)], rows: &[&[(u32, &str)]; 3]) -> RuneTree {
    RuneTree {
        id,
        name: name.to_string(),
        keystones: options(keystones),
        rows: [options(rows[0]), options(rows[1]), options(rows[2])],
    }
}

fn options(items: &[(u32, &str)]) -> Vec<RuneOption> {
    items
        .iter()
        .map(|(id, name)| rune_option(*id, (*name).to_string()))
        .collect()
}

fn rune_option(id: u32, name: String) -> RuneOption {
    let name = if name.is_empty() {
        format!("Rune {id}")
    } else {
        name
    };
    let short = short_name(id, &name);
    RuneOption { id, name, short }
}

fn short_name(id: u32, name: &str) -> String {
    if let Some(short) = known_short(id) {
        return short.to_string();
    }
    if let Some((_, rest)) = name.split_once(':') {
        let rest = rest.trim();
        if !rest.is_empty() {
            return rest.to_string();
        }
    }
    let mut words = name.split_whitespace();
    match (words.next(), words.next()) {
        (Some(first), Some(_)) if name.chars().count() > 16 => first.to_string(),
        _ => name.to_string(),
    }
}

fn known_short(id: u32) -> Option<&'static str> {
    Some(match id {
        8005 => "PTA",
        8008 => "Lethal",
        8009 => "Presence",
        8010 => "Conqueror",
        8014 => "Coup",
        8017 => "Cut Down",
        8021 => "Fleet",
        8105 => "Relentless",
        8106 => "Ultimate",
        8112 => "Electro",
        8126 => "Cheap Shot",
        8128 => "Harvest",
        8135 => "Treasure",
        8137 => "Sixth",
        8139 => "Taste",
        8140 => "Grisly",
        8141 => "Deep Ward",
        8143 => "Sudden",
        8210 => "Transcend",
        8214 => "Aery",
        8224 => "Axiom",
        8226 => "Manaflow",
        8229 => "Comet",
        8230 => "Surge",
        8232 => "Waterwalk",
        8233 => "Focus",
        8234 => "Celerity",
        8236 => "Gathering",
        8237 => "Scorch",
        8242 => "Unflinch",
        8275 => "Nimbus",
        8299 => "Last Stand",
        8304 => "Footwear",
        8306 => "Hexflash",
        8313 => "Tonic",
        8316 => "Jack",
        8321 => "Cash Back",
        8345 => "Biscuit",
        8347 => "Cosmic",
        8351 => "Glacial",
        8352 => "Time Warp",
        8360 => "Spellbook",
        8369 => "First Strike",
        8401 => "Shield",
        8410 => "Approach",
        8429 => "Condition",
        8437 => "Grasp",
        8439 => "Aftershock",
        8444 => "Second Wind",
        8446 => "Demolish",
        8451 => "Overgrowth",
        8453 => "Revitalize",
        8463 => "Font",
        8465 => "Guardian",
        8473 => "Bone",
        8992 => "Deathfire",
        9101 => "Absorb",
        9103 => "Bloodline",
        9104 => "Alacrity",
        9105 => "Haste",
        9111 => "Triumph",
        9923 => "Hail",
        _ => return None,
    })
}

fn style_rank(id: u32) -> usize {
    STYLE_ORDER
        .iter()
        .position(|style| *style == id)
        .unwrap_or(STYLE_ORDER.len())
}

fn tree_ready(tree: &RuneTree) -> bool {
    !tree.keystones.is_empty() && tree.rows.iter().all(|row| !row.is_empty())
}

fn resolve_tree(catalog: &RuneTreeCatalog, id: u32) -> Option<&RuneTree> {
    catalog
        .tree(id)
        .filter(|tree| tree_ready(tree))
        .or_else(|| catalog.trees.iter().find(|tree| tree_ready(tree)))
}

fn other_tree(catalog: &RuneTreeCatalog, avoid: u32) -> Option<&RuneTree> {
    catalog
        .trees
        .iter()
        .find(|tree| tree.id != avoid && tree_ready(tree))
}

fn slot_contains(options: &[RuneOption], id: u32) -> bool {
    options.iter().any(|opt| opt.id == id)
}

fn first_id(options: &[RuneOption]) -> u32 {
    options.first().map(|opt| opt.id).unwrap_or(0)
}

fn pick_slot(options: &[RuneOption], preferred: Option<u32>, candidates: &[u32]) -> u32 {
    if let Some(id) = preferred
        && slot_contains(options, id)
    {
        return id;
    }
    candidates
        .iter()
        .copied()
        .find(|id| slot_contains(options, *id))
        .unwrap_or_else(|| first_id(options))
}

fn pick_shard(row: usize, current: Option<u32>) -> u32 {
    let options = STAT_SHARD_ROWS[row];
    current
        .filter(|id| options.iter().any(|opt| opt.id == *id))
        .unwrap_or(options[0].id)
}

fn minor_row(tree: &RuneTree, perk_id: u32) -> Option<usize> {
    tree.rows.iter().position(|row| slot_contains(row, perk_id))
}

fn default_primary(tree: &RuneTree) -> [u32; 4] {
    [
        first_id(&tree.keystones),
        first_id(&tree.rows[0]),
        first_id(&tree.rows[1]),
        first_id(&tree.rows[2]),
    ]
}

fn default_secondary(tree: &RuneTree) -> [u32; 2] {
    let mut ids = Vec::with_capacity(2);
    for row in &tree.rows {
        if let Some(opt) = row.first() {
            ids.push(opt.id);
        }
        if ids.len() == 2 {
            break;
        }
    }
    match ids.as_slice() {
        [a, b] => [*a, *b],
        [a] => [*a, 0],
        _ => [0, 0],
    }
}

fn secondary_from(tree: &RuneTree, candidates: &[u32]) -> [u32; 2] {
    let mut picked = Vec::with_capacity(2);
    for &id in candidates {
        let Some(row) = minor_row(tree, id) else {
            continue;
        };
        if picked
            .iter()
            .any(|&existing| minor_row(tree, existing) == Some(row))
        {
            continue;
        }
        picked.push(id);
        if picked.len() == 2 {
            return [picked[0], picked[1]];
        }
    }
    let defaults = default_secondary(tree);
    if picked.is_empty() {
        return defaults;
    }
    let have = minor_row(tree, picked[0]);
    let other = defaults
        .into_iter()
        .find(|id| minor_row(tree, *id) != have)
        .unwrap_or(0);
    [picked[0], other]
}

#[derive(Debug, Deserialize)]
struct RawTree {
    id: u32,
    #[serde(default)]
    name: String,
    #[serde(default)]
    slots: Vec<RawSlot>,
}

impl RawTree {
    fn into_tree(self) -> Option<RuneTree> {
        if self.slots.len() < 4 {
            return None;
        }
        let mut slots = self.slots.into_iter();
        let keystones = slots.next()?.into_options();
        let rows = [
            slots.next()?.into_options(),
            slots.next()?.into_options(),
            slots.next()?.into_options(),
        ];
        let tree = RuneTree {
            id: self.id,
            name: if self.name.is_empty() {
                format!("Style {}", self.id)
            } else {
                self.name
            },
            keystones,
            rows,
        };
        tree_ready(&tree).then_some(tree)
    }
}

#[derive(Debug, Deserialize)]
struct RawSlot {
    #[serde(default)]
    runes: Vec<RawRune>,
}

impl RawSlot {
    fn into_options(self) -> Vec<RuneOption> {
        self.runes
            .into_iter()
            .filter(|rune| rune.id != 0)
            .map(|rune| rune_option(rune.id, rune.name))
            .collect()
    }
}

#[derive(Debug, Deserialize)]
struct RawRune {
    id: u32,
    #[serde(default)]
    name: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BuildDamageStyle, QueueType, Role};

    fn catalog() -> RuneTreeCatalog {
        RuneTreeCatalog::builtin()
    }

    fn sample(primary: u32, sub: u32, perks: Vec<u32>, shards: Vec<u32>) -> ChampionBuild {
        ChampionBuild {
            champion_id: 222,
            champion_name: "Jinx".into(),
            role: Role::Adc,
            queue: QueueType::RankedSolo,
            opponent_champion_id: None,
            style: BuildDamageStyle::Recommended,
            label: "Recommended".into(),
            patch: "16.24".into(),
            wins: 10,
            matches: 20,
            primary_style_id: primary,
            sub_style_id: sub,
            perk_ids: perks,
            stat_shards: shards,
            summoner_spells: [4, 7],
            skill_order: "Q".into(),
            skill_priority: "QWE".into(),
            starting_items: vec![],
            core_items: vec![3031],
            fourth_options: vec![],
            fifth_options: vec![],
            sixth_options: vec![],
        }
    }

    fn jinx_page(cat: &RuneTreeCatalog) -> (ChampionBuild, EditableRunePage) {
        let build = sample(
            8000,
            8200,
            vec![8008, 9111, 9104, 8014, 8224, 8210],
            vec![5005, 5008, 5011],
        );
        let page = EditableRunePage::from_build(&build, cat);
        (build, page)
    }

    #[test]
    fn builtin_matches_patch_16_24_trees_and_shards() {
        let cat = catalog();
        assert_eq!(
            cat.trees()
                .iter()
                .map(|tree| (tree.id, tree.name.as_str()))
                .collect::<Vec<_>>(),
            vec![
                (8000, "Precision"),
                (8100, "Domination"),
                (8200, "Sorcery"),
                (8400, "Resolve"),
                (8300, "Inspiration"),
            ]
        );
        let sorcery = cat.tree(8200).unwrap();
        assert_eq!(
            sorcery
                .keystones
                .iter()
                .map(|rune| rune.id)
                .collect::<Vec<_>>(),
            vec![8214, 8229, 8230, 8992]
        );
        assert_eq!(sorcery.keystones[2].name, "Stormraider's Surge");
        assert_eq!(sorcery.keystones[3].name, "Deathfire Touch");
        let domination = cat.tree(8100).unwrap();
        assert_eq!(domination.rows[1][0].name, "Sixth Sense");
        assert_eq!(
            cat.tree(8300).unwrap().rows[2][2].name,
            "Jack Of All Trades"
        );
        assert_eq!(
            STAT_SHARD_ROWS
                .iter()
                .map(|row| row.iter().map(|shard| shard.id).collect::<Vec<_>>())
                .collect::<Vec<_>>(),
            vec![
                vec![5008, 5005, 5007],
                vec![5008, 5010, 5001],
                vec![5011, 5013, 5001]
            ]
        );
        assert_eq!(STAT_SHARD_ROWS[0][1].short, "AS");
        assert_eq!(STAT_SHARD_ROWS[2][1].short, "Tenacity");
    }

    #[test]
    fn from_build_fills_gaps_and_refuses_the_same_tree_twice() {
        let cat = catalog();
        let empty = sample(8000, 8000, vec![], vec![]);
        let page = EditableRunePage::from_build(&empty, &cat);
        assert_eq!(page.primary_style_id, 8000);
        assert_ne!(page.sub_style_id, 8000);
        assert_eq!(page.primary_perks, [8005, 9101, 9104, 8014]);
        assert_eq!(page.stat_shards, [5008, 5008, 5011]);
        assert!(page.is_valid(&cat));

        let unknown = sample(1, 1, vec![999], vec![5005, 4, 5001]);
        let fixed = EditableRunePage::from_build(&unknown, &cat);
        assert_eq!(fixed.primary_style_id, 8000);
        assert_ne!(fixed.sub_style_id, fixed.primary_style_id);
        assert_eq!(fixed.stat_shards[0], 5005);
        assert_eq!(fixed.stat_shards[1], 5008);
        assert_eq!(fixed.stat_shards[2], 5001);
        assert!(fixed.is_valid(&cat));
    }

    #[test]
    fn apply_to_build_roundtrips_a_valid_page() {
        let cat = catalog();
        let (build, page) = jinx_page(&cat);
        assert!(!page.differs_from_build(&build, &cat));
        assert!(page.is_valid(&cat));
        let applied = page.apply_to_build(&build);
        assert_eq!(applied.champion_name, "Jinx");
        assert_eq!(applied.core_items, vec![3031]);
        assert_eq!(applied.primary_style_id, 8000);
        assert_eq!(applied.sub_style_id, 8200);
        assert_eq!(applied.perk_ids, vec![8008, 9111, 9104, 8014, 8224, 8210]);
        assert_eq!(applied.stat_shards, vec![5005, 5008, 5011]);
    }

    #[test]
    fn primary_switch_resets_perks_and_moves_a_colliding_secondary() {
        let cat = catalog();
        let (_, mut page) = jinx_page(&cat);
        page.select_primary_tree(8400, &cat);
        assert_eq!(page.primary_style_id, 8400);
        assert_eq!(page.sub_style_id, 8200);
        assert_eq!(page.primary_perks, [8437, 8446, 8429, 8451]);
        assert_eq!(page.secondary_perks, [8224, 8210]);
        assert!(page.is_valid(&cat));

        page.select_primary_tree(8200, &cat);
        assert_eq!(page.primary_style_id, 8200);
        assert_eq!(page.sub_style_id, 8000);
        assert_eq!(page.primary_perks[0], 8214);
        assert_eq!(page.secondary_perks, [9101, 9104]);
        assert!(page.is_valid(&cat));

        let unchanged = page.clone();
        page.select_primary_tree(8200, &cat);
        page.select_primary_tree(9999, &cat);
        assert_eq!(page, unchanged);
    }

    #[test]
    fn secondary_tree_cannot_match_primary_and_resets_two_rows() {
        let cat = catalog();
        let (_, mut page) = jinx_page(&cat);
        let before = page.clone();
        page.select_secondary_tree(page.primary_style_id, &cat);
        assert_eq!(page, before);

        page.select_secondary_tree(8300, &cat);
        assert_eq!(page.sub_style_id, 8300);
        assert_eq!(page.secondary_perks, [8306, 8313]);
        assert!(page.is_valid(&cat));
    }

    #[test]
    fn secondary_clicks_replace_the_same_row_or_drop_the_oldest() {
        let cat = catalog();
        let (_, mut page) = jinx_page(&cat);
        assert_eq!(page.secondary_perks, [8224, 8210]);

        page.select_secondary_perk(0, 8226, &cat);
        assert_eq!(page.secondary_perks, [8226, 8210]);

        page.select_secondary_perk(1, 8224, &cat);
        assert_eq!(page.secondary_perks, [8226, 8210]);

        let same = page.clone();
        page.select_secondary_perk(0, 8226, &cat);
        assert_eq!(page, same);

        page.select_secondary_perk(2, 8236, &cat);
        assert_eq!(page.secondary_perks, [8210, 8236]);

        page.select_secondary_perk(0, 8224, &cat);
        assert_eq!(page.secondary_perks, [8236, 8224]);

        page.select_secondary_perk(2, 8232, &cat);
        assert_eq!(page.secondary_perks, [8232, 8224]);
        assert!(page.is_valid(&cat));

        page.secondary_perks = [8224, 8226];
        assert!(!page.is_valid(&cat));
    }

    #[test]
    fn primary_perk_and_stat_shard_edits_stay_on_their_row() {
        let cat = catalog();
        let (build, mut page) = jinx_page(&cat);
        page.select_primary_perk(0, 8010, &cat);
        page.select_primary_perk(2, 9105, &cat);
        page.select_primary_perk(0, 9105, &cat);
        page.select_primary_perk(4, 8010, &cat);
        assert_eq!(page.primary_perks, [8010, 9111, 9105, 8014]);

        page.select_stat_shard(0, 5007);
        page.select_stat_shard(1, 5010);
        page.select_stat_shard(2, 5001);
        page.select_stat_shard(0, 5011);
        page.select_stat_shard(3, 5008);
        assert_eq!(page.stat_shards, [5007, 5010, 5001]);
        assert!(page.is_valid(&cat));
        assert!(page.differs_from_build(&build, &cat));

        let applied = page.apply_to_build(&build);
        assert_eq!(applied.perk_ids, vec![8010, 9111, 9105, 8014, 8224, 8210]);
        assert_eq!(applied.stat_shards, vec![5007, 5010, 5001]);
        assert_eq!(applied.primary_style_id, 8000);
        assert_eq!(applied.sub_style_id, 8200);
    }

    #[test]
    fn from_ddragon_json_reads_rows_and_rejects_garbage() {
        let raw = r#"[
            {
                "id": 8100,
                "name": "Domination",
                "slots": [
                    {"runes": [{"id": 8112, "name": "Electrocute"}]},
                    {"runes": [{"id": 8126, "name": "Cheap Shot"}]},
                    {"runes": [{"id": 8137, "name": "Sixth Sense"}]},
                    {"runes": [{"id": 8135, "name": "Treasure Hunter"}]},
                    {"runes": [{"id": 1, "name": "Ignored Extra"}]}
                ]
            },
            {
                "id": 8000,
                "name": "Precision",
                "slots": [
                    {"runes": [{"id": 8005, "name": "Press the Attack"}, {"id": 0, "name": "Skip"}]},
                    {"runes": [{"id": 9111, "name": "Triumph"}]},
                    {"runes": [{"id": 9104, "name": "Legend: Alacrity"}]},
                    {"runes": [{"id": 424242, "name": "A Very Long Rune Name"}]}
                ]
            },
            {
                "id": 8200,
                "name": "Too Small",
                "slots": [{"runes": [{"id": 8214, "name": "Summon Aery"}]}]
            }
        ]"#;
        let cat = RuneTreeCatalog::from_ddragon_json(raw).unwrap();
        assert_eq!(
            cat.trees().iter().map(|tree| tree.id).collect::<Vec<_>>(),
            vec![8000, 8100]
        );
        let precision = cat.tree(8000).unwrap();
        assert_eq!(precision.keystones.len(), 1);
        assert_eq!(precision.keystones[0].short, "PTA");
        assert_eq!(precision.rows[1][0].short, "Alacrity");
        assert_eq!(precision.rows[2][0].name, "A Very Long Rune Name");
        assert_eq!(precision.rows[2][0].short, "A");
        assert!(cat.tree(8200).is_none());

        let build = sample(
            8000,
            8100,
            vec![8005, 9111, 9104, 424242, 8126, 8137],
            vec![],
        );
        let page = EditableRunePage::from_build(&build, &cat);
        assert!(page.is_valid(&cat));
        assert_eq!(page.secondary_perks, [8126, 8137]);
        let applied = page.apply_to_build(&build);
        assert_eq!(applied.perk_ids[4..], [8126, 8137]);

        assert!(RuneTreeCatalog::from_ddragon_json("not json").is_err());
        assert!(RuneTreeCatalog::from_ddragon_json("[]").is_err());
    }
}
