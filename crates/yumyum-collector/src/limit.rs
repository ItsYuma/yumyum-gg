//! Adaptive app-rate limiter driven by Riot's rate-limit headers.
//!
//! [`AppLimiter`] is the original single-bucket clock. [`RouteLimiter`] keeps a
//! separate app budget per routing host and a method budget per host plus
//! method, so crawling EUW and NA at the same time does not share a window.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

const BASE_SHORT: u32 = 18;
const BASE_SHORT_SECS: u64 = 1;
const BASE_LONG: u32 = 95;
const BASE_LONG_SECS: u64 = 120;

/// Local request clock. Starts at a personal-key pace and widens when Riot
/// advertises a larger production budget.
#[derive(Debug)]
#[allow(dead_code)]
pub struct AppLimiter {
    short_limit: u32,
    short_window: Duration,
    long_limit: u32,
    long_window: Duration,
    hits: VecDeque<Instant>,
}

impl Default for AppLimiter {
    fn default() -> Self {
        Self::baseline()
    }
}

#[allow(dead_code)]
impl AppLimiter {
    pub fn baseline() -> Self {
        Self {
            short_limit: BASE_SHORT,
            short_window: Duration::from_secs(BASE_SHORT_SECS),
            long_limit: BASE_LONG,
            long_window: Duration::from_secs(BASE_LONG_SECS),
            hits: VecDeque::new(),
        }
    }

    /// `(short limit, short seconds, long limit, long seconds)` after headroom.
    #[cfg(test)]
    pub fn budgets(&self) -> (u32, u64, u32, u64) {
        (
            self.short_limit,
            self.short_window.as_secs(),
            self.long_limit,
            self.long_window.as_secs(),
        )
    }

    /// Applies `X-App-Rate-Limit` (`20:1,100:120`). Each window keeps 90% headroom.
    pub fn observe_limit(&mut self, header: &str) {
        for (count, seconds) in parse_rate_pairs(header) {
            let budget = headroom(count);
            let window = Duration::from_secs(seconds.max(1));
            if seconds <= 10 {
                self.short_limit = budget;
                self.short_window = window;
            } else {
                self.long_limit = budget;
                self.long_window = window;
            }
        }
    }

    pub async fn acquire(&mut self) {
        loop {
            let now = Instant::now();
            self.prune(now);
            let short_used = self
                .hits
                .iter()
                .filter(|hit| now.duration_since(**hit) < self.short_window)
                .count() as u32;
            if short_used < self.short_limit && (self.hits.len() as u32) < self.long_limit {
                self.hits.push_back(now);
                return;
            }
            let wait = self.soonest_slot(now).max(Duration::from_millis(20));
            tokio::time::sleep(wait).await;
        }
    }

    pub async fn penalize(&mut self, delay: Duration) {
        self.hits.clear();
        tokio::time::sleep(delay.max(Duration::from_secs(1))).await;
    }

    fn prune(&mut self, now: Instant) {
        while self
            .hits
            .front()
            .is_some_and(|hit| now.duration_since(*hit) >= self.long_window)
        {
            self.hits.pop_front();
        }
    }

    fn soonest_slot(&self, now: Instant) -> Duration {
        let short_full = self
            .hits
            .iter()
            .filter(|hit| now.duration_since(**hit) < self.short_window)
            .count() as u32
            >= self.short_limit;
        let long_full = self.hits.len() as u32 >= self.long_limit;
        let mut wait = Duration::from_millis(50);
        if short_full
            && let Some(oldest) = self
                .hits
                .iter()
                .find(|hit| now.duration_since(**hit) < self.short_window)
        {
            wait = wait.max(
                self.short_window
                    .saturating_sub(now.duration_since(*oldest)),
            );
        }
        if long_full && let Some(oldest) = self.hits.front() {
            wait = wait.max(self.long_window.saturating_sub(now.duration_since(*oldest)));
        }
        wait
    }
}

