//! Item completion and build-style classification.
//!
//! Data Dragon `item.json` is preferred. When it is missing, a small set of
//! current item ids keeps timelines and build clusters usable offline.

use std::collections::HashMap;

use anyhow::{Context, Result};
use yumyum_core::{ChampionCatalog, ChampionInfo, ItemCatalog, ItemEntry};

#[derive(Debug, Clone, Copy, Default)]
pub struct ItemLean {
    pub ap: bool,
    pub ad: bool,
    pub crit: bool,
    pub lethality: bool,
    pub onhit: bool,
    pub tank: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct ItemFacts {
    lean: ItemLean,
    trinket: bool,
    potion: bool,
    ward: bool,
}

#[derive(Debug, Clone)]
pub struct ItemClassifier {
    catalog: ItemCatalog,
    facts: HashMap<u32, ItemFacts>,
}

impl ItemClassifier {
    pub fn from_ddragon_json(raw: &str) -> Result<Self> {
        let root: serde_json::Value =
            serde_json::from_str(raw).context("parse Data Dragon item.json")?;
        let version = root
            .get("version")
            .and_then(|value| value.as_str())
            .unwrap_or("unknown");
        let data = root
            .get("data")
            .and_then(|value| value.as_object())
            .context("item.json is missing data")?;
        let mut entries = Vec::with_capacity(data.len());
        let mut facts = HashMap::with_capacity(data.len());
        for (key, item) in data {
            let Ok(id) = key.parse::<u32>() else {
                continue;
            };
            if id == 0 {
                continue;
            }
            let name = item
                .get("name")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let description = item
                .get("description")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let tags = string_list(item, "tags");
            let from = id_list(item, "from");
            let into = id_list(item, "into");
            let gold = item.get("gold");
            let total_gold = gold_field(gold, "total");
            let base_gold = gold_field(gold, "base");
            let sell_gold = gold_field(gold, "sell");
            let consumed = item
                .get("consumed")
                .and_then(|value| value.as_bool())
                .unwrap_or(false);
            let special = match item.get("specialRecipe") {
                Some(serde_json::Value::Number(number)) => number.as_u64().unwrap_or(0) != 0,
                Some(serde_json::Value::Bool(flag)) => *flag,
                _ => false,
            };
            let ally = item
                .get("requiredAlly")
                .and_then(|value| value.as_str())
                .unwrap_or("");
            let description_lower = description.to_ascii_lowercase();
            let is_boot = has_tag(&tags, "Boots");
            let is_consumable = consumed || has_tag(&tags, "Consumable");
            let is_ornn = ally.to_ascii_lowercase().contains("ornn")
                || description_lower.contains("ornnbonus")
                || description_lower.contains("requiredally");
            let name_lower = name.to_ascii_lowercase();
            let trinket = has_tag(&tags, "Trinket")
                || known_trinket(id)
                || (has_tag(&tags, "Vision") && total_gold == 0);
            let potion = is_consumable && (name_lower.contains("potion") || known_potion(id));
            let ward = known_ward(id)
                || name_lower.contains("ward")
                || (has_tag(&tags, "Vision") && is_consumable);
            let crit = has_tag(&tags, "CriticalStrike");
            let armor_pen = has_tag(&tags, "ArmorPenetration");
            let magic_pen = has_tag(&tags, "MagicPenetration");
            let spell = has_tag(&tags, "SpellDamage");
            let damage = has_tag(&tags, "Damage");
            let onhit = has_tag(&tags, "OnHit") || known_on_hit(id);
            let tank = (has_tag(&tags, "Health")
                || has_tag(&tags, "Armor")
                || has_tag(&tags, "SpellBlock"))
                && !damage
                && !spell
                && !crit
                && !armor_pen;
            facts.insert(
                id,
                ItemFacts {
                    lean: ItemLean {
                        ap: spell,
                        ad: damage && !spell,
                        crit,
                        lethality: armor_pen && !crit && !magic_pen,
                        onhit,
                        tank,
                    },
                    trinket,
                    potion,
                    ward,
                },
            );
            entries.push(ItemEntry {
                id,
                name: if name.is_empty() {
                    format!("Item {id}")
                } else {
                    name.to_string()
                },
                total_gold,
                base_gold,
                sell_gold,
                from,
                into,
                is_boot,
                is_consumable,
                is_special_recipe: special,
                is_ornn_upgrade: is_ornn,
            });
        }
        Ok(Self {
            catalog: ItemCatalog::from_entries(version, entries),
            facts,
        })
    }

