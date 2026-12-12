//! Adaptive app-rate limiter driven by Riot's rate-limit headers.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

const BASE_SHORT: u32 = 18;
const BASE_SHORT_SECS: u64 = 1;
const BASE_LONG: u32 = 95;
const BASE_LONG_SECS: u64 = 120;

/// Local request clock. Starts at a personal-key pace and widens when Riot
/// advertises a larger production budget.
#[derive(Debug)]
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
}
