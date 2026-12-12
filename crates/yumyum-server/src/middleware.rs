//! Per-IP token bucket, optional client token, and the admin guard.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, header};
use dashmap::DashMap;

#[derive(Debug)]
struct Bucket {
    tokens: f64,
    last: Instant,
}

#[derive(Debug, Default)]
pub struct IpLimiter {
    buckets: DashMap<String, Bucket>,
}

impl IpLimiter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn allow(&self, ip: &str, rps: f64, burst: f64) -> bool {
        let capacity = if burst.is_finite() {
            burst.max(0.0)
        } else {
            0.0
        };
        let mut entry = self
            .buckets
            .entry(ip.to_string())
            .or_insert_with(|| Bucket {
                tokens: capacity,
                last: Instant::now(),
            });
        let bucket = entry.value_mut();
        let now = Instant::now();
        let elapsed = now.duration_since(bucket.last).as_secs_f64();
        bucket.last = now;
        let refill = if rps.is_finite() && rps > 0.0 {
            elapsed * rps
        } else {
            0.0
        };
        bucket.tokens = (bucket.tokens + refill).min(capacity);
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    pub fn evict_idle(&self, max_idle: Duration) {
        self.buckets
            .retain(|_, bucket| bucket.last.elapsed() < max_idle);
    }

    #[cfg(test)]
    pub fn age_for_test(&self, ip: &str, by: Duration) {
        if let Some(mut bucket) = self.buckets.get_mut(ip)
            && let Some(last) = bucket.last.checked_sub(by)
        {
            bucket.last = last;
        }
    }

    #[cfg(test)]
    pub fn len_for_test(&self) -> usize {
        self.buckets.len()
    }
}

pub fn client_ip(request: &Request<Body>) -> String {
    if let Some(value) = request
        .headers()
        .get("x-forwarded-for")
        .and_then(|value| value.to_str().ok())
    {
        let first = value.split(',').next().unwrap_or(value).trim();
        if !first.is_empty() {
            return first.to_string();
        }
    }
    if let Some(ConnectInfo(addr)) = request.extensions().get::<ConnectInfo<SocketAddr>>() {
        return addr.ip().to_string();
    }
    "peer".to_string()
}

pub fn exempt_path(path: &str) -> bool {
    matches!(path, "/healthz" | "/readyz" | "/metrics")
}

pub fn presented_token(headers: &HeaderMap) -> Option<String> {
    if let Some(value) = headers
        .get("x-api-token")
        .and_then(|value| value.to_str().ok())
    {
        let token = value.trim();
        if !token.is_empty() {
            return Some(token.to_string());
        }
    }
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let token = value
        .trim()
        .strip_prefix("Bearer ")
        .or_else(|| value.trim().strip_prefix("bearer "))?;
    let token = token.trim();
    if token.is_empty() {
        None
    } else {
        Some(token.to_string())
    }
}

pub fn tokens_match(provided: &str, expected: &str) -> bool {
    let provided = provided.as_bytes();
    let expected = expected.as_bytes();
    if provided.len() != expected.len() {
        return false;
    }
    let mut diff = 0u8;
    for (left, right) in provided.iter().zip(expected.iter()) {
        diff |= left ^ right;
    }
    diff == 0
}

pub fn admin_authorized(headers: &HeaderMap, expected: &str) -> bool {
    if let Some(value) = headers
        .get("x-admin-token")
        .and_then(|value| value.to_str().ok())
        && tokens_match(value.trim(), expected)
    {
        return true;
    }
    presented_token(headers).is_some_and(|token| tokens_match(&token, expected))
}

pub fn configured_token(token: &Option<String>) -> Option<&str> {
    token
        .as_deref()
        .map(str::trim)
        .filter(|token| !token.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn burst_then_idle_eviction_bounds_the_map() {
        let limiter = IpLimiter::new();
        assert!(limiter.allow("10.0.0.1", 0.0, 2.0));
        assert!(limiter.allow("10.0.0.1", 0.0, 2.0));
        assert!(!limiter.allow("10.0.0.1", 0.0, 2.0));
        assert!(limiter.allow("10.0.0.2", 0.0, 1.0));
        assert_eq!(limiter.len_for_test(), 2);
        limiter.age_for_test("10.0.0.1", Duration::from_secs(120));
        limiter.evict_idle(Duration::from_secs(60));
        assert_eq!(limiter.len_for_test(), 1);
        assert!(limiter.allow("10.0.0.1", 0.0, 1.0));
    }

    #[test]
    fn bearer_and_admin_headers_are_constant_time_compared() {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, "Bearer secret".parse().unwrap());
        assert!(admin_authorized(&headers, "secret"));
        assert!(!admin_authorized(&headers, "nope"));
        headers.insert("x-admin-token", "other".parse().unwrap());
        assert!(admin_authorized(&headers, "other"));
        assert!(!tokens_match("secret", "secretx"));
    }
}
