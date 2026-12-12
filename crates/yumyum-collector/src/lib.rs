//! Offline collector for a YumYum.gg pairwise draft matrix.
//!
//! Reads `RIOT_API_KEY` from the environment. The key is never written into the
//! checkpoint database or the exported matrix.

mod aggregate;
mod limit;
mod parse;
mod run;
mod store;

use std::path::PathBuf;

use anyhow::{Result, bail};

pub use run::run;

pub const HELP: &str = "\
yumyum-collector — build a YumYum.gg draft matrix from Riot match data

Usage:
  yumyum-collector [options]

Options:
  --regions <list>         Platform ids, comma-separated (default: euw1)
  --tiers <list>           Ranked tiers, comma-separated (default: EMERALD,DIAMOND,MASTER)
  --target-matches <n>     Ranked games to keep (default: 30000)
  --patch <major.minor>    Patch to keep (default: latest Data Dragon patch)
  --db <path>              SQLite checkpoint (default: collector-state.db)
  --out <path>             Matrix file. A .gz path is gzip JSON (default: draft-matrix-latest.json.gz)
  --min-pair-games <n>     Drop pairs below this sample (default: 15)
  --export-only            Rebuild --out from --db and do not call the Riot API
  --help                   Show this help

Reads RIOT_API_KEY from the environment. The key is never written to the database or the matrix.
Share the .json.gz file, or publish it as the draft-matrix GitHub release asset.
In YumYum, open Settings and choose Import .json.gz, or wait for Refresh from GitHub.
";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    pub regions: Option<Vec<String>>,
    pub tiers: Option<Vec<String>>,
    pub target_matches: u32,
    pub patch: Option<String>,
    pub db: PathBuf,
    pub out: PathBuf,
    pub min_pair_games: u32,
    pub export_only: bool,
    pub help: bool,
}

impl Args {
    pub fn parse<I, S>(args: I) -> Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut args = args.into_iter().map(Into::into);
        let _program = args.next();
        let mut parsed = Self {
            regions: None,
            tiers: None,
            target_matches: 30_000,
            patch: None,
            db: PathBuf::from("collector-state.db"),
            out: PathBuf::from("draft-matrix-latest.json.gz"),
            min_pair_games: 15,
            export_only: false,
            help: false,
        };
        while let Some(arg) = args.next() {
            if arg == "--help" || arg == "-h" {
                parsed.help = true;
                continue;
            }
            if arg == "--export-only" {
                parsed.export_only = true;
                continue;
            }
            let (name, inline) = arg
                .split_once('=')
                .map(|(name, value)| (name.to_string(), Some(value.to_string())))
                .unwrap_or((arg, None));
            if !matches!(
                name.as_str(),
                "--regions"
                    | "--tiers"
                    | "--target-matches"
                    | "--patch"
                    | "--db"
                    | "--out"
                    | "--min-pair-games"
            ) {
                bail!("unknown option {name}");
            }
            let value = match inline {
                Some(value) => value,
                None => args
                    .next()
                    .ok_or_else(|| anyhow::anyhow!("missing value for {name}"))?,
            };
            match name.as_str() {
                "--regions" => parsed.regions = Some(split_list(&value)),
                "--tiers" => parsed.tiers = Some(split_list(&value)),
                "--target-matches" => {
                    parsed.target_matches = value
                        .parse()
                        .with_context_number("--target-matches", &value)?;
                }
                "--patch" => parsed.patch = Some(value),
                "--db" => parsed.db = PathBuf::from(value),
                "--out" => parsed.out = PathBuf::from(value),
                "--min-pair-games" => {
                    parsed.min_pair_games = value
                        .parse()
                        .with_context_number("--min-pair-games", &value)?;
                }
                _ => bail!("unknown option {name}"),
            }
        }
        Ok(parsed)
    }
}

fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| part.to_string())
        .collect()
}

trait NumberError<T> {
    fn with_context_number(self, flag: &str, value: &str) -> Result<T>;
}

impl<T> NumberError<T> for std::result::Result<T, std::num::ParseIntError> {
    fn with_context_number(self, flag: &str, value: &str) -> Result<T> {
        self.map_err(|_| anyhow::anyhow!("{flag} expected a number, got '{value}'"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_collection_brief() {
        let args = Args::parse(["yumyum-collector"]).unwrap();
        assert_eq!(args.target_matches, 30_000);
        assert_eq!(args.min_pair_games, 15);
        assert_eq!(args.db, PathBuf::from("collector-state.db"));
        assert_eq!(args.out, PathBuf::from("draft-matrix-latest.json.gz"));
        assert!(args.regions.is_none());
        assert!(args.tiers.is_none());
        assert!(!args.export_only);
        assert!(HELP.contains("--export-only"));
        assert!(HELP.contains("--min-pair-games"));
        assert!(HELP.contains("RIOT_API_KEY"));
    }

    #[test]
    fn flags_override_defaults() {
        let args = Args::parse([
            "yumyum-collector",
            "--regions",
            "euw1,na1,kr",
            "--tiers=DIAMOND",
            "--target-matches",
            "100",
            "--patch",
            "15.24",
            "--db",
            "state.db",
            "--out",
            "out.json",
            "--min-pair-games",
            "20",
            "--export-only",
        ])
        .unwrap();
        assert_eq!(
            args.regions.unwrap(),
            vec!["euw1".to_string(), "na1".to_string(), "kr".to_string()]
        );
        assert_eq!(args.tiers.unwrap(), vec!["DIAMOND".to_string()]);
        assert_eq!(args.target_matches, 100);
        assert_eq!(args.patch.as_deref(), Some("15.24"));
        assert_eq!(args.db, PathBuf::from("state.db"));
        assert_eq!(args.out, PathBuf::from("out.json"));
        assert_eq!(args.min_pair_games, 20);
        assert!(args.export_only);
    }

    #[test]
    fn help_and_unknown_flags() {
        assert!(Args::parse(["yumyum-collector", "--help"]).unwrap().help);
        let error = Args::parse(["yumyum-collector", "--nope"]).unwrap_err();
        assert!(error.to_string().contains("unknown option"));
    }
}