    pub fn fallback() -> Self {
        let mut entries = Vec::new();
        let mut facts = HashMap::new();
        let mut push = |entry: ItemEntry, fact: ItemFacts| {
            facts.insert(entry.id, fact);
            entries.push(entry);
        };
        push(
            component(1055, "Doran's Blade", 450),
            ItemFacts {
                lean: ItemLean {
                    ad: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        push(
            component(1036, "Long Sword", 350),
            ItemFacts {
                lean: ItemLean {
                    ad: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        push(
            consumable(2003, "Health Potion", 50),
            ItemFacts {
                potion: true,
                ..ItemFacts::default()
            },
        );
        push(
            consumable(2055, "Control Ward", 75),
            ItemFacts {
                ward: true,
                ..ItemFacts::default()
            },
        );
        push(
            trinket(3340, "Stealth Ward"),
            ItemFacts {
                trinket: true,
                ward: true,
                ..ItemFacts::default()
            },
        );
        push(basic_boots(1001, "Boots"), ItemFacts::default());
        push(
            finished_boots(3006, "Berserker's Greaves"),
            ItemFacts::default(),
        );
        push(
            finished_boots(3020, "Sorcerer's Shoes"),
            ItemFacts {
                lean: ItemLean {
                    ap: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        push(
            legendary(3031, "Infinity Edge", 3400, false),
            ItemFacts {
                lean: ItemLean {
                    ad: true,
                    crit: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        push(
            legendary(3036, "Lord Dominik's Regards", 3000, false),
            ItemFacts {
                lean: ItemLean {
                    ad: true,
                    crit: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        push(
            legendary(3094, "Rapid Firecannon", 3000, false),
            ItemFacts {
                lean: ItemLean {
                    crit: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        push(
            legendary(3026, "Guardian Angel", 3200, false),
            ItemFacts {
                lean: ItemLean {
                    ad: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        push(
            legendary(3072, "Bloodthirster", 3400, false),
            ItemFacts {
                lean: ItemLean {
                    ad: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        push(
            legendary(3065, "Spirit Visage", 2900, false),
            ItemFacts {
                lean: ItemLean {
                    tank: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        push(
            legendary(3142, "Youmuu's Ghostblade", 2800, false),
            ItemFacts {
                lean: ItemLean {
                    ad: true,
                    lethality: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        push(
            legendary(3089, "Rabadon's Deathcap", 3600, false),
            ItemFacts {
                lean: ItemLean {
                    ap: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        push(
            legendary(3135, "Void Staff", 3000, false),
            ItemFacts {
                lean: ItemLean {
                    ap: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        push(
            legendary(3157, "Zhonya's Hourglass", 3250, false),
            ItemFacts {
                lean: ItemLean {
                    ap: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        push(
            legendary(3068, "Sunfire Aegis", 2700, false),
            ItemFacts {
                lean: ItemLean {
                    tank: true,
                    ..ItemLean::default()
                },
                ..ItemFacts::default()
            },
        );
        Self {
            catalog: ItemCatalog::from_entries("fallback", entries),
            facts,
        }
    }

    pub fn lean(&self, item_id: u32) -> ItemLean {
        self.facts
            .get(&item_id)
            .map(|facts| facts.lean)
            .unwrap_or_default()
    }

    pub fn is_boot(&self, item_id: u32) -> bool {
        self.catalog
            .items
            .get(&item_id)
            .is_some_and(|item| item.is_boot)
            || known_boot(item_id)
    }

    pub fn is_completed_boot(&self, item_id: u32) -> bool {
        self.is_boot(item_id) && self.catalog.is_completed(item_id)
    }

    pub fn is_consumable(&self, item_id: u32) -> bool {
        self.catalog
            .items
            .get(&item_id)
            .is_some_and(|item| item.is_consumable)
    }

    pub fn is_trinket(&self, item_id: u32) -> bool {
        self.facts.get(&item_id).is_some_and(|facts| facts.trinket) || known_trinket(item_id)
    }

    pub fn is_ward(&self, item_id: u32) -> bool {
        self.facts.get(&item_id).is_some_and(|facts| facts.ward) || known_ward(item_id)
    }

    pub fn is_potion(&self, item_id: u32) -> bool {
        self.facts.get(&item_id).is_some_and(|facts| facts.potion) || known_potion(item_id)
    }

    pub fn is_ornn(&self, item_id: u32) -> bool {
        self.catalog
            .items
            .get(&item_id)
            .is_some_and(|item| item.is_ornn_upgrade)
    }

    /// Completed legendary: Data Dragon's completed-item rule, excluding boots,
    /// trinkets, consumables, and Ornn upgrades of an item already counted.
    pub fn is_legendary(&self, item_id: u32) -> bool {
        if item_id == 0
            || self.is_boot(item_id)
            || self.is_consumable(item_id)
            || self.is_trinket(item_id)
            || self.is_ornn(item_id)
        {
            return false;
        }
        self.catalog.is_completed(item_id) && self.catalog.total_gold(item_id) >= 1_800
    }

    /// Fountain purchases worth keeping: starters, components, and potions.
    pub fn counts_as_starting(&self, item_id: u32) -> bool {
        item_id != 0
            && !self.is_trinket(item_id)
            && !self.is_ward(item_id)
            && !(self.is_consumable(item_id) && !self.is_potion(item_id))
    }
}

pub fn champions_from_ddragon(raw: &str) -> Result<ChampionCatalog> {
    let root: serde_json::Value =
        serde_json::from_str(raw).context("parse Data Dragon champion.json")?;
    let data = root
        .get("data")
        .and_then(|value| value.as_object())
        .context("champion.json is missing data")?;
    let mut entries = Vec::with_capacity(data.len());
    for (map_key, champ) in data {
        let key_text = champ
            .get("key")
            .and_then(|value| value.as_str())
            .unwrap_or("");
        let id = key_text
            .parse::<u32>()
            .ok()
            .or_else(|| map_key.parse().ok())
            .unwrap_or(0);
        if id == 0 {
            continue;
        }
        let key = champ
            .get("id")
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())
            .unwrap_or(map_key);
        let name = champ
            .get("name")
            .and_then(|value| value.as_str())
            .filter(|value| !value.is_empty())
            .unwrap_or(key);
        let tags = string_list(champ, "tags");
        let info = champ.get("info");
        let attack = info.and_then(|value| value.get("attack")).and_then(json_u8);
        let defense = info
            .and_then(|value| value.get("defense"))
            .and_then(json_u8);
        let magic = info.and_then(|value| value.get("magic")).and_then(json_u8);
        let difficulty = info
            .and_then(|value| value.get("difficulty"))
            .and_then(json_u8);
        entries.push(ChampionInfo::new(id, key, name).with_tags(tags).with_info(
            attack.unwrap_or(0),
            defense.unwrap_or(0),
            magic.unwrap_or(0),
            difficulty.unwrap_or(0),
        ));
    }
    Ok(ChampionCatalog::from_entries(entries))
}

fn component(id: u32, name: &str, gold: u32) -> ItemEntry {
    ItemEntry {
        id,
        name: name.to_string(),
        total_gold: gold,
        base_gold: gold,
        sell_gold: gold / 2,
        from: Vec::new(),
        into: Vec::new(),
        is_boot: false,
        is_consumable: false,
        is_special_recipe: false,
        is_ornn_upgrade: false,
    }
}

fn consumable(id: u32, name: &str, gold: u32) -> ItemEntry {
    ItemEntry {
        is_consumable: true,
        ..component(id, name, gold)
    }
}

fn trinket(id: u32, name: &str) -> ItemEntry {
    component(id, name, 0)
}

fn basic_boots(id: u32, name: &str) -> ItemEntry {
    ItemEntry {
        is_boot: true,
        into: vec![3006],
        ..component(id, name, 300)
    }
}

fn finished_boots(id: u32, name: &str) -> ItemEntry {
    ItemEntry {
        total_gold: 1_100,
        base_gold: 500,
        sell_gold: 770,
        from: vec![1001],
        is_boot: true,
        ..component(id, name, 1_100)
    }
}

fn legendary(id: u32, name: &str, gold: u32, boot: bool) -> ItemEntry {
    ItemEntry {
        total_gold: gold,
        base_gold: 700,
        sell_gold: gold / 2,
        from: vec![1036],
        is_boot: boot,
        ..component(id, name, gold)
    }
}

fn known_trinket(id: u32) -> bool {
    matches!(id, 3340 | 3363 | 3364 | 3330)
}

fn known_ward(id: u32) -> bool {
    id == 2055
}

fn known_potion(id: u32) -> bool {
    matches!(id, 2003 | 2004 | 2010 | 2031 | 2032 | 2033)
}

fn known_boot(id: u32) -> bool {
    matches!(id, 1001 | 3006 | 3009 | 3020 | 3047 | 3111 | 3117 | 3158)
}

fn known_on_hit(id: u32) -> bool {
    matches!(id, 3153 | 3091 | 3124 | 3302 | 6672)
}

fn has_tag(tags: &[String], needle: &str) -> bool {
    tags.iter().any(|tag| tag.eq_ignore_ascii_case(needle))
}

fn string_list(value: &serde_json::Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(|value| value.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn id_list(value: &serde_json::Value, key: &str) -> Vec<u32> {
    value
        .get(key)
        .and_then(|value| value.as_array())
        .map(|items| items.iter().filter_map(json_u32).collect())
        .unwrap_or_default()
}

fn gold_field(gold: Option<&serde_json::Value>, key: &str) -> u32 {
    gold.and_then(|value| value.get(key))
        .and_then(json_u32)
        .unwrap_or(0)
}

fn json_u32(value: &serde_json::Value) -> Option<u32> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .and_then(|number| u32::try_from(number).ok())
}

fn json_u8(value: &serde_json::Value) -> Option<u8> {
    json_u32(value).and_then(|number| u8::try_from(number).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_separates_legendaries_boots_and_starting_noise() {
        let items = ItemClassifier::fallback();
        assert!(items.is_legendary(3031));
        assert!(items.is_boot(3006));
        assert!(!items.is_legendary(3006));
        assert!(items.is_boot(1001));
        assert!(!items.is_legendary(1001));
        assert!(items.is_trinket(3340));
        assert!(!items.counts_as_starting(3340));
        assert!(items.is_potion(2003));
        assert!(items.counts_as_starting(2003));
        assert!(items.counts_as_starting(1055));
        assert!(!items.counts_as_starting(2055));
        assert!(items.lean(3031).crit);
        assert!(items.lean(3142).lethality);
        assert!(items.lean(3089).ap);
        assert!(items.lean(3068).tank);
    }
}