pub fn parse_rate_pairs(header: &str) -> Vec<(u32, u64)> {
    header
        .split(',')
        .filter_map(|part| {
            let (count, seconds) = part.trim().split_once(':')?;
            let count = count.trim().parse::<u32>().ok()?;
            let seconds = seconds.trim().parse::<u64>().ok()?;
            (count > 0 && seconds > 0).then_some((count, seconds))
        })
        .collect()
}

pub fn retry_after(value: Option<&str>) -> Duration {
    let Some(value) = value else {
        return Duration::from_secs(1);
    };
    match value.trim().parse::<u64>() {
        Ok(seconds) if seconds > 0 => Duration::from_secs(seconds),
        _ => Duration::from_secs(1),
    }
}

fn headroom(limit: u32) -> u32 {
    ((limit as f32) * 0.9).floor().max(1.0) as u32
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct WindowBudget {
    pub limit: u32,
    pub seconds: u64,
    pub observed: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code))]
pub struct RouteBudgets {
    pub app: Vec<WindowBudget>,
    pub method: Vec<WindowBudget>,
    pub penalty_secs: u64,
}

#[derive(Debug, Clone)]
struct RateWindow {
    limit: u32,
    seconds: u64,
    observed: u32,
    observed_at: Option<Instant>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PenaltyState {
    #[default]
    Clear,
    Active {
        until: Instant,
        secs: u64,
    },
}

impl PenaltyState {
    fn remaining(&self, now: Instant) -> Option<Duration> {
        match self {
            Self::Active { until, .. } if *until > now => {
                Some(until.saturating_duration_since(now))
            }
            _ => None,
        }
    }

    fn active_secs(&self, now: Instant) -> u64 {
        match self {
            Self::Active { until, secs } if *until > now => *secs,
            _ => 0,
        }
    }

    fn assign(&mut self, delay: Duration, now: Instant) {
        let delay = delay.max(Duration::from_secs(1));
        *self = Self::Active {
            until: now + delay,
            secs: delay.as_secs().max(1),
        };
    }
}

struct RouteBucket {
    windows: Vec<RateWindow>,
    hits: VecDeque<Instant>,
    penalty: PenaltyState,
}

impl RouteBucket {
    fn personal() -> Self {
        Self {
            windows: vec![
                RateWindow {
                    limit: BASE_SHORT,
                    seconds: BASE_SHORT_SECS,
                    observed: 0,
                    observed_at: None,
                },
                RateWindow {
                    limit: BASE_LONG,
                    seconds: BASE_LONG_SECS,
                    observed: 0,
                    observed_at: None,
                },
            ],
            hits: VecDeque::new(),
            penalty: PenaltyState::Clear,
        }
    }

    fn apply_limit(&mut self, header: &str) {
        let parsed = parse_rate_pairs(header);
        if parsed.is_empty() {
            return;
        }
        self.windows = parsed
            .into_iter()
            .map(|(count, seconds)| RateWindow {
                limit: headroom(count),
                seconds,
                observed: 0,
                observed_at: None,
            })
            .collect();
    }

