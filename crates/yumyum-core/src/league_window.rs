//! League `Config/game.cfg` window mode.
//!
//! The client writes `WindowMode` under `[General]`: `0` fullscreen, `1` windowed,
//! `2` borderless. Anything else is not a hint.

/// Copy shown when League is exclusive fullscreen and overlays cannot draw on top.
pub const LEAGUE_FULLSCREEN_HINT: &str =
    "League is in Fullscreen. Overlays need Borderless or Windowed.";

/// `WindowMode` value from League's `Config/game.cfg`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LeagueWindowMode {
    /// `WindowMode=0`. Exclusive fullscreen. Overlays cannot stay on top.
    Fullscreen,
    /// `WindowMode=1`.
    Windowed,
    /// `WindowMode=2`. Borderless windowed.
    Borderless,
}

impl LeagueWindowMode {
    pub const fn is_fullscreen(self) -> bool {
        matches!(self, Self::Fullscreen)
    }
}

/// Hint copy when `mode` is exclusive fullscreen.
pub const fn fullscreen_hint(mode: Option<LeagueWindowMode>) -> Option<&'static str> {
    match mode {
        Some(mode) if mode.is_fullscreen() => Some(LEAGUE_FULLSCREEN_HINT),
        _ => None,
    }
}

/// Parses `WindowMode` from the `[General]` section of a `game.cfg` file.
///
/// Section and key names are case-insensitive. The last `WindowMode` value in
/// `[General]` wins, including an invalid value that clears an earlier one.
/// Missing section, missing key, and any value other than `0`, `1`, or `2`
/// return `None`.
pub fn parse_league_window_mode(contents: &str) -> Option<LeagueWindowMode> {
    let contents = contents.trim_start_matches('\u{feff}');
    let mut in_general = false;
    let mut seen: Option<Option<LeagueWindowMode>> = None;
    for line in contents.lines() {
        let line = meaningful_line(line);
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            in_general =
                section_name(line).is_some_and(|name| name.eq_ignore_ascii_case("general"));
            continue;
        }
        if !in_general {
            continue;
        }
        let Some((key, value)) = key_value(line) else {
            continue;
        };
        if !key.eq_ignore_ascii_case("windowmode") {
            continue;
        }
        seen = Some(mode_from_value(value));
    }
    seen.flatten()
}

fn meaningful_line(line: &str) -> &str {
    strip_inline_comment(line).trim()
}

fn strip_inline_comment(line: &str) -> &str {
    let mut end = line.len();
    for (idx, ch) in line.char_indices() {
        if ch == ';' || ch == '#' {
            end = idx;
            break;
        }
    }
    &line[..end]
}

fn section_name(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix('[')?;
    let (name, _) = rest.split_once(']')?;
    let name = name.trim();
    if name.is_empty() { None } else { Some(name) }
}

fn key_value(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty() {
        None
    } else {
        Some((key, value.trim()))
    }
}

