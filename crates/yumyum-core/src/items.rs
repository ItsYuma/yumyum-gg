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

    pub fn find_id_by_name(&self, raw: &str) -> Option<u32> {
        let needle = raw.trim().to_ascii_lowercase();
        self.id_by_name.get(&needle).copied()
    }
}
