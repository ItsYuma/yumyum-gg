//! Public Data Dragon client.
//!
//! `item.json` and `champion.json` are parsed with the same fields the gold and
//! build engines expect: prices, recipe trees, Boots / Consumable tags, `consumed`,
//! `specialRecipe`, and Ornn masterwork markers. `runesReforged.json` feeds the
//! in-place rune editor.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::time::Duration;
use yumyum_core::{ChampionCatalog, ChampionInfo, ItemCatalog, ItemEntry, RuneTreeCatalog};

const VERSIONS_URL: &str = "https://ddragon.leagueoflegends.com/api/versions.json";
const DDRAGON_CDN: &str = "https://ddragon.leagueoflegends.com/cdn";

/// HTTP client for `ddragon.leagueoflegends.com`.
#[derive(Clone)]
pub struct DataDragonClient {
    http: reqwest::Client,
}

impl DataDragonClient {
    pub fn new() -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(20))
            .connect_timeout(Duration::from_secs(8))
            .user_agent("YumBao.gg/0.1")
            .build()
            .context("build Data Dragon http client")?;
        Ok(Self { http })
    }

    /// First entry of `https://ddragon.leagueoflegends.com/api/versions.json`.
    pub async fn fetch_latest_patch(&self) -> Result<String> {
        let versions: Vec<String> = self
            .http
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

    /// Downloads `item.json` and returns the catalog plus the raw body for SQLite caching.
    pub async fn fetch_item_catalog(&self, patch: &str) -> Result<(ItemCatalog, String)> {
        let raw = self
            .get_text(&format!(
                "https://ddragon.leagueoflegends.com/cdn/{patch}/data/en_US/item.json"
            ))
            .await?;
        let catalog = parse_item_catalog_json(patch, &raw)?;
        Ok((catalog, raw))
    }

    /// Downloads `champion.json` and returns the catalog plus the raw body.
    pub async fn fetch_champion_catalog(&self, patch: &str) -> Result<(ChampionCatalog, String)> {
        let raw = self
            .get_text(&format!(
                "https://ddragon.leagueoflegends.com/cdn/{patch}/data/en_US/champion.json"
            ))
            .await?;
        let catalog = parse_champion_catalog_json(&raw)?;
        Ok((catalog, raw))
    }

    /// Downloads `runesReforged.json`. Network and parse failures return the built-in trees.
    pub async fn fetch_rune_catalog(&self, patch: &str) -> Result<RuneTreeCatalog> {
        Ok(self.fetch_rune_catalog_with_raw(patch).await.0)
    }

    /// Same fetch as [`Self::fetch_rune_catalog`], plus the raw body when parsing succeeded.
    pub async fn fetch_rune_catalog_with_raw(
        &self,
        patch: &str,
    ) -> (RuneTreeCatalog, Option<String>) {
        let url = rune_reforged_url(patch);
        let raw = match self.get_text(&url).await {
            Ok(raw) => raw,
            Err(err) => {
                tracing::warn!("rune catalog download failed, using built-in trees: {err:#}");
                return (RuneTreeCatalog::builtin(), None);
            }
        };
        match RuneTreeCatalog::from_ddragon_json(&raw) {
            Ok(catalog) => (catalog, Some(raw)),
            Err(err) => {
                tracing::warn!("rune catalog parse failed, using built-in trees: {err:#}");
                (RuneTreeCatalog::builtin(), None)
            }
        }
    }

    async fn get_text(&self, url: &str) -> Result<String> {
        let response = self
            .http
            .get(url)
            .send()
            .await
            .with_context(|| format!("fetch {url}"))?
            .error_for_status()
            .with_context(|| format!("status for {url}"))?;
        response
            .text()
            .await
            .with_context(|| format!("body for {url}"))
    }
}

/// Builds an [`ItemCatalog`] from a Data Dragon `item.json` document.
pub fn parse_item_catalog_json(patch: &str, raw_json: &str) -> Result<ItemCatalog> {
    let file: ItemFile = serde_json::from_str(raw_json).context("parse Data Dragon item.json")?;
    let mut entries = Vec::with_capacity(file.data.len());
    for (key, item) in file.data {
        let Ok(id) = key.parse::<u32>() else {
            continue;
        };
        if id == 0 {
            continue;
        }
        let description_lower = item.description.to_ascii_lowercase();
        let ally_lower = item.required_ally.to_ascii_lowercase();
        let is_boot = item
            .tags
            .iter()
            .any(|tag| tag.eq_ignore_ascii_case("Boots"));
        let is_consumable = item.consumed
            || item
                .tags
                .iter()
                .any(|tag| tag.eq_ignore_ascii_case("Consumable"));
        let is_ornn_upgrade = ally_lower.contains("ornn")
            || description_lower.contains("ornnbonus")
            || description_lower.contains("requiredally");
        entries.push(ItemEntry {
            id,
            name: if item.name.is_empty() {
                format!("Item {id}")
            } else {
                item.name
            },
            total_gold: item.gold.total,
            base_gold: item.gold.base,
            sell_gold: item.gold.sell,
            from: item.from,
            into: item.into,
            is_boot,
            is_consumable,
            is_special_recipe: item.special_recipe != 0,
            is_ornn_upgrade,
        });
    }
    Ok(ItemCatalog::from_entries(patch, entries))
}

