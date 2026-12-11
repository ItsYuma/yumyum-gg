use crate::{ItemCatalog, QueueType, Role};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BuildDamageStyle {
    #[default]
    Recommended,
    Ap,
    Tank,
    Ad,
    Crit,
    Lethality,
    Onhit,
    Pro,
}

impl BuildDamageStyle {
    pub const fn ugg_prefix(self) -> Option<&'static str> {
        match self {
            Self::Recommended | Self::Pro => None,
            Self::Ap => Some("ap"),
            Self::Tank => Some("tank"),
            Self::Ad => Some("ad"),
            Self::Crit => Some("crit"),
            Self::Lethality => Some("lethality"),
            Self::Onhit => Some("onhit"),
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Recommended => "Recommended",
            Self::Ap => "AP",
            Self::Tank => "Tank",
            Self::Ad => "AD",
            Self::Crit => "Crit",
            Self::Lethality => "Lethality",
            Self::Onhit => "On-Hit",
            Self::Pro => "Pro Build",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ItemOption {
    pub item_id: u32,
    pub wins: u32,
    pub matches: u32,
}

impl ItemOption {
    pub fn win_rate(&self) -> f32 {
        if self.matches == 0 {
            0.0
        } else {
            100.0 * self.wins as f32 / self.matches as f32
        }
    }
}

/// Complete decoded champion build (matches U.GG's 13-element tuple schema + pro build normalization).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChampionBuild {
    pub champion_id: u32,
    pub champion_name: String,
    pub role: Role,
    pub queue: QueueType,
    pub opponent_champion_id: Option<u32>,
    pub style: BuildDamageStyle,
    pub label: String,
    pub patch: String,
    pub wins: u32,
    pub matches: u32,

    // Runes & Shards
    pub primary_style_id: u32,
    pub sub_style_id: u32,
    pub perk_ids: Vec<u32>,
    pub stat_shards: Vec<u32>,

    // Summoner spells
    pub summoner_spells: [u32; 2],

    // Skill order
    pub skill_order: String,    // e.g. "QWEQQRQWQWRWEE..."
    pub skill_priority: String, // e.g. "QWE"

    // Items
    pub starting_items: Vec<u32>,
    pub core_items: Vec<u32>,
    pub fourth_options: Vec<ItemOption>,
    pub fifth_options: Vec<ItemOption>,
    pub sixth_options: Vec<ItemOption>,
}

impl ChampionBuild {
    pub fn win_rate(&self) -> f32 {
        if self.matches == 0 {
            0.0
        } else {
            100.0 * self.wins as f32 / self.matches as f32
        }
    }

