//! Dev/QA live tab fixtures. They render only when `--live-demo` is passed
//! and never touch the network.

use std::sync::OnceLock;

use yumyum_core::{
    AllyLaneHint, DraftMetaTable, FetchCellStatus, HankoStamp, HankoTone, LaneBoard,
    LaneConfidence, LaneSlot, LiveParticipant, LiveRoster, LiveScreen, QueueType, RankedEntry,
    Region, RiotId, Role, RoleShare, TeamSide, ThemeId,
};
use yumyum_providers::LiveFetchUpdate;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveDemoKind {
    Loaded,
    Drawer,
    Swap,
    Empty,
    ChampSelect,
    Loading,
    Partial,
    Ended,
    Overlay,
}

#[derive(Debug, Clone)]
pub struct LiveDemoLaunch {
    pub kind: LiveDemoKind,
    pub theme: Option<ThemeId>,
    pub window: Option<(f32, f32)>,
    pub expand_live_read: bool,
}

#[derive(Debug, Clone)]
pub struct LiveLastGame {
    pub champion_id: u32,
    pub champion_name: String,
    pub victory: bool,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct LiveSession {
    pub roster: Option<LiveRoster>,
    pub screen: LiveScreen,
    pub open_lane: Option<Role>,
    pub read_expanded: bool,
    pub overlay_held: bool,
    pub overlay_toggled: bool,
    pub demo: Option<LiveDemoKind>,
    pub fetching: bool,
    pub local_puuid: Option<String>,
    pub last_game: Option<LiveLastGame>,
    pub notice: Option<String>,
    pub request: u64,
    pub hints: Vec<AllyLaneHint>,
    pub meta: Option<DraftMetaTable>,
    pub rate_limit_secs: Option<u64>,
}

impl LiveSession {
    pub fn idle() -> Self {
        Self {
            roster: None,
            screen: LiveScreen::Empty,
            open_lane: None,
            read_expanded: false,
            overlay_held: false,
            overlay_toggled: false,
            demo: None,
            fetching: false,
            local_puuid: None,
            last_game: None,
            notice: None,
            request: 0,
            hints: Vec::new(),
            meta: None,
            rate_limit_secs: None,
        }
    }

    pub fn from_demo(launch: &LiveDemoLaunch) -> Self {
        let mut session = Self::idle();
        session.demo = Some(launch.kind);
        session.read_expanded = launch.expand_live_read;
        session.last_game = Some(LiveLastGame {
            champion_id: 98,
            champion_name: "Shen".into(),
            victory: true,
            detail: "Shen · Ranked Solo · 2 h ago · +21 LP".into(),
        });
        match launch.kind {
            LiveDemoKind::Empty => {
                session.screen = LiveScreen::Empty;
            }
            LiveDemoKind::ChampSelect => {
                session.screen = LiveScreen::ChampSelect;
            }
            LiveDemoKind::Loading => {
                session.screen = LiveScreen::Loading;
                session.roster = Some(loading_roster());
            }
            LiveDemoKind::Partial => {
                session.screen = LiveScreen::Partial;
                session.roster = Some(partial_roster());
            }
            LiveDemoKind::Ended => {
                let mut roster = loaded_roster();
                roster.screen = LiveScreen::Ended;
                session.screen = LiveScreen::Ended;
                session.roster = Some(roster);
            }
            LiveDemoKind::Drawer => {
                session.screen = LiveScreen::Loaded;
                session.open_lane = Some(Role::Mid);
                session.roster = Some(loaded_roster());
            }
            LiveDemoKind::Swap | LiveDemoKind::Loaded | LiveDemoKind::Overlay => {
                session.screen = LiveScreen::Loaded;
                session.roster = Some(loaded_roster());
            }
        }
        session
    }

