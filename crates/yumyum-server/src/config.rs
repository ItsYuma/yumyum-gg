//! Process configuration. Production reads the environment; tests build a
//! [`ServerConfig`] directly so they never touch process globals.

use std::time::Duration;

use anyhow::{Context, Result};

/// Tunables for the API process.
///
/// Cache windows match the Goldilocks policy: profiles stay fresh for 3
/// minutes and reusable for 15, match bodies idle out of RAM after an hour,
/// live games expire in 45s (30s when the player is not in a game), and Riot
/// IDs stay fresh for 6 hours.
#[derive(Debug, Clone)]
pub struct ServerConfig {
    pub bind_addr: String,
    pub riot_api_key: String,
    pub platform_base_override: Option<String>,
    pub regional_base_override: Option<String>,
    pub snapshot_dir: String,
    pub database_path: String,
    pub admin_token: Option<String>,
    pub client_api_token: Option<String>,
    pub max_ram_cache_mb: u64,
    pub rate_limit_rps: f64,
    pub rate_limit_burst: f64,
    pub snapshot_poll_secs: u64,
    pub profile_fresh: Duration,
    pub profile_swr: Duration,
    pub profile_refresh_cooldown: Duration,
    pub match_idle: Duration,
    pub live_positive_ttl: Duration,
    pub live_negative_ttl: Duration,
    pub identity_fresh: Duration,
    pub identity_swr: Duration,
    pub request_timeout: Duration,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind_addr: "0.0.0.0:8080".to_string(),
            riot_api_key: String::new(),
            platform_base_override: None,
            regional_base_override: None,
            snapshot_dir: "snapshots".to_string(),
            database_path: "yumyum.db".to_string(),
            admin_token: None,
            client_api_token: None,
            max_ram_cache_mb: 512,
            rate_limit_rps: 50.0,
            rate_limit_burst: 100.0,
            snapshot_poll_secs: 30,
            profile_fresh: Duration::from_secs(180),
            profile_swr: Duration::from_secs(900),
            profile_refresh_cooldown: Duration::from_secs(90),
            match_idle: Duration::from_secs(3600),
            live_positive_ttl: Duration::from_secs(45),
            live_negative_ttl: Duration::from_secs(30),
            identity_fresh: Duration::from_secs(6 * 60 * 60),
            identity_swr: Duration::from_secs(24 * 60 * 60),
            request_timeout: Duration::from_secs(12),
        }
    }
}

impl ServerConfig {
    pub fn from_env() -> Result<Self> {
        Self::from_vars(|key| std::env::var(key).ok())
    }

    pub fn from_vars(mut var: impl FnMut(&str) -> Option<String>) -> Result<Self> {
        let mut config = Self::default();
        if let Some(value) = read(&mut var, "BIND_ADDR") {
            config.bind_addr = value;
        }
        if let Some(value) = read(&mut var, "RIOT_API_KEY") {
            config.riot_api_key = value;
        }
        config.platform_base_override = read(&mut var, "RIOT_PLATFORM_BASE_OVERRIDE");
        config.regional_base_override = read(&mut var, "RIOT_REGIONAL_BASE_OVERRIDE");
        if let Some(value) = read(&mut var, "SNAPSHOT_DIR") {
            config.snapshot_dir = value;
        }
        if let Some(value) = read(&mut var, "DATABASE_PATH") {
            config.database_path = value;
        }
        config.admin_token = read(&mut var, "ADMIN_TOKEN");
        config.client_api_token = read(&mut var, "CLIENT_API_TOKEN");
        if let Some(value) = read(&mut var, "MAX_RAM_CACHE_MB") {
            config.max_ram_cache_mb = value.parse().context("MAX_RAM_CACHE_MB")?;
        }
        if let Some(value) = read(&mut var, "RATE_LIMIT_RPS") {
            config.rate_limit_rps = value.parse().context("RATE_LIMIT_RPS")?;
        }
        if let Some(value) = read(&mut var, "RATE_LIMIT_BURST") {
            config.rate_limit_burst = value.parse().context("RATE_LIMIT_BURST")?;
        }
        if let Some(value) = read(&mut var, "SNAPSHOT_POLL_SECS") {
            config.snapshot_poll_secs = value.parse().context("SNAPSHOT_POLL_SECS")?;
        }
        Ok(config)
    }

    pub fn ram_cache_bytes(&self) -> u64 {
        self.max_ram_cache_mb.max(32).saturating_mul(1024 * 1024)
    }
}

fn read(var: &mut impl FnMut(&str) -> Option<String>, key: &str) -> Option<String> {
    var(key)
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn env_overlay_parses_the_documented_keys() {
        let mut vars = HashMap::new();
        vars.insert("BIND_ADDR", "127.0.0.1:9");
        vars.insert("RIOT_API_KEY", "rgapi-test");
        vars.insert("RIOT_PLATFORM_BASE_OVERRIDE", "http://127.0.0.1:1");
        vars.insert("MAX_RAM_CACHE_MB", "128");
        vars.insert("RATE_LIMIT_RPS", "12.5");
        vars.insert("RATE_LIMIT_BURST", "40");
        vars.insert("SNAPSHOT_POLL_SECS", "15");
        vars.insert("ADMIN_TOKEN", "secret");
        vars.insert("CLIENT_API_TOKEN", "");
        let config =
            ServerConfig::from_vars(|key| vars.get(key).map(|value| (*value).to_string())).unwrap();
        assert_eq!(config.bind_addr, "127.0.0.1:9");
        assert_eq!(config.riot_api_key, "rgapi-test");
        assert_eq!(
            config.platform_base_override.as_deref(),
            Some("http://127.0.0.1:1")
        );
        assert_eq!(config.max_ram_cache_mb, 128);
        assert!((config.rate_limit_rps - 12.5).abs() < f64::EPSILON);
        assert!((config.rate_limit_burst - 40.0).abs() < f64::EPSILON);
        assert_eq!(config.snapshot_poll_secs, 15);
        assert_eq!(config.admin_token.as_deref(), Some("secret"));
        assert!(config.client_api_token.is_none());
        assert_eq!(config.profile_fresh, Duration::from_secs(180));
        assert_eq!(config.profile_refresh_cooldown, Duration::from_secs(90));
        assert_eq!(config.live_positive_ttl, Duration::from_secs(45));
        assert_eq!(config.live_negative_ttl, Duration::from_secs(30));
    }
}
