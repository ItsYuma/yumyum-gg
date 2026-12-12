use serde::{Deserialize, Serialize};
use std::fmt;

/// Supported Riot games in YumYum.gg.
/// Partitioned throughout storage, providers, and UI so TFT plugs in cleanly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum GameId {
    #[default]
    Lol,
    Tft,
}

impl GameId {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Lol => "lol",
            Self::Tft => "tft",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Lol => "League of Legends",
            Self::Tft => "Teamfight Tactics",
        }
    }

    pub fn from_queue_id(queue_id: u32) -> Self {
        match queue_id {
            // TFT Normal, Ranked, Hyper Roll, Double Up, Choncc's Treasure, etc.
            1090 | 1100 | 1110 | 1130 | 1160 | 1210 | 1220 => Self::Tft,
            _ => Self::Lol,
        }
    }
}

impl fmt::Display for GameId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Riot platform region IDs normalized identically to U.GG's `Ke.l$` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Region {
    #[default]
    Na1,
    Euw1,
    Eun1,
    Kr,
    Br1,
    Jp1,
    La1,
    La2,
    Oc1,
    Ru,
    Tr1,
    Ph2,
    Sg2,
    Th2,
    Tw2,
    Vn2,
    Me1,
}

impl Region {
    pub fn normalize(input: &str) -> Self {
        match input.trim().to_ascii_lowercase().as_str() {
            "na" | "na1" => Self::Na1,
            "euw" | "euw1" => Self::Euw1,
            "eune" | "eun1" => Self::Eun1,
            "kr" => Self::Kr,
            "br" | "br1" => Self::Br1,
            "jp" | "jp1" => Self::Jp1,
            "lan" | "la1" => Self::La1,
            "las" | "la2" => Self::La2,
            "oce" | "oc1" => Self::Oc1,
            "ru" | "ru1" => Self::Ru,
            "tr" | "tr1" => Self::Tr1,
            "ph" | "ph2" => Self::Ph2,
            "sg" | "sg2" => Self::Sg2,
            "th" | "th2" => Self::Th2,
            "tw" | "tw2" => Self::Tw2,
            "vn" | "vn2" => Self::Vn2,
            "me" | "me1" => Self::Me1,
            _ => Self::Na1,
        }
    }

    pub const fn platform_id(self) -> &'static str {
        match self {
            Self::Na1 => "na1",
            Self::Euw1 => "euw1",
            Self::Eun1 => "eun1",
            Self::Kr => "kr",
            Self::Br1 => "br1",
            Self::Jp1 => "jp1",
            Self::La1 => "la1",
            Self::La2 => "la2",
            Self::Oc1 => "oc1",
            Self::Ru => "ru",
            Self::Tr1 => "tr1",
            Self::Ph2 => "ph2",
            Self::Sg2 => "sg2",
            Self::Th2 => "th2",
            Self::Tw2 => "tw2",
            Self::Vn2 => "vn2",
            Self::Me1 => "me1",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Na1 => "NA",
            Self::Euw1 => "EUW",
            Self::Eun1 => "EUNE",
            Self::Kr => "KR",
            Self::Br1 => "BR",
            Self::Jp1 => "JP",
            Self::La1 => "LAN",
            Self::La2 => "LAS",
            Self::Oc1 => "OCE",
            Self::Ru => "RU",
            Self::Tr1 => "TR",
            Self::Ph2 => "PH",
            Self::Sg2 => "SG",
            Self::Th2 => "TH",
            Self::Tw2 => "TW",
            Self::Vn2 => "VN",
            Self::Me1 => "ME",
        }
    }

    /// Riot regional routing host for `account-v1` and `match-v5`.
    pub const fn regional_routing(self) -> &'static str {
        match self {
            Self::Na1 | Self::Br1 | Self::La1 | Self::La2 => "americas",
            Self::Euw1 | Self::Eun1 | Self::Ru | Self::Tr1 | Self::Me1 => "europe",
            Self::Kr | Self::Jp1 => "asia",
            Self::Oc1 | Self::Ph2 | Self::Sg2 | Self::Th2 | Self::Tw2 | Self::Vn2 => "sea",
        }
    }

    pub const ALL: &'static [Self] = &[
        Self::Na1,
        Self::Euw1,
        Self::Eun1,
        Self::Kr,
        Self::Br1,
        Self::Jp1,
        Self::La1,
        Self::La2,
        Self::Oc1,
        Self::Ru,
        Self::Tr1,
        Self::Ph2,
        Self::Sg2,
        Self::Th2,
        Self::Tw2,
        Self::Vn2,
        Self::Me1,
    ];
}