/// Builds a [`ChampionCatalog`] from a Data Dragon `champion.json` document.
pub fn parse_champion_catalog_json(raw_json: &str) -> Result<ChampionCatalog> {
    let file: ChampionFile =
        serde_json::from_str(raw_json).context("parse Data Dragon champion.json")?;
    let mut entries = Vec::with_capacity(file.data.len());
    for (map_key, champ) in file.data {
        let numeric = champ
            .key
            .as_deref()
            .unwrap_or("")
            .parse::<u32>()
            .or_else(|_| map_key.parse::<u32>());
        let Ok(id) = numeric else {
            continue;
        };
        if id == 0 {
            continue;
        }
        let key = champ
            .id
            .filter(|value| !value.is_empty())
            .unwrap_or(map_key);
        let name = champ
            .name
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| key.clone());
        let info = champ.info.unwrap_or_default();
        entries.push(
            ChampionInfo::new(id, key, name)
                .with_tags(champ.tags)
                .with_info(info.attack, info.defense, info.magic, info.difficulty),
        );
    }
    Ok(ChampionCatalog::from_entries(entries))
}

#[derive(Debug, Deserialize)]
struct ItemFile {
    data: HashMap<String, RawItem>,
}

#[derive(Debug, Deserialize)]
struct RawItem {
    #[serde(default)]
    name: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    gold: RawGold,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default, deserialize_with = "parse_id_list")]
    from: Vec<u32>,
    #[serde(default, deserialize_with = "parse_id_list")]
    into: Vec<u32>,
    #[serde(default)]
    consumed: bool,
    #[serde(default, rename = "specialRecipe")]
    special_recipe: u32,
    #[serde(default, rename = "requiredAlly")]
    required_ally: String,
}

#[derive(Debug, Default, Deserialize)]
struct RawGold {
    #[serde(default)]
    total: u32,
    #[serde(default)]
    base: u32,
    #[serde(default)]
    sell: u32,
}

#[derive(Debug, Deserialize)]
struct ChampionFile {
    data: HashMap<String, RawChampion>,
}

#[derive(Debug, Deserialize)]
struct RawChampion {
    id: Option<String>,
    key: Option<String>,
    name: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    info: Option<RawChampionInfo>,
}

#[derive(Debug, Default, Deserialize)]
struct RawChampionInfo {
    #[serde(default)]
    attack: u8,
    #[serde(default)]
    defense: u8,
    #[serde(default)]
    magic: u8,
    #[serde(default)]
    difficulty: u8,
}

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum FlexId {
    Num(u64),
    Str(String),
}

impl FlexId {
    fn as_u32(&self) -> Option<u32> {
        match self {
            Self::Num(value) => u32::try_from(*value).ok(),
            Self::Str(value) => value.parse().ok(),
        }
    }
}

fn rune_reforged_url(patch: &str) -> String {
    format!("{DDRAGON_CDN}/{patch}/data/en_US/runesReforged.json")
}