    pub fn apply_fetch(&mut self, update: LiveFetchUpdate) {
        if self.demo.is_some() {
            return;
        }
        match update {
            LiveFetchUpdate::Spectator(game) => {
                let previous = self.roster.clone();
                let mut roster = LiveRoster::from_spectator(
                    &game,
                    self.local_puuid.as_deref(),
                    &self.hints,
                    self.meta.as_ref(),
                );
                if let Some(previous) = previous.as_ref() {
                    roster.preserve_enemy_fixes(previous);
                }
                roster.refresh_enemy_stamps(now_ms());
                roster.screen = LiveScreen::Loading;
                self.screen = LiveScreen::Loading;
                self.notice = None;
                self.rate_limit_secs = None;
                self.roster = Some(roster);
            }
            LiveFetchUpdate::Rank {
                puuid,
                rank,
                status,
            } => {
                if let Some(player) = self
                    .roster
                    .as_mut()
                    .and_then(|roster| roster.player_mut(&puuid))
                {
                    player.rank = rank;
                    player.rank_status = status;
                }
                self.recount();
            }
            LiveFetchUpdate::History {
                puuid,
                window,
                status,
            } => {
                let meta = self.meta.clone();
                if let Some(roster) = self.roster.as_mut() {
                    let lane = lane_for(roster, &puuid).unwrap_or(Role::Mid);
                    if let Some(player) = roster.player_mut(&puuid) {
                        if status == FetchCellStatus::Ready {
                            player.apply_window(&window, now_ms(), lane);
                        } else {
                            player.history_status = status;
                        }
                    }
                    if status == FetchCellStatus::Ready {
                        roster.reinfer_enemies(meta.as_ref());
                        roster.refresh_enemy_stamps(now_ms());
                    }
                }
                self.recount();
            }
            LiveFetchUpdate::Mastery {
                puuid,
                level,
                points,
                known,
                status,
            } => {
                if let Some(roster) = self.roster.as_mut() {
                    let lane = lane_for(roster, &puuid).unwrap_or(Role::Mid);
                    if let Some(player) = roster.player_mut(&puuid) {
                        player.mastery_level = level;
                        player.mastery_points = points;
                        player.mastery_known = known;
                        player.mastery_status = status;
                        player.refresh_stamps(now_ms(), lane);
                    }
                }
                self.recount();
            }
            LiveFetchUpdate::RateLimited {
                retry_after_secs, ..
            } => {
                self.rate_limit_secs = Some(retry_after_secs);
                if let Some(roster) = self.roster.as_mut() {
                    roster.rate_limit_secs = Some(retry_after_secs);
                    roster.recount();
                    self.screen = roster.screen;
                } else {
                    self.screen = LiveScreen::Partial;
                }
                self.fetching = false;
            }
            LiveFetchUpdate::Failed { message } => {
                self.screen = LiveScreen::Error;
                self.notice = Some(message);
                self.fetching = false;
                if let Some(roster) = self.roster.as_mut() {
                    roster.screen = LiveScreen::Error;
                    roster.error = self.notice.clone();
                }
            }
            LiveFetchUpdate::Unavailable => {
                self.screen = LiveScreen::Unavailable;
                self.notice = Some("Live data isn't available for this game mode.".into());
                self.fetching = false;
            }
            LiveFetchUpdate::Finished => {
                self.fetching = false;
                self.recount();
            }
        }
    }

    pub fn recount(&mut self) {
        if let Some(roster) = self.roster.as_mut() {
            roster.recount();
            if self.screen != LiveScreen::Ended {
                self.screen = roster.screen;
            }
        }
    }

    pub fn swap_enemy(&mut self, left: Role, right: Role) {
        if let Some(roster) = self.roster.as_mut() {
            roster.enemy_board.swap_roles(left, right);
            roster.refresh_enemy_stamps(now_ms());
        }
    }

    pub fn nudge_enemy(&mut self, role: Role, delta: i32) {
        if let Some(roster) = self.roster.as_mut() {
            roster.enemy_board.nudge(role, delta);
            roster.refresh_enemy_stamps(now_ms());
        }
    }