    fn apply_count(&mut self, header: &str, now: Instant) {
        for (used, seconds) in parse_rate_pairs(header) {
            if let Some(window) = self
                .windows
                .iter_mut()
                .find(|window| window.seconds == seconds)
            {
                window.observed = used;
                window.observed_at = Some(now);
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn budgets(&self) -> Vec<WindowBudget> {
        self.windows
            .iter()
            .map(|window| WindowBudget {
                limit: window.limit,
                seconds: window.seconds,
                observed: window.observed,
            })
            .collect()
    }

    fn used(&self, window: &RateWindow, now: Instant) -> u32 {
        let span = Duration::from_secs(window.seconds.max(1));
        match window.observed_at {
            Some(at) if now.saturating_duration_since(at) < span => {
                let extra = self
                    .hits
                    .iter()
                    .filter(|hit| **hit > at && now.saturating_duration_since(**hit) < span)
                    .count() as u32;
                window.observed.saturating_add(extra)
            }
            _ => self
                .hits
                .iter()
                .filter(|hit| now.saturating_duration_since(**hit) < span)
                .count() as u32,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn remaining(&self, now: Instant) -> u32 {
        self.windows
            .iter()
            .map(|window| window.limit.saturating_sub(self.used(window, now)))
            .min()
            .unwrap_or(0)
    }

    fn block_duration(&self, now: Instant) -> Option<Duration> {
        if let Some(wait) = self.penalty.remaining(now) {
            return Some(wait);
        }
        let mut wait: Option<Duration> = None;
        for window in &self.windows {
            if self.used(window, now) < window.limit {
                continue;
            }
            let span = Duration::from_secs(window.seconds.max(1));
            let mut soonest = span;
            if let Some(at) = window.observed_at
                && now.saturating_duration_since(at) < span
                && window.observed > 0
            {
                soonest = soonest.min(span.saturating_sub(now.saturating_duration_since(at)));
            }
            if let Some(oldest) = self
                .hits
                .iter()
                .find(|hit| now.saturating_duration_since(**hit) < span)
            {
                soonest = soonest.min(span.saturating_sub(now.saturating_duration_since(*oldest)));
            }
            let slot = soonest.max(Duration::from_millis(20));
            wait = Some(match wait {
                Some(current) => current.max(slot),
                None => slot,
            });
        }
        wait
    }

    fn prune(&mut self, now: Instant) {
        let horizon = self
            .windows
            .iter()
            .map(|window| Duration::from_secs(window.seconds.max(1)))
            .max()
            .unwrap_or(Duration::from_secs(BASE_LONG_SECS));
        while self
            .hits
            .front()
            .is_some_and(|hit| now.saturating_duration_since(*hit) >= horizon)
        {
            self.hits.pop_front();
        }
    }

    fn assign_penalty(&mut self, delay: Duration, now: Instant) {
        self.penalty.assign(delay, now);
        self.hits.clear();
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn active_penalty_secs(&self, now: Instant) -> u64 {
        self.penalty.active_secs(now)
    }
}

/// Per-host app limit plus per-method limit.
///
/// App headers (`X-App-Rate-Limit` / `X-App-Rate-Limit-Count`) are stored on the
/// routing host. Method headers are stored on `(host, method)`. A `Retry-After`
/// penalty blocks every method on that host and leaves other regions alone.
#[derive(Default)]
pub struct RouteLimiter {
    apps: HashMap<String, RouteBucket>,
    methods: HashMap<(String, String), RouteBucket>,
}

impl RouteLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn observe_app_limit(&mut self, host: &str, header: &str) {
        self.app_bucket(host).apply_limit(header);
    }

    pub fn observe_method_limit(&mut self, host: &str, method: &str, header: &str) {
        self.method_bucket(host, method).apply_limit(header);
    }

    pub fn observe_app_count(&mut self, host: &str, header: &str) {
        let now = Instant::now();
        self.app_bucket(host).apply_count(header, now);
    }

    pub fn observe_method_count(&mut self, host: &str, method: &str, header: &str) {
        let now = Instant::now();
        self.method_bucket(host, method).apply_count(header, now);
    }

    pub fn note_penalty(&mut self, host: &str, method: &str, delay: Duration) {
        let now = Instant::now();
        self.app_bucket(host).assign_penalty(delay, now);
        self.method_bucket(host, method).assign_penalty(delay, now);
    }

    pub async fn penalize(&mut self, host: &str, method: &str, delay: Duration) {
        self.note_penalty(host, method, delay);
        tokio::time::sleep(delay.max(Duration::from_secs(1))).await;
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn budgets(&self, host: &str, method: &str) -> RouteBudgets {
        let now = Instant::now();
        let app = self
            .apps
            .get(host)
            .map(RouteBucket::budgets)
            .unwrap_or_else(|| RouteBucket::personal().budgets());
        let method_budget = self
            .methods
            .get(&(host.to_string(), method.to_string()))
            .map(RouteBucket::budgets)
            .unwrap_or_else(|| RouteBucket::personal().budgets());
        let app_penalty = self
            .apps
            .get(host)
            .map(|bucket| bucket.active_penalty_secs(now))
            .unwrap_or(0);
        let method_penalty = self
            .methods
            .get(&(host.to_string(), method.to_string()))
            .map(|bucket| bucket.active_penalty_secs(now))
            .unwrap_or(0);
        RouteBudgets {
            app,
            method: method_budget,
            penalty_secs: app_penalty.max(method_penalty),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn app_remaining(&self, host: &str) -> u32 {
        let now = Instant::now();
        self.apps
            .get(host)
            .map(|bucket| bucket.remaining(now))
            .unwrap_or(BASE_SHORT)
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn method_remaining(&self, host: &str, method: &str) -> u32 {
        let now = Instant::now();
        self.methods
            .get(&(host.to_string(), method.to_string()))
            .map(|bucket| bucket.remaining(now))
            .unwrap_or(BASE_SHORT)
    }

    pub async fn acquire(&mut self, host: &str, method: &str) {
        loop {
            let now = Instant::now();
            self.prepare(host, method);
            if let Some(bucket) = self.apps.get_mut(host) {
                bucket.prune(now);
            }
            let key = (host.to_string(), method.to_string());
            if let Some(bucket) = self.methods.get_mut(&key) {
                bucket.prune(now);
            }
            let app_block = self
                .apps
                .get(host)
                .and_then(|bucket| bucket.block_duration(now));
            let method_block = self
                .methods
                .get(&key)
                .and_then(|bucket| bucket.block_duration(now));
            if app_block.is_none() && method_block.is_none() {
                let stamped = Instant::now();
                if let Some(bucket) = self.apps.get_mut(host) {
                    bucket.hits.push_back(stamped);
                }
                if let Some(bucket) = self.methods.get_mut(&key) {
                    bucket.hits.push_back(stamped);
                }
                return;
            }
            let wait = app_block
                .unwrap_or_default()
                .max(method_block.unwrap_or_default())
                .max(Duration::from_millis(20));
            tokio::time::sleep(wait).await;
        }
    }

    fn prepare(&mut self, host: &str, method: &str) {
        self.apps
            .entry(host.to_string())
            .or_insert_with(RouteBucket::personal);
        self.methods
            .entry((host.to_string(), method.to_string()))
            .or_insert_with(RouteBucket::personal);
    }

    fn app_bucket(&mut self, host: &str) -> &mut RouteBucket {
        self.apps
            .entry(host.to_string())
            .or_insert_with(RouteBucket::personal)
    }

    fn method_bucket(&mut self, host: &str, method: &str) -> &mut RouteBucket {
        self.methods
            .entry((host.to_string(), method.to_string()))
            .or_insert_with(RouteBucket::personal)
    }
}

pub fn route_from_url(url: &str) -> (String, String) {
    let without_scheme = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let (host_port, path) = without_scheme
        .split_once('/')
        .unwrap_or((without_scheme, ""));
    let host = host_port
        .split('.')
        .next()
        .unwrap_or(host_port)
        .to_ascii_lowercase();
    let method = if path.contains("/timeline") {
        "timeline"
    } else if path.contains("/match/") {
        "match"
    } else if path.contains("/league/") {
        "league"
    } else if path.contains("/summoner/") {
        "summoner"
    } else {
        "other"
    };
    (host, method.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_key_header_stays_under_the_published_cap() {
        let mut limiter = AppLimiter::baseline();
        assert_eq!(limiter.budgets(), (18, 1, 95, 120));
        limiter.observe_limit("20:1,100:120");
        assert_eq!(limiter.budgets(), (18, 1, 90, 120));
    }

    #[test]
    fn production_header_raises_the_pace() {
        let mut limiter = AppLimiter::baseline();
        limiter.observe_limit("500:10,30000:600");
        let (short, short_secs, long, long_secs) = limiter.budgets();
        assert_eq!((short, short_secs), (450, 10));
        assert_eq!((long, long_secs), (27000, 600));
        assert!(short as u64 / short_secs > 18);
    }

    #[test]
    fn retry_after_defaults_when_the_header_is_not_a_number() {
        assert_eq!(retry_after(None), Duration::from_secs(1));
        assert_eq!(retry_after(Some("12")), Duration::from_secs(12));
        assert_eq!(
            retry_after(Some("Wed, 21 Oct 2015")),
            Duration::from_secs(1)
        );
    }

    #[test]
    fn route_limiter_budgets_hosts_and_methods_separately() {
        let mut limiter = RouteLimiter::new();
        let fresh = limiter.budgets("europe", "timeline");
        assert_eq!(
            fresh.app[0],
            WindowBudget {
                limit: 18,
                seconds: 1,
                observed: 0
            }
        );
        assert_eq!(
            fresh.method[1],
            WindowBudget {
                limit: 95,
                seconds: 120,
                observed: 0
            }
        );

        limiter.observe_app_limit("euw1", "20:1,100:120");
        limiter.observe_method_limit("euw1", "match", "100:10");
        limiter.observe_method_limit("euw1", "timeline", "10:10");
        limiter.observe_app_limit("na1", "500:10,30000:600");
        limiter.observe_app_count("euw1", "19:1,10:120");
        limiter.note_penalty("euw1", "match", Duration::from_secs(8));

        let euw_match = limiter.budgets("euw1", "match");
        let euw_timeline = limiter.budgets("euw1", "timeline");
        let na_match = limiter.budgets("na1", "match");
        assert_eq!(
            euw_match.app,
            vec![
                WindowBudget {
                    limit: 18,
                    seconds: 1,
                    observed: 19
                },
                WindowBudget {
                    limit: 90,
                    seconds: 120,
                    observed: 10
                },
            ]
        );
        assert_eq!(euw_timeline.app, euw_match.app);
        assert_eq!(
            euw_match.method,
            vec![WindowBudget {
                limit: 90,
                seconds: 10,
                observed: 0
            }]
        );
        assert_eq!(
            euw_timeline.method,
            vec![WindowBudget {
                limit: 9,
                seconds: 10,
                observed: 0
            }]
        );
        assert_eq!(
            na_match.app[0],
            WindowBudget {
                limit: 450,
                seconds: 10,
                observed: 0
            }
        );
        assert_eq!(na_match.app[1].limit, 27_000);
        assert_eq!(euw_match.penalty_secs, 8);
        assert_eq!(euw_timeline.penalty_secs, 8);
        assert_eq!(na_match.penalty_secs, 0);
        assert_eq!(limiter.app_remaining("euw1"), 0);
        assert!(limiter.method_remaining("euw1", "timeline") > 0);
        assert!(limiter.app_remaining("na1") > 0);
    }

    #[test]
    fn route_from_url_splits_platform_and_regional_methods() {
        assert_eq!(
            route_from_url(
                "https://euw1.api.riotgames.com/lol/league/v4/entries/RANKED_SOLO_5x5/DIAMOND/I"
            ),
            ("euw1".into(), "league".into())
        );
        assert_eq!(
            route_from_url("https://europe.api.riotgames.com/lol/match/v5/matches/EUW1_1"),
            ("europe".into(), "match".into())
        );
        assert_eq!(
            route_from_url("https://europe.api.riotgames.com/lol/match/v5/matches/EUW1_1/timeline"),
            ("europe".into(), "timeline".into())
        );
    }

    #[test]
    fn penalty_state_activates_for_at_least_one_second_then_expires() {
        let now = Instant::now();
        let mut penalty = PenaltyState::Clear;
        assert_eq!(penalty.remaining(now), None);
        assert_eq!(penalty.active_secs(now), 0);

        penalty.assign(Duration::from_millis(500), now);
        assert_eq!(penalty.remaining(now), Some(Duration::from_secs(1)));
        assert_eq!(penalty.active_secs(now), 1);
        let one = now + Duration::from_secs(1);
        assert_eq!(penalty.remaining(one), None);
        assert_eq!(penalty.active_secs(one), 0);

        penalty.assign(Duration::from_secs(8), now);
        assert_eq!(penalty.remaining(now), Some(Duration::from_secs(8)));
        assert_eq!(penalty.active_secs(now), 8);
        assert_eq!(
            penalty.remaining(now + Duration::from_secs(7)),
            Some(Duration::from_secs(1))
        );
        assert_eq!(penalty.active_secs(now + Duration::from_secs(8)), 0);
        assert_eq!(penalty.remaining(now + Duration::from_secs(8)), None);
    }
}