    /// Unique key used to latch LCU auto-import so unchanged builds are not rewritten.
    pub fn import_key(&self) -> String {
        format!(
            "{}:{:?}:{:?}:{:?}:{:?}:{:?}",
            self.champion_id,
            self.role,
            self.opponent_champion_id,
            self.style,
            self.core_items,
            self.perk_ids
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BuildRowHighlight {
    Starting,
    CoreAndFourth,
    FourthAndFifth,
    FifthAndSixth,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextBuyAdvice {
    pub item_id: u32,
    pub item_name: String,
    pub total_gold: u32,
    pub remaining_gold: u32,
    pub gold_needed_from_pocket: u32,
    pub affordable_now: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildProgress {
    pub completed_count: usize,
    pub highlight: BuildRowHighlight,
    pub owned_item_ids: Vec<u32>,
    pub next_buy: Option<NextBuyAdvice>,
}

/// Evaluates live player inventory against the active `ChampionBuild`:
/// 1. Matches U.GG's completed-item row progression (drops Poro-Snax 2052, counts completed items).
/// 2. Upgrades beyond U.GG by finding the first unowned Core / Situational item and calculating
///    exact remaining recipe gold via Data Dragon component trees + `current_gold`.
pub fn compute_build_progress(
    build: &ChampionBuild,
    owned_item_ids: &[u32],
    current_gold: f64,
    catalog: &ItemCatalog,
) -> BuildProgress {
    const PORO_SNAX_ID: u32 = 2052;
    let filtered: Vec<u32> = owned_item_ids
        .iter()
        .copied()
        .filter(|&id| id != 0 && id != PORO_SNAX_ID)
        .collect();

    let completed_count = filtered
        .iter()
        .filter(|&&id| catalog.is_completed(id))
        .count();

    let highlight = match completed_count {
        0 => BuildRowHighlight::Starting,
        1..=3 => BuildRowHighlight::CoreAndFourth,
        4 => BuildRowHighlight::FourthAndFifth,
        _ => BuildRowHighlight::FifthAndSixth,
    };

    // Determine next target item: walk core items first, then top 4th/5th/6th option not yet owned.
    let mut candidate_sequence: Vec<u32> = build.core_items.clone();
    if let Some(opt) = build.fourth_options.first() {
        candidate_sequence.push(opt.item_id);
    }
    if let Some(opt) = build.fifth_options.first() {
        candidate_sequence.push(opt.item_id);
    }
    if let Some(opt) = build.sixth_options.first() {
        candidate_sequence.push(opt.item_id);
    }

    let next_target = candidate_sequence
        .into_iter()
        .find(|id| !filtered.contains(id));

    let pocket = current_gold.max(0.0).floor() as u32;
    let next_buy = next_target.map(|item_id| {
        let total_gold = catalog.total_gold(item_id);
        let remaining_gold = catalog.remaining_gold_for(item_id, &filtered);
        let gold_needed_from_pocket = remaining_gold.saturating_sub(pocket);
        NextBuyAdvice {
            item_id,
            item_name: catalog.name(item_id).to_string(),
            total_gold,
            remaining_gold,
            gold_needed_from_pocket,
            affordable_now: pocket >= remaining_gold && remaining_gold > 0,
        }
    });

    BuildProgress {
        completed_count,
        highlight,
        owned_item_ids: filtered,
        next_buy,
    }
}

/// Minimum summoner level required to equip a given spell (matches U.GG `262.js` / window-web).
pub const fn summoner_spell_unlock_level(spell_id: u32) -> u32 {
    match spell_id {
        6 | 7 => 1,       // Ghost, Heal
        21 | 3 => 4,      // Barrier, Exhaust
        13 | 32 => 6,     // Clarity, Snowball
        4 | 12 => 7,      // Flash, Teleport
        1 | 14 | 11 => 9, // Cleanse, Ignite, Smite
        _ => 1,
    }
}

/// Orders `[spell1, spell2]` respecting `flash_on_f` (Flash = 4) and `swap_other_spells`.
pub const fn order_summoner_spells(
    spells: [u32; 2],
    flash_on_f: bool,
    swap_other_spells: bool,
) -> (u32, u32) {
    const FLASH: u32 = 4;
    let [a, b] = spells;
    if a == FLASH || b == FLASH {
        let other = if a == FLASH { b } else { a };
        if flash_on_f {
            (other, FLASH)
        } else {
            (FLASH, other)
        }
    } else if swap_other_spells {
        (b, a)
    } else {
        (a, b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ItemEntry;

    #[test]
    fn computes_component_remaining_gold_and_row_highlight() {
        let catalog = ItemCatalog::from_entries(
            "15.24.1",
            vec![
                ItemEntry {
                    id: 1038,
                    name: "B. F. Sword".into(),
                    total_gold: 1300,
                    base_gold: 1300,
                    sell_gold: 910,
                    from: vec![],
                    into: vec![3031],
                    is_boot: false,
                    is_consumable: false,
                    is_special_recipe: false,
                    is_ornn_upgrade: false,
                },
                ItemEntry {
                    id: 1037,
                    name: "Pickaxe".into(),
                    total_gold: 875,
                    base_gold: 875,
                    sell_gold: 612,
                    from: vec![],
                    into: vec![3031],
                    is_boot: false,
                    is_consumable: false,
                    is_special_recipe: false,
                    is_ornn_upgrade: false,
                },
                ItemEntry {
                    id: 3031,
                    name: "Infinity Edge".into(),
                    total_gold: 3600,
                    base_gold: 1425,
                    sell_gold: 2520,
                    from: vec![1038, 1037],
                    into: vec![],
                    is_boot: false,
                    is_consumable: false,
                    is_special_recipe: false,
                    is_ornn_upgrade: false,
                },
            ],
        );
        let build = ChampionBuild {
            champion_id: 222,
            champion_name: "Jinx".into(),
            role: Role::Adc,
            queue: QueueType::RankedSolo,
            opponent_champion_id: None,
            style: BuildDamageStyle::Recommended,
            label: "Recommended".into(),
            patch: "15_24".into(),
            wins: 520,
            matches: 1000,
            primary_style_id: 8000,
            sub_style_id: 8200,
            perk_ids: vec![8008, 9111, 9104, 8014, 8234, 8236],
            stat_shards: vec![5005, 5008, 5011],
            summoner_spells: [4, 21],
            skill_order: "QWEQQRQWQWRWEE".into(),
            skill_priority: "QWE".into(),
            starting_items: vec![1055, 2003],
            core_items: vec![3031],
            fourth_options: vec![],
            fifth_options: vec![],
            sixth_options: vec![],
        };

        // Owns BF Sword (1300) and has 2400 gold in pocket -> needs 2300 remaining -> affordable!
        let prog = compute_build_progress(&build, &[1038, 2052], 2400.0, &catalog);
        assert_eq!(prog.completed_count, 0);
        assert_eq!(prog.highlight, BuildRowHighlight::Starting);
        let next = prog.next_buy.unwrap();
        assert_eq!(next.item_id, 3031);
        assert_eq!(next.remaining_gold, 2300);
        assert!(next.affordable_now);
        assert_eq!(next.gold_needed_from_pocket, 0);
    }
}