impl fmt::Display for Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.platform_id())
    }
}

/// Canonical LoL role enum aligned with both Riot positions and U.GG numeric role IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Top,
    Jungle,
    Mid,
    Adc,
    Support,
    None,
    #[default]
    All,
}

impl Role {
    pub const LANES: [Self; 5] = [Self::Top, Self::Jungle, Self::Mid, Self::Adc, Self::Support];

    /// U.GG numeric role integer (jungle=1, support=2, adc=3, top=4, mid=5, none=6, all=7).
    pub const fn ugg_int(self) -> u8 {
        match self {
            Self::Jungle => 1,
            Self::Support => 2,
            Self::Adc => 3,
            Self::Top => 4,
            Self::Mid => 5,
            Self::None => 6,
            Self::All => 7,
        }
    }

    pub const fn from_ugg_int(v: u8) -> Self {
        match v {
            1 => Self::Jungle,
            2 => Self::Support,
            3 => Self::Adc,
            4 => Self::Top,
            5 => Self::Mid,
            6 => Self::None,
            _ => Self::All,
        }
    }

    pub fn from_riot_str(s: &str) -> Self {
        match s.trim().to_ascii_uppercase().as_str() {
            "TOP" => Self::Top,
            "JUNGLE" => Self::Jungle,
            "MIDDLE" | "MID" => Self::Mid,
            "BOTTOM" | "BOT" | "ADC" | "CARRY" => Self::Adc,
            "UTILITY" | "SUPPORT" | "SUPP" => Self::Support,
            "NONE" | "" => Self::None,
            _ => Self::All,
        }
    }

    pub const fn as_ugg_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Jungle => "jungle",
            Self::Mid => "mid",
            Self::Adc => "adc",
            Self::Support => "support",
            Self::None => "none",
            Self::All => "all",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Top => "TOP",
            Self::Jungle => "JGL",
            Self::Mid => "MID",
            Self::Adc => "ADC",
            Self::Support => "SUP",
            Self::None => "ANY",
            Self::All => "ALL",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum QueueType {
    #[default]
    RankedSolo,
    RankedFlex,
    NormalDraft,
    NormalBlind,
    Quickplay,
    Swiftplay,
    Aram,
    Arena,
    Clash,
    Urf,
    NexusBlitz,
    OneForAll,
    UltimateSpellbook,
    TftNormal,
    TftRanked,
    TftDoubleUp,
    Other(u32),
}

impl QueueType {
    pub const fn from_queue_id(id: u32) -> Self {
        match id {
            420 => Self::RankedSolo,
            440 => Self::RankedFlex,
            400 => Self::NormalDraft,
            430 => Self::NormalBlind,
            490 => Self::Quickplay,
            480 => Self::Swiftplay,
            450 | 2400 | 2450 => Self::Aram,
            1700 => Self::Arena,
            700 => Self::Clash,
            900 | 1900 => Self::Urf,
            1300 => Self::NexusBlitz,
            1020 => Self::OneForAll,
            1400 => Self::UltimateSpellbook,
            1090 => Self::TftNormal,
            1100 => Self::TftRanked,
            1160 => Self::TftDoubleUp,
            other => Self::Other(other),
        }
    }

    pub const fn queue_id(self) -> u32 {
        match self {
            Self::RankedSolo => 420,
            Self::RankedFlex => 440,
            Self::NormalDraft => 400,
            Self::NormalBlind => 430,
            Self::Quickplay => 490,
            Self::Swiftplay => 480,
            Self::Aram => 450,
            Self::Arena => 1700,
            Self::Clash => 700,
            Self::Urf => 1900,
            Self::NexusBlitz => 1300,
            Self::OneForAll => 1020,
            Self::UltimateSpellbook => 1400,
            Self::TftNormal => 1090,
            Self::TftRanked => 1100,
            Self::TftDoubleUp => 1160,
            Self::Other(id) => id,
        }
    }

