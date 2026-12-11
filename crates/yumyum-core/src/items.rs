use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

/// Minimal per-item metadata extracted from Data Dragon `item.json`.
/// Compact by design so the entire catalog occupies < 200 KB in RAM.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemEntry {
    pub id: u32,
    pub name: String,
    pub total_gold: u32,
    pub base_gold: u32,
    pub sell_gold: u32,
    pub from: Vec<u32>,
    pub into: Vec<u32>,
    pub is_boot: bool,
    pub is_consumable: bool,
    pub is_special_recipe: bool,
    pub is_ornn_upgrade: bool,
}

/// Fast O(1) item price, completion, and component-tree catalog.
#[derive(Debug, Clone, Default)]
pub struct ItemCatalog {
    pub patch: String,
    pub items: FxHashMap<u32, ItemEntry>,
    pub completed_ids: FxHashSet<u32>,
}

impl ItemCatalog {
    pub fn from_entries(patch: impl Into<String>, entries: Vec<ItemEntry>) -> Self {
        let mut items: FxHashMap<u32, ItemEntry> =
            FxHashMap::with_capacity_and_hasher(entries.len(), Default::default());
        let mut ornn_ids: FxHashSet<u32> = FxHashSet::default();

        for entry in entries {
            if entry.is_ornn_upgrade {
                ornn_ids.insert(entry.id);
            }
            items.insert(entry.id, entry);
        }

        let mut completed_ids = FxHashSet::default();
        for (&id, item) in &items {
            // Mirrors U.GG's exact completed-item predicate (`je` in overlay-build-order):
            // 1. specialRecipe
            // 2. non-zero base gold & boot with `from`
            // 3. has `from`, `into` is empty (or only upgrades into an Ornn masterwork), and not consumable
            let into_only_ornn =
                !item.into.is_empty() && item.into.iter().all(|target| ornn_ids.contains(target));
            let is_completed = item.is_special_recipe
                || (item.base_gold > 0 && item.is_boot && !item.from.is_empty())
                || (!item.from.is_empty()
                    && (item.into.is_empty() || into_only_ornn)
                    && !item.is_consumable);
            if is_completed {
                completed_ids.insert(id);
            }
        }

        Self {
            patch: patch.into(),
            items,
            completed_ids,
        }
    }

    #[inline]
    pub fn total_gold(&self, item_id: u32) -> u32 {
        self.items.get(&item_id).map_or(0, |e| e.total_gold)
    }

    #[inline]
    pub fn is_completed(&self, item_id: u32) -> bool {
        self.completed_ids.contains(&item_id)
    }

    #[inline]
    pub fn name(&self, item_id: u32) -> &str {
        self.items
            .get(&item_id)
            .map(|e| e.name.as_str())
            .unwrap_or("Unknown Item")
    }

    /// Walks the Data Dragon `from` recipe tree of `target_item_id`, consuming matching
    /// owned items from `owned_counts` so we know exact remaining gold needed to finish `target_item_id`.
    /// This upgrades YumYum.gg beyond U.GG's static row highlight.
    pub fn remaining_gold_for(&self, target_item_id: u32, owned_item_ids: &[u32]) -> u32 {
        let Some(target) = self.items.get(&target_item_id) else {
            return 0;
        };
        let mut owned: FxHashMap<u32, u32> = FxHashMap::default();
        for &id in owned_item_ids {
            *owned.entry(id).or_insert(0) += 1;
        }
        let discount = self.consume_owned_components(target_item_id, &mut owned, 0);
        target.total_gold.saturating_sub(discount)
    }

    fn consume_owned_components(
        &self,
        item_id: u32,
        owned: &mut FxHashMap<u32, u32>,
        depth: u8,
    ) -> u32 {
        if depth > 6 {
            return 0;
        }
        if let Some(count) = owned.get_mut(&item_id)
            && *count > 0
        {
            *count -= 1;
            return self.total_gold(item_id);
        }
        let Some(entry) = self.items.get(&item_id) else {
            return 0;
        };
        let mut saved = 0u32;
        for &child in &entry.from {
            saved += self.consume_owned_components(child, owned, depth + 1);
        }
        saved
    }
}

/// Minimal champion metadata from Data Dragon `champion.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChampionInfo {
    pub id: u32,
    pub key: String,
    pub name: String,
    /// Data Dragon tags such as Fighter, Tank, Mage, Assassin, Marksman, and Support.
    #[serde(default)]
    pub tags: Vec<String>,
    /// Data Dragon `info.attack` on a 0–10 scale.
    #[serde(default)]
    pub attack: u8,
    /// Data Dragon `info.defense` on a 0–10 scale.
    #[serde(default)]
    pub defense: u8,
    /// Data Dragon `info.magic` on a 0–10 scale.
    #[serde(default)]
    pub magic: u8,
    /// Data Dragon `info.difficulty` on a 0–10 scale.
    #[serde(default)]
    pub difficulty: u8,
}