    pub fn reset_enemy(&mut self) {
        if let Some(roster) = self.roster.as_mut() {
            let baseline = roster.enemy_baseline.clone();
            roster.enemy_board.reset_from(&baseline);
            roster.refresh_enemy_stamps(now_ms());
        }
    }
}

pub fn parse_live_demo(args: &[String]) -> Option<LiveDemoLaunch> {
    let mut kind = None;
    let mut theme = None;
    let mut window = None;
    let mut expand_live_read = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--live-demo" => {
                let value = args.get(index + 1)?;
                kind = Some(parse_kind(value)?);
                index += 2;
            }
            "--theme" => {
                theme = args.get(index + 1).and_then(|value| parse_theme(value));
                index += 2;
            }
            "--window-size" => {
                window = args.get(index + 1).and_then(|value| parse_window(value));
                index += 2;
            }
            "--expand-live-read" => {
                expand_live_read = true;
                index += 1;
            }
            _ => index += 1,
        }
    }
    if kind.is_none()
        && let Ok(value) = std::env::var("YUMBAO_LIVE_DEMO")
        && !value.trim().is_empty()
    {
        kind = parse_kind(value.trim());
    }
    kind.map(|kind| LiveDemoLaunch {
        kind,
        theme,
        window,
        expand_live_read,
    })
}

static LAUNCH: OnceLock<LiveDemoLaunch> = OnceLock::new();

pub fn install_live_demo(launch: LiveDemoLaunch) {
    let _ = LAUNCH.set(launch);
}

pub fn live_demo() -> Option<&'static LiveDemoLaunch> {
    LAUNCH.get()
}

fn parse_kind(value: &str) -> Option<LiveDemoKind> {
    Some(match value {
        "loaded" => LiveDemoKind::Loaded,
        "drawer" => LiveDemoKind::Drawer,
        "swap" => LiveDemoKind::Swap,
        "empty" => LiveDemoKind::Empty,
        "champ-select" => LiveDemoKind::ChampSelect,
        "loading" => LiveDemoKind::Loading,
        "partial" => LiveDemoKind::Partial,
        "ended" => LiveDemoKind::Ended,
        "overlay" => LiveDemoKind::Overlay,
        _ => return None,
    })
}

fn parse_theme(value: &str) -> Option<ThemeId> {
    Some(match value {
        "graphite" => ThemeId::Graphite,
        "atelier" => ThemeId::Atelier,
        "nordic" => ThemeId::Nordic,
        "matcha" => ThemeId::Matcha,
        "paper" => ThemeId::Paper,
        _ => return None,
    })
}