    /// Maps queue to U.GG `stats2.u.gg` queue path segment (matches U.GG remap rules).
    pub const fn ugg_build_queue_slug(self) -> &'static str {
        match self {
            Self::RankedSolo
            | Self::NormalDraft
            | Self::NormalBlind
            | Self::Clash
            | Self::Quickplay => "ranked_solo_5x5",
            Self::RankedFlex => "ranked_flex_sr",
            Self::Aram => "normal_aram",
            Self::Swiftplay => "swiftplay",
            Self::Arena => "arena",
            Self::Urf => "urf",
            Self::NexusBlitz => "nexus_blitz",
            Self::OneForAll => "one_for_all",
            _ => "ranked_solo_5x5",
        }
    }

    pub const fn is_aram(self) -> bool {
        matches!(self, Self::Aram)
    }

    /// Solo and flex are the queues whose LP change the client notifies.
    pub const fn is_ranked(self) -> bool {
        matches!(self, Self::RankedSolo | Self::RankedFlex)
    }

    pub const fn is_tft(self) -> bool {
        matches!(self, Self::TftNormal | Self::TftRanked | Self::TftDoubleUp)
    }

    pub const fn supports_matchup_builds(self) -> bool {
        matches!(
            self,
            Self::RankedSolo | Self::RankedFlex | Self::NormalDraft | Self::Clash
        )
    }

    pub const fn associated_map_id(self) -> u32 {
        match self {
            Self::Aram => 12,
            Self::NexusBlitz => 21,
            _ => 11,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::RankedSolo => "Ranked Solo",
            Self::RankedFlex => "Ranked Flex",
            Self::NormalDraft => "Normal Draft",
            Self::NormalBlind => "Normal Blind",
            Self::Quickplay => "Quickplay",
            Self::Swiftplay => "Swiftplay",
            Self::Aram => "ARAM",
            Self::Arena => "Arena",
            Self::Clash => "Clash",
            Self::Urf => "URF",
            Self::NexusBlitz => "Nexus Blitz",
            Self::OneForAll => "One for All",
            Self::UltimateSpellbook => "Spellbook",
            Self::TftNormal => "TFT Normal",
            Self::TftRanked => "TFT Ranked",
            Self::TftDoubleUp => "TFT Double Up",
            Self::Other(_) => "Custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
pub enum GameflowPhase {
    #[default]
    None,
    Lobby,
    Matchmaking,
    ReadyCheck,
    ChampSelect,
    GameStart,
    InProgress,
    WaitingForStats,
    PreEndOfGame,
    EndOfGame,
    Reconnect,
}

impl GameflowPhase {
    pub fn from_lcu_str(s: &str) -> Self {
        match s.trim() {
            "Lobby" => Self::Lobby,
            "Matchmaking" => Self::Matchmaking,
            "ReadyCheck" => Self::ReadyCheck,
            "ChampSelect" => Self::ChampSelect,
            "GameStart" => Self::GameStart,
            "InProgress" => Self::InProgress,
            "WaitingForStats" => Self::WaitingForStats,
            "PreEndOfGame" => Self::PreEndOfGame,
            "EndOfGame" => Self::EndOfGame,
            "Reconnect" => Self::Reconnect,
            _ => Self::None,
        }
    }

    pub const fn is_in_game(self) -> bool {
        matches!(self, Self::GameStart | Self::InProgress | Self::Reconnect)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TeamSide {
    Order,
    Chaos,
}

impl TeamSide {
    pub fn from_lcd_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_uppercase().as_str() {
            "ORDER" | "BLUE" | "100" => Some(Self::Order),
            "CHAOS" | "RED" | "200" => Some(Self::Chaos),
            _ => None,
        }
    }

    pub const fn opposite(self) -> Self {
        match self {
            Self::Order => Self::Chaos,
            Self::Chaos => Self::Order,
        }
    }
}
