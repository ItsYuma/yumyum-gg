//! Lock-free counters rendered as Prometheus text.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use dashmap::DashMap;

#[derive(Debug)]
pub struct Metrics {
    http: DashMap<(String, u16), AtomicU64>,
    cache: DashMap<String, AtomicU64>,
    riot: DashMap<(String, String), AtomicU64>,
    snapshot_reloads: AtomicU64,
    started: Instant,
}

impl Metrics {
    pub fn new() -> Self {
        Self {
            http: DashMap::new(),
            cache: DashMap::new(),
            riot: DashMap::new(),
            snapshot_reloads: AtomicU64::new(0),
            started: Instant::now(),
        }
    }

    pub fn record_http(&self, route: &str, status: u16) {
        bump_pair(&self.http, (route.to_string(), status));
    }

    pub fn record_cache(&self, result: &str) {
        self.cache
            .entry(result.to_string())
            .or_default()
            .fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_riot(&self, method: &str, result: &str) {
        bump_pair(&self.riot, (method.to_string(), result.to_string()));
    }

    pub fn record_reload(&self) {
        self.snapshot_reloads.fetch_add(1, Ordering::Relaxed);
    }

    pub fn render(&self) -> String {
        let mut out = String::new();
        out.push_str("# HELP yumyum_http_requests_total HTTP responses by route and status.\n");
        out.push_str("# TYPE yumyum_http_requests_total counter\n");
        let mut http: Vec<_> = self
            .http
            .iter()
            .map(|entry| {
                let (route, status) = entry.key();
                (
                    route.clone(),
                    *status,
                    entry.value().load(Ordering::Relaxed),
                )
            })
            .collect();
        http.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
        for (route, status, count) in http {
            out.push_str(&format!(
                "yumyum_http_requests_total{{route=\"{route}\",status=\"{status}\"}} {count}\n"
            ));
        }

        out.push_str("# HELP yumyum_cache_events_total Cache decisions on the hot path.\n");
        out.push_str("# TYPE yumyum_cache_events_total counter\n");
        let mut cache: Vec<_> = self
            .cache
            .iter()
            .map(|entry| (entry.key().clone(), entry.value().load(Ordering::Relaxed)))
            .collect();
        cache.sort();
        for (result, count) in cache {
            out.push_str(&format!(
                "yumyum_cache_events_total{{result=\"{result}\"}} {count}\n"
            ));
        }

        out.push_str("# HELP yumyum_riot_requests_total Upstream Riot requests.\n");
        out.push_str("# TYPE yumyum_riot_requests_total counter\n");
        let mut riot: Vec<_> = self
            .riot
            .iter()
            .map(|entry| {
                let (method, result) = entry.key();
                (
                    method.clone(),
                    result.clone(),
                    entry.value().load(Ordering::Relaxed),
                )
            })
            .collect();
        riot.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
        for (method, result, count) in riot {
            out.push_str(&format!(
                "yumyum_riot_requests_total{{method=\"{method}\",result=\"{result}\"}} {count}\n"
            ));
        }

        out.push_str("# HELP yumyum_snapshot_reloads_total Successful snapshot swaps.\n");
        out.push_str("# TYPE yumyum_snapshot_reloads_total counter\n");
        out.push_str(&format!(
            "yumyum_snapshot_reloads_total {}\n",
            self.snapshot_reloads.load(Ordering::Relaxed)
        ));
        out.push_str("# HELP yumyum_uptime_seconds Process uptime.\n");
        out.push_str("# TYPE yumyum_uptime_seconds gauge\n");
        out.push_str(&format!(
            "yumyum_uptime_seconds {:.3}\n",
            self.started.elapsed().as_secs_f64()
        ));
        out
    }
}

fn bump_pair<K>(map: &DashMap<K, AtomicU64>, key: K)
where
    K: std::hash::Hash + Eq + Clone,
{
    map.entry(key).or_default().fetch_add(1, Ordering::Relaxed);
}

pub fn route_label(path: &str) -> String {
    let mut parts = path.split('/').filter(|part| !part.is_empty());
    match (parts.next(), parts.next(), parts.next()) {
        (Some("healthz"), None, None) => "/healthz".to_string(),
        (Some("readyz"), None, None) => "/readyz".to_string(),
        (Some("metrics"), None, None) => "/metrics".to_string(),
        (Some("v1"), Some("meta"), None) => "/v1/meta".to_string(),
        (Some("v1"), Some("builds"), _) => "/v1/builds/:champion_id".to_string(),
        (Some("v1"), Some("matchups"), _) => "/v1/matchups/:champion_id".to_string(),
        (Some("v1"), Some("draft-matrix"), None) => "/v1/draft-matrix".to_string(),
        (Some("v1"), Some("profiles"), _) => {
            "/v1/profiles/:region/:game_name/:tag_line".to_string()
        }
        (Some("v1"), Some("matches"), _) => "/v1/matches/:region/:match_id".to_string(),
        (Some("v1"), Some("live"), _) => "/v1/live/:region/:game_name/:tag_line".to_string(),
        (Some("v1"), Some("search"), None) => "/v1/search".to_string(),
        (Some("v1"), Some("admin"), _) => "/v1/admin/reload-snapshots".to_string(),
        _ => "other".to_string(),
    }
}