fn parse_window(value: &str) -> Option<(f32, f32)> {
    let (width, height) = value.split_once(['x', 'X', '×'])?;
    Some((width.parse().ok()?, height.parse().ok()?))
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn lane_for(roster: &LiveRoster, puuid: &str) -> Option<Role> {
    for (index, player) in roster.allies.iter().enumerate() {
        if player.puuid == puuid {
            return roster
                .ally_board
                .slots
                .iter()
                .find(|slot| slot.player_index == index)
                .map(|slot| slot.role);
        }
    }
    for (index, player) in roster.enemies.iter().enumerate() {
        if player.puuid == puuid {
            return roster
                .enemy_board
                .slots
                .iter()
                .find(|slot| slot.player_index == index)
                .map(|slot| slot.role);
        }
    }
    None
}

fn stamp(kanji: &'static str, label: &str, tone: HankoTone, tooltip: &str) -> HankoStamp {
    HankoStamp {
        kanji,
        label: label.into(),
        tone,
        tooltip: tooltip.into(),
    }
}

fn rank(tier: &str, division: &str, lp: i32, wins: u32, losses: u32) -> RankedEntry {
    RankedEntry {
        queue: QueueType::RankedSolo,
        tier: tier.into(),
        division: division.into(),
        lp,
        wins,
        losses,
    }
}

struct Seed {
    puuid: &'static str,
    name: &'static str,
    tag: &'static str,
    region: Region,
    champion_id: u32,
    champion: &'static str,
    team: TeamSide,
    local: bool,
    hidden: bool,
    rank: Option<RankedEntry>,
    games: u32,
    wins: u32,
    k: f32,
    d: f32,
    a: f32,
    role: Role,
    role_share: f32,
    main: Role,
    main_share: f32,
    last_10: &'static [bool],
    stamps: Vec<HankoStamp>,
    mastery_level: Option<u32>,
    mastery_points: Option<u64>,
    spells: [u32; 2],
    keystone: u32,
}

fn role_shares(seed: &Seed) -> Vec<RoleShare> {
    let main_share = seed.main_share.clamp(0.0, 1.0);
    let mut shares = vec![RoleShare {
        role: seed.main,
        share: main_share,
    }];
    let mut remaining = (1.0 - main_share).max(0.0);
    if seed.role != seed.main {
        let role_share = seed.role_share.clamp(0.0, remaining);
        shares.push(RoleShare {
            role: seed.role,
            share: role_share,
        });
        remaining = (remaining - role_share).max(0.0);
    }
    let fillers = if seed.role == seed.main { 3 } else { 2 };
    let others: Vec<Role> = Role::LANES
        .into_iter()
        .filter(|role| *role != seed.main && *role != seed.role)
        .take(fillers)
        .collect();
    let count = others.len();
    if count == 0 || remaining <= f32::EPSILON {
        return shares;
    }
    let weights: &[f32] = match count {
        1 => &[1.0],
        2 => &[0.62, 0.38],
        _ => &[0.5, 0.3, 0.2],
    };
    let mut assigned = 0.0f32;
    for (index, role) in others.into_iter().enumerate() {
        let share = if index + 1 == count {
            (remaining - assigned).max(0.0)
        } else {
            let part = remaining * weights[index];
            assigned += part;
            part
        };
        if share > 0.000_1 {
            shares.push(RoleShare { role, share });
        }
    }
    shares
}

fn seed_player(seed: Seed) -> LiveParticipant {
    let mut player = LiveParticipant::skeleton(seed.team);
    player.puuid = seed.puuid.into();
    player.riot_id = RiotId::new(seed.name, seed.tag, seed.region);
    player.champion_id = seed.champion_id;
    player.champion_name = seed.champion.into();
    player.is_local = seed.local;
    player.is_hidden = seed.hidden;
    player.spells = seed.spells;
    player.keystone_id = seed.keystone;
    if seed.hidden {
        player.rank_status = FetchCellStatus::Skipped;
        player.history_status = FetchCellStatus::Skipped;
        player.mastery_status = FetchCellStatus::Skipped;
        return player;
    }
    let shares = role_shares(&seed);
    player.rank = seed.rank;
    player.rank_status = FetchCellStatus::Ready;
    player.champ_games = seed.games;
    player.champ_wins = seed.wins;
    player.games_on_champion = seed.games.min(20);
    player.ranked_games = 20;
    player.avg_kills = seed.k;
    player.avg_deaths = seed.d;
    player.avg_assists = seed.a;
    player.role_shares = shares;
    player.last_10 = seed.last_10.to_vec();
    player.avg_cs_per_min = Some(7.1);
    player.avg_kp = Some(60.0);
    player.mastery_level = seed.mastery_level;
    player.mastery_points = seed.mastery_points;
    player.mastery_known = seed.mastery_level.is_some();
    player.history_status = FetchCellStatus::Ready;
    player.mastery_status = FetchCellStatus::Ready;
    player.stamps = seed.stamps;
    player
}

fn identity_board(inferred: bool, confidence: LaneConfidence) -> LaneBoard {
    LaneBoard {
        slots: Role::LANES
            .into_iter()
            .enumerate()
            .map(|(index, role)| LaneSlot {
                role,
                player_index: index,
                inferred,
                fixed: false,
                confidence,
                basis: "Inferred: recent role share.".into(),
                meta_missing: false,
            })
            .collect::<Vec<_>>()
            .try_into()
            .unwrap_or_else(|_| unreachable_board()),
    }
}

fn unreachable_board() -> [LaneSlot; 5] {
    std::array::from_fn(|index| LaneSlot {
        role: Role::LANES[index],
        player_index: index,
        inferred: true,
        fixed: false,
        confidence: LaneConfidence::Low,
        basis: String::new(),
        meta_missing: true,
    })
}

fn loaded_roster() -> LiveRoster {
    let allies = vec![
        seed_player(Seed {
            puuid: "you",
            name: "Night Courier",
            tag: "YUM",
            region: Region::Euw1,
            champion_id: 98,
            champion: "Shen",
            team: TeamSide::Order,
            local: true,
            hidden: false,
            rank: Some(rank("EMERALD", "II", 42, 57, 43)),
            games: 96,
            wins: 56,
            k: 2.1,
            d: 2.0,
            a: 2.7,
            role: Role::Top,
            role_share: 0.81,
            main: Role::Top,
            main_share: 0.81,
            last_10: &[
                true, true, false, true, true, false, true, true, false, true,
            ],
            stamps: vec![stamp("熟", "Mastery 7", HankoTone::Gold, "Mastery 7")],
            mastery_level: Some(7),
            mastery_points: Some(420_000),
            spells: [4, 12],
            keystone: 8437,
        }),
        seed_player(Seed {
            puuid: "moss",
            name: "Moss Lantern",
            tag: "EUW",
            region: Region::Euw1,
            champion_id: 203,
            champion: "Kindred",
            team: TeamSide::Order,
            local: false,
            hidden: false,
            rank: Some(rank("DIAMOND", "IV", 12, 61, 39)),
            games: 142,
            wins: 78,
            k: 4.2,
            d: 2.4,
            a: 4.2,
            role: Role::Jungle,
            role_share: 0.88,
            main: Role::Jungle,
            main_share: 0.88,
            last_10: &[true, true, true, true, true, false, true, true, true, false],
            stamps: vec![
                stamp(
                    "一",
                    "One-trick 74%",
                    HankoTone::Gold,
                    "14 of 19 recent ranked games",
                ),
                stamp(
                    "連",
                    "5W streak",
                    HankoTone::Positive,
                    "Won the last 5 ranked games",
                ),
            ],
            mastery_level: Some(7),
            mastery_points: Some(310_000),
            spells: [11, 4],
            keystone: 8128,
        }),
        seed_player(Seed {
            puuid: "paper",
            name: "Paper Kite",
            tag: "KR1",
            region: Region::Kr,
            champion_id: 134,
            champion: "Syndra",
            team: TeamSide::Order,
            local: false,
            hidden: false,
            rank: Some(rank("PLATINUM", "I", 70, 51, 49)),
            games: 41,
            wins: 22,
            k: 3.4,
            d: 2.2,
            a: 3.4,
            role: Role::Mid,
            role_share: 0.65,
            main: Role::Mid,
            main_share: 0.65,
            last_10: &[
                true, false, true, false, true, true, false, true, false, false,
            ],
            stamps: vec![stamp(
                "初",
                "First time",
                HankoTone::Primary,
                "0 ranked games on Syndra",
            )],
            mastery_level: Some(6),
            mastery_points: Some(188_000),
            spells: [4, 12],
            keystone: 8112,
        }),
        seed_player(Seed {
            puuid: "bloom",
            name: "Static Bloom",
            tag: "0099",
            region: Region::Euw1,
            champion_id: 222,
            champion: "Jinx",
            team: TeamSide::Order,
            local: false,
            hidden: false,
            rank: Some(rank("EMERALD", "IV", 8, 53, 47)),
            games: 64,
            wins: 35,
            k: 4.1,
            d: 2.8,
            a: 4.0,
            role: Role::Adc,
            role_share: 0.74,
            main: Role::Adc,
            main_share: 0.74,
            last_10: &[
                true, false, true, true, false, true, true, false, true, false,
            ],
            stamps: Vec::new(),
            mastery_level: Some(6),
            mastery_points: Some(90_000),
            spells: [7, 4],
            keystone: 8005,
        }),
        seed_player(Seed {
            puuid: "ferry",
            name: "Quiet Ferry",
            tag: "SUP",
            region: Region::Euw1,
            champion_id: 267,
            champion: "Nami",
            team: TeamSide::Order,
            local: false,
            hidden: false,
            rank: Some(rank("GOLD", "I", 33, 49, 51)),
            games: 30,
            wins: 15,
            k: 1.2,
            d: 3.4,
            a: 6.4,
            role: Role::Support,
            role_share: 0.58,
            main: Role::Support,
            main_share: 0.58,
            last_10: &[
                false, false, false, true, false, true, false, true, true, false,
            ],
            stamps: vec![stamp(
                "連",
                "3L streak",
                HankoTone::Danger,
                "Lost the last 3 ranked games",
            )],
            mastery_level: Some(5),
            mastery_points: Some(40_000),
            spells: [3, 4],
            keystone: 8465,
        }),
    ];
    let enemies = vec![
        seed_player(Seed {
            puuid: "iron",
            name: "Iron Brush",
            tag: "EUW",
            region: Region::Euw1,
            champion_id: 54,
            champion: "Malphite",
            team: TeamSide::Chaos,
            local: false,
            hidden: false,
            rank: Some(rank("EMERALD", "I", 19, 55, 45)),
            games: 88,
            wins: 49,
            k: 2.4,
            d: 2.2,
            a: 3.3,
            role: Role::Top,
            role_share: 0.79,
            main: Role::Top,
            main_share: 0.79,
            last_10: &[
                true, true, false, true, true, false, true, true, false, true,
            ],
            stamps: vec![stamp("熟", "Mastery 7", HankoTone::Gold, "Mastery 7")],
            mastery_level: Some(7),
            mastery_points: Some(250_000),
            spells: [4, 12],
            keystone: 8437,
        }),
        seed_player(Seed {
            puuid: "",
            name: "",
            tag: "",
            region: Region::Euw1,
            champion_id: 234,
            champion: "Viego",
            team: TeamSide::Chaos,
            local: false,
            hidden: true,
            rank: None,
            games: 0,
            wins: 0,
            k: 0.0,
            d: 0.0,
            a: 0.0,
            role: Role::Jungle,
            role_share: 0.0,
            main: Role::Jungle,
            main_share: 0.0,
            last_10: &[],
            stamps: Vec::new(),
            mastery_level: None,
            mastery_points: None,
            spells: [11, 4],
            keystone: 0,
        }),
        seed_player(Seed {
            puuid: "silk",
            name: "Silk Comet",
            tag: "MAO",
            region: Region::Euw1,
            champion_id: 103,
            champion: "Ahri",
            team: TeamSide::Chaos,
            local: false,
            hidden: false,
            rank: Some(rank("PLATINUM", "II", 41, 52, 48)),
            games: 0,
            wins: 0,
            k: 0.0,
            d: 1.0,
            a: 0.0,
            role: Role::Mid,
            role_share: 0.71,
            main: Role::Mid,
            main_share: 0.71,
            last_10: &[
                true, false, true, false, true, true, false, true, false, false,
            ],
            stamps: vec![stamp(
                "初",
                "First time",
                HankoTone::Primary,
                "0 ranked games on Ahri",
            )],
            mastery_level: Some(3),
            mastery_points: Some(24_000),
            spells: [4, 14],
            keystone: 8229,
        }),
        seed_player(Seed {
            puuid: "tide",
            name: "Low Tide",
            tag: "3042",
            region: Region::Euw1,
            champion_id: 51,
            champion: "Caitlyn",
            team: TeamSide::Chaos,
            local: false,
            hidden: false,
            rank: Some(rank("EMERALD", "III", 55, 55, 45)),
            games: 37,
            wins: 18,
            k: 3.2,
            d: 3.0,
            a: 3.7,
            role: Role::Adc,
            role_share: 0.31,
            main: Role::Mid,
            main_share: 0.31,
            last_10: &[
                false, true, false, false, true, false, true, false, false, true,
            ],
            stamps: vec![stamp(
                "外",
                "Off-role",
                HankoTone::Warning,
                "BOT is 31% of recent ranked games",
            )],
            mastery_level: Some(5),
            mastery_points: Some(70_000),
            spells: [4, 7],
            keystone: 8008,
        }),
        seed_player(Seed {
            puuid: "honey",
            name: "Honey Ink",
            tag: "BEE",
            region: Region::Euw1,
            champion_id: 16,
            champion: "Soraka",
            team: TeamSide::Chaos,
            local: false,
            hidden: false,
            rank: Some(rank("GOLD", "II", 60, 54, 46)),
            games: 9,
            wins: 5,
            k: 1.1,
            d: 2.4,
            a: 5.4,
            role: Role::Support,
            role_share: 0.83,
            main: Role::Support,
            main_share: 0.83,
            last_10: &[
                true, false, true, true, false, true, true, false, true, false,
            ],
            stamps: vec![stamp(
                "帰",
                "Returning",
                HankoTone::Neutral,
                "No ranked game in the last 30 days",
            )],
            mastery_level: Some(4),
            mastery_points: Some(18_000),
            spells: [4, 3],
            keystone: 8214,
        }),
    ];
    let ally_board = identity_board(false, LaneConfidence::High);
    let mut enemy_board = identity_board(true, LaneConfidence::Medium);
    enemy_board.slots[1].confidence = LaneConfidence::High;
    enemy_board.slots[0].confidence = LaneConfidence::High;
    enemy_board.slots[4].confidence = LaneConfidence::High;
    let enemy_baseline = enemy_board.clone();
    LiveRoster {
        game_id: 1_624_001,
        region: Region::Euw1,
        queue: QueueType::RankedSolo,
        game_length_secs: 12 * 60 + 34,
        allies,
        enemies,
        ally_board,
        enemy_board,
        enemy_baseline,
        screen: LiveScreen::Loaded,
        loaded: 10,
        expected: 10,
        rate_limit_secs: None,
        incomplete: 0,
        error: None,
        lcd_fallback: false,
    }
}

fn loading_roster() -> LiveRoster {
    let mut roster = loaded_roster();
    roster.screen = LiveScreen::Loading;
    roster.game_length_secs = 0;
    roster.loaded = 6;
    for player in roster.allies.iter_mut().chain(roster.enemies.iter_mut()) {
        player.history_status = FetchCellStatus::Pending;
        player.mastery_status = FetchCellStatus::Pending;
        player.stamps.clear();
        player.last_10.clear();
    }
    // Full skeletons for ally support, enemy mid.
    blank_pending(&mut roster.allies[4]);
    blank_pending(&mut roster.enemies[2]);
    roster
}

fn blank_pending(player: &mut LiveParticipant) {
    player.champion_id = 0;
    player.champion_name.clear();
    player.riot_id = RiotId::new("", "", Region::Euw1);
    player.rank = None;
    player.rank_status = FetchCellStatus::Pending;
    player.history_status = FetchCellStatus::Pending;
    player.mastery_status = FetchCellStatus::Pending;
    player.is_hidden = false;
}

fn partial_roster() -> LiveRoster {
    let mut roster = loaded_roster();
    roster.screen = LiveScreen::Partial;
    roster.game_length_secs = 3 * 60 + 12;
    roster.rate_limit_secs = Some(40);
    roster.incomplete = 2;
    roster.allies[1].rank = None;
    roster.allies[1].rank_status = FetchCellStatus::Unavailable;
    roster.enemies[3].history_status = FetchCellStatus::Unavailable;
    roster.enemies[3].champ_games = 0;
    roster.enemies[3].last_10.clear();
    roster
}