fn parse_id_list<'de, D>(deserializer: D) -> Result<Vec<u32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = Option::<Vec<FlexId>>::deserialize(deserializer)?;
    Ok(value
        .unwrap_or_default()
        .into_iter()
        .filter_map(|id| id.as_u32())
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    #[test]
    fn parses_item_prices_recipes_and_completion_rules() {
        let raw = r#"{
            "type": "item",
            "version": "15.24.1",
            "data": {
                "1038": {
                    "name": "B. F. Sword",
                    "gold": {"base": 1300, "total": 1300, "sell": 910},
                    "tags": ["Damage"],
                    "into": ["3031"]
                },
                "3031": {
                    "name": "Infinity Edge",
                    "gold": {"base": 1425, "total": 3600, "sell": 2520},
                    "from": ["1038"],
                    "tags": ["Damage"]
                },
                "1001": {
                    "name": "Boots",
                    "gold": {"base": 300, "total": 300, "sell": 210},
                    "tags": ["Boots"],
                    "into": [3006]
                },
                "3006": {
                    "name": "Berserker's Greaves",
                    "gold": {"base": 800, "total": 1100, "sell": 770},
                    "tags": ["Boots"],
                    "from": ["1001"]
                },
                "2003": {
                    "name": "Health Potion",
                    "gold": {"base": 50, "total": 50, "sell": 20},
                    "tags": ["Consumable"]
                },
                "2055": {
                    "name": "Control Ward",
                    "gold": {"base": 75, "total": 75, "sell": 30},
                    "consumed": true,
                    "tags": []
                },
                "9001": {
                    "name": "Fake Juice",
                    "gold": {"base": 0, "total": 0, "sell": 0},
                    "tags": ["Consumable"],
                    "from": ["2003"]
                },
                "7015": {
                    "name": "Infinity Force",
                    "description": "<passive>ornnBonus</passive>",
                    "requiredAlly": "Ornn",
                    "gold": {"base": 0, "total": 3600, "sell": 2520},
                    "from": ["3031"]
                },
                "7020": {
                    "name": "Masterwork Only Markup",
                    "description": "Grants ornnBonus stats",
                    "gold": {"base": 0, "total": 100, "sell": 70},
                    "from": ["3031"]
                },
                "7021": {
                    "name": "Masterwork Ally",
                    "description": "A finished item",
                    "requiredAlly": "Ornn",
                    "gold": {"base": 0, "total": 100, "sell": 70}
                },
                "3032": {
                    "name": "Almost Infinity",
                    "gold": {"base": 200, "total": 3400, "sell": 2380},
                    "from": ["1038"],
                    "into": ["7015"]
                },
                "9999": {
                    "name": "Special Gadget",
                    "gold": {"base": 0, "total": 1, "sell": 0},
                    "specialRecipe": 220000
                }
            }
        }"#;

        let catalog = parse_item_catalog_json("15.24.1", raw).unwrap();
        assert_eq!(catalog.patch, "15.24.1");
        let boots = &catalog.items[&1001];
        assert!(boots.is_boot);
        assert!(!boots.is_consumable);
        assert_eq!(boots.into, vec![3006]);
        assert_eq!(boots.total_gold, 300);

        let potion = &catalog.items[&2003];
        assert!(potion.is_consumable);
        let ward = &catalog.items[&2055];
        assert!(ward.is_consumable);
        let ornn = &catalog.items[&7015];
        assert!(ornn.is_ornn_upgrade);
        assert_eq!(ornn.from, vec![3031]);
        assert!(catalog.items[&7020].is_ornn_upgrade);
        assert!(catalog.items[&7021].is_ornn_upgrade);
        assert!(catalog.items[&9999].is_special_recipe);
        assert_eq!(catalog.name(3031), "Infinity Edge");

        assert!(catalog.is_completed(3031));
        assert!(catalog.is_completed(3006));
        assert!(catalog.is_completed(3032));
        assert!(catalog.is_completed(9999));
        assert!(!catalog.is_completed(1038));
        assert!(!catalog.is_completed(1001));
        assert!(!catalog.is_completed(2003));
        assert!(!catalog.is_completed(2055));
        assert!(!catalog.is_completed(9001));
    }

    #[test]
    fn parses_champion_ids_names_and_keys() {
        let raw = r#"{
            "data": {
                "Jinx": {"id": "Jinx", "key": "222", "name": "Jinx", "tags": ["Marksman"], "info": {"attack": 9, "defense": 2, "magic": 3, "difficulty": 6}},
                "MonkeyKing": {"id": "MonkeyKing", "key": "62", "name": "Wukong"}
            }
        }"#;
        let catalog = parse_champion_catalog_json(raw).unwrap();
        assert_eq!(catalog.name(222), "Jinx");
        assert_eq!(catalog.name(62), "Wukong");
        assert_eq!(catalog.find_id_by_name("jinx"), Some(222));
        assert_eq!(catalog.find_id_by_name("Wukong"), Some(62));
        assert_eq!(catalog.find_id_by_name("monkeyking"), Some(62));
        assert_eq!(catalog.by_id[&62].key, "MonkeyKing");
        assert_eq!(catalog.by_id[&222].tags, vec!["Marksman".to_string()]);
        assert_eq!(catalog.by_id[&222].attack, 9);
        assert_eq!(catalog.by_id[&222].defense, 2);
        assert_eq!(catalog.by_id[&222].magic, 3);
        assert_eq!(catalog.by_id[&222].difficulty, 6);
        assert!(catalog.by_id[&62].tags.is_empty());
        assert_eq!(catalog.find_id_loose("Kai'Sa"), None);
    }

    #[test]
    fn rune_catalog_url_points_at_runes_reforged() {
        assert_eq!(
            rune_reforged_url("16.24.1"),
            "https://ddragon.leagueoflegends.com/cdn/16.24.1/data/en_US/runesReforged.json"
        );
    }

    #[test]
    fn reads_the_newest_patch_from_versions_json() {
        let versions: Vec<Value> = serde_json::from_str(r#"["15.24.1","15.23.1"]"#).unwrap();
        let patch = versions
            .into_iter()
            .find_map(|value| value.as_str().map(str::to_string));
        assert_eq!(patch.as_deref(), Some("15.24.1"));
    }
}