fn mode_from_value(value: &str) -> Option<LeagueWindowMode> {
    match value {
        "0" => Some(LeagueWindowMode::Fullscreen),
        "1" => Some(LeagueWindowMode::Windowed),
        "2" => Some(LeagueWindowMode::Borderless),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_three_window_modes_and_fullscreen_hint() {
        assert_eq!(
            parse_league_window_mode("[General]\nWindowMode=0\n"),
            Some(LeagueWindowMode::Fullscreen)
        );
        assert_eq!(
            parse_league_window_mode("[General]\nWindowMode=1\n"),
            Some(LeagueWindowMode::Windowed)
        );
        assert_eq!(
            parse_league_window_mode("[General]\nWindowMode=2\n"),
            Some(LeagueWindowMode::Borderless)
        );
        assert!(LeagueWindowMode::Fullscreen.is_fullscreen());
        assert!(!LeagueWindowMode::Windowed.is_fullscreen());
        assert!(!LeagueWindowMode::Borderless.is_fullscreen());
        assert_eq!(
            fullscreen_hint(Some(LeagueWindowMode::Fullscreen)),
            Some(LEAGUE_FULLSCREEN_HINT)
        );
        assert_eq!(
            LEAGUE_FULLSCREEN_HINT,
            "League is in Fullscreen. Overlays need Borderless or Windowed."
        );
        assert_eq!(fullscreen_hint(Some(LeagueWindowMode::Windowed)), None);
        assert_eq!(fullscreen_hint(Some(LeagueWindowMode::Borderless)), None);
        assert_eq!(fullscreen_hint(None), None);
    }

    #[test]
    fn missing_empty_and_wrong_section_are_not_a_hint() {
        assert_eq!(parse_league_window_mode(""), None);
        assert_eq!(parse_league_window_mode("   \n\n\t"), None);
        assert_eq!(parse_league_window_mode("\u{feff}"), None);
        assert_eq!(
            parse_league_window_mode("[General]\nWidth=1920\nHeight=1080\n"),
            None
        );
        assert_eq!(parse_league_window_mode("WindowMode=0\n"), None);
        assert_eq!(
            parse_league_window_mode("[Game]\nWindowMode=0\n[Performance]\nWindowMode=2\n"),
            None
        );
        assert_eq!(
            parse_league_window_mode("[GeneralSettings]\nWindowMode=0\n"),
            None
        );
    }

    #[test]
    fn tolerates_bom_whitespace_newlines_comments_and_other_sections() {
        let cfg = "\u{feff}  [ General ]  ; client\r\n\r\n# note\r\n  WindowMode  =  0  \r\nWidth=1920\r\n";
        assert_eq!(
            parse_league_window_mode(cfg),
            Some(LeagueWindowMode::Fullscreen)
        );
        assert_eq!(
            parse_league_window_mode("[general]\nwindowmode=2 ; borderless\n"),
            Some(LeagueWindowMode::Borderless)
        );
        assert_eq!(
            parse_league_window_mode("[GENERAL]\nWINDOWMODE=1 # windowed\n"),
            Some(LeagueWindowMode::Windowed)
        );
        let realistic = "\
[General]
EnableReplayApi=0
WindowMode=2
Width=1920
Height=1080

[Performance]
GraphicsQuality=1
WindowMode=0
";
        assert_eq!(
            parse_league_window_mode(realistic),
            Some(LeagueWindowMode::Borderless)
        );
        assert_eq!(
            parse_league_window_mode("[Game]\nWindowMode=0\n[General]\nWidth=1280\nWindowMode=1\n"),
            Some(LeagueWindowMode::Windowed)
        );
    }

    #[test]
    fn last_window_mode_value_wins_and_garbage_is_none() {
        assert_eq!(
            parse_league_window_mode("[General]\nWindowMode=0\nWindowMode=1\n"),
            Some(LeagueWindowMode::Windowed)
        );
        assert_eq!(
            parse_league_window_mode(
                "[General]\nWindowMode=2\n[Game]\nFoo=1\n[General]\nWindowMode=0\n"
            ),
            Some(LeagueWindowMode::Fullscreen)
        );
        assert_eq!(
            parse_league_window_mode("[General]\nWindowMode=0\nWindowMode=abc\n"),
            None
        );
        assert_eq!(
            parse_league_window_mode("[General]\nWindowMode=abc\nWindowMode=2\n"),
            Some(LeagueWindowMode::Borderless)
        );
        for garbage in ["3", "-1", "99", "abc", "", "1.5", "02", "+2", "0x2", "2px"] {
            let cfg = format!("[General]\nWindowMode={garbage}\n");
            assert_eq!(parse_league_window_mode(&cfg), None, "{garbage}");
        }
        assert_eq!(parse_league_window_mode("[[[[\n====\n\0"), None);
        assert_eq!(
            parse_league_window_mode("WindowMode=\n[General]\n=\n"),
            None
        );
    }
}
