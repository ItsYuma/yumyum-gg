use std::time::{SystemTime, UNIX_EPOCH};

use yumyum_core::{DataSourceMode, GameflowPhase, OverlayDisplayMode};

pub fn format_duration(secs: u32) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

pub fn format_relative_time(epoch_ms: i64) -> String {
    if epoch_ms <= 0 {
        return String::new();
    }
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let diff_secs = ((now_ms - epoch_ms).max(0)) / 1000;
    if diff_secs < 60 {
        "Just now".to_string()
    } else if diff_secs < 3600 {
        format!("{}m ago", diff_secs / 60)
    } else if diff_secs < 86_400 {
        format!("{}h ago", diff_secs / 3600)
    } else if diff_secs < 2_592_000 {
        format!("{}d ago", diff_secs / 86_400)
    } else {
        format!("{}mo ago", diff_secs / 2_592_000)
    }
}

pub fn multikill_label(max_multikill: u32) -> Option<&'static str> {
    match max_multikill {
        2 => Some("Double"),
        3 => Some("Triple"),
        4 => Some("Quadra"),
        5.. => Some("Penta"),
        _ => None,
    }
}

pub fn format_gold(gold: u32) -> String {
    if gold >= 1000 {
        format!("{:.1}k", gold as f32 / 1000.0)
    } else {
        gold.to_string()
    }
}

pub fn format_signed(value: i32) -> String {
    if value > 0 {
        format!("+{value}")
    } else {
        value.to_string()
    }
}

pub fn format_percent(value: f32) -> String {
    format!("{value:.0}%")
}

pub fn format_one_decimal(value: f32) -> String {
    format!("{value:.1}")
}

pub fn format_signed_one(value: f32) -> String {
    if !value.is_finite() || value.abs() < 0.05 {
        return "0.0".to_string();
    }
    if value > 0.0 {
        format!("+{value:.1}")
    } else {
        format!("{value:.1}")
    }
}

pub fn skill_priority(raw: &str) -> String {
    let letters: Vec<String> = raw
        .chars()
        .filter(|ch| matches!(ch, 'Q' | 'W' | 'E' | 'R' | 'q' | 'w' | 'e' | 'r'))
        .map(|ch| ch.to_ascii_uppercase().to_string())
        .collect();
    if letters.is_empty() {
        "—".to_string()
    } else {
        letters.join(" > ")
    }
}

pub fn phase_label(phase: GameflowPhase) -> &'static str {
    match phase {
        GameflowPhase::None => "Idle",
        GameflowPhase::Lobby => "Lobby",
        GameflowPhase::Matchmaking => "Queue",
        GameflowPhase::ReadyCheck => "Ready Check",
        GameflowPhase::ChampSelect => "Champ Select",
        GameflowPhase::GameStart => "Game Start",
        GameflowPhase::InProgress => "In Game",
        GameflowPhase::WaitingForStats => "Waiting for Stats",
        GameflowPhase::PreEndOfGame => "Post Game",
        GameflowPhase::EndOfGame => "End of Game",
        GameflowPhase::Reconnect => "Reconnect",
    }
}

pub fn data_source_label(mode: DataSourceMode) -> &'static str {
    match mode {
        DataSourceMode::Hybrid => "Hybrid",
        DataSourceMode::RiotOfficialOnly => "Riot Official",
        DataSourceMode::OpggMcpOnly => "Fallback MCP",
        DataSourceMode::YumyumApiOnly => "YumYum API",
    }
}

pub fn overlay_mode_label(mode: OverlayDisplayMode) -> &'static str {
    match mode {
        OverlayDisplayMode::Always => "Always",
        OverlayDisplayMode::Hold => "Hold Tab",
        OverlayDisplayMode::Never => "Never",
    }
}