impl ChampionInfo {
    pub fn new(id: u32, key: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id,
            key: key.into(),
            name: name.into(),
            tags: Vec::new(),
            attack: 0,
            defense: 0,
            magic: 0,
            difficulty: 0,
        }
    }

    pub fn with_tags(mut self, tags: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.tags = tags.into_iter().map(Into::into).collect();
        self
    }

    pub fn with_info(mut self, attack: u8, defense: u8, magic: u8, difficulty: u8) -> Self {
        self.attack = attack;
        self.defense = defense;
        self.magic = magic;
        self.difficulty = difficulty;
        self
    }
}

impl Default for ChampionInfo {
    fn default() -> Self {
        Self::new(0, "", "")
    }
}

#[derive(Debug, Clone, Default)]
pub struct ChampionCatalog {
    pub by_id: FxHashMap<u32, ChampionInfo>,
    pub id_by_name: FxHashMap<String, u32>,
}

impl ChampionCatalog {
    pub fn from_entries(entries: Vec<ChampionInfo>) -> Self {
        let mut by_id = FxHashMap::with_capacity_and_hasher(entries.len(), Default::default());
        let mut id_by_name =
            FxHashMap::with_capacity_and_hasher(entries.len() * 2, Default::default());
        for entry in entries {
            id_by_name.insert(entry.name.to_ascii_lowercase(), entry.id);
            id_by_name.insert(entry.key.to_ascii_lowercase(), entry.id);
            by_id.insert(entry.id, entry);
        }
        Self { by_id, id_by_name }
    }

    pub fn name(&self, id: u32) -> &str {
        self.by_id
            .get(&id)
            .map(|c| c.name.as_str())
            .unwrap_or("Unknown")
    }

    pub fn key(&self, id: u32) -> Option<&str> {
        self.by_id.get(&id).map(|c| c.key.as_str())
    }

    pub fn find_id_by_name(&self, raw: &str) -> Option<u32> {
        let needle = raw.trim().to_ascii_lowercase();
        self.id_by_name.get(&needle).copied()
    }

    /// Name or key lookup that ignores spaces, apostrophes, and punctuation.
    pub fn find_id_loose(&self, raw: &str) -> Option<u32> {
        if let Some(id) = self.find_id_by_name(raw) {
            return Some(id);
        }
        let needle = normalize_champion_token(raw);
        if needle.is_empty() {
            return None;
        }
        self.by_id
            .values()
            .find(|champion| {
                normalize_champion_token(&champion.name) == needle
                    || normalize_champion_token(&champion.key) == needle
            })
            .map(|champion| champion.id)
    }

    pub fn find_key_by_name(&self, raw: &str) -> Option<&str> {
        let id = self.find_id_by_name(raw)?;
        self.key(id)
    }
}

fn normalize_champion_token(raw: &str) -> String {
    raw.chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_champion_keys_by_id_and_name() {
        let catalog = ChampionCatalog::from_entries(vec![
            ChampionInfo::new(62, "MonkeyKing", "Wukong"),
            ChampionInfo::new(103, "Ahri", "Ahri"),
        ]);

        assert_eq!(catalog.key(62), Some("MonkeyKing"));
        assert_eq!(catalog.key(103), Some("Ahri"));
        assert_eq!(catalog.key(9999), None);

        assert_eq!(catalog.find_key_by_name("Wukong"), Some("MonkeyKing"));
        assert_eq!(catalog.find_key_by_name("monkeyking"), Some("MonkeyKing"));
        assert_eq!(catalog.find_key_by_name("  ahri "), Some("Ahri"));
        assert_eq!(catalog.find_key_by_name("Missing"), None);
        assert_eq!(catalog.find_id_loose("Kai'Sa"), None);
        assert_eq!(catalog.find_id_loose("wukong"), Some(62));
    }

    #[test]
    fn champion_info_defaults_and_serde_stay_compatible() {
        let bare = ChampionInfo::new(103, "Ahri", "Ahri")
            .with_tags(["Mage"])
            .with_info(3, 4, 8, 5);
        let json = serde_json::to_string(&bare).unwrap();
        let decoded: ChampionInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.tags, vec!["Mage"]);
        assert_eq!(decoded.magic, 8);

        let legacy: ChampionInfo =
            serde_json::from_str(r#"{"id":1,"key":"Annie","name":"Annie"}"#).unwrap();
        assert!(legacy.tags.is_empty());
        assert_eq!(legacy.attack, 0);
    }
}
