use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn now_epoch_secs() -> i64 {
    (now_ms() / 1000) as i64
}

pub fn json_u32(v: Option<&Value>) -> u32 {
    let Some(v) = v else {
        return 0;
    };
    match v {
        Value::Number(n) => {
            if let Some(u) = n.as_u64() {
                u.min(u64::from(u32::MAX)) as u32
            } else if let Some(i) = n.as_i64() {
                i.max(0) as u32
            } else {
                n.as_f64().unwrap_or(0.0).max(0.0) as u32
            }
        }
        Value::String(s) => s
            .parse::<f64>()
            .ok()
            .map(|n| n.max(0.0) as u32)
            .unwrap_or(0),
        Value::Bool(true) => 1,
        _ => 0,
    }
}

pub fn json_i64(v: Option<&Value>) -> i64 {
    let Some(v) = v else {
        return 0;
    };
    match v {
        Value::Number(n) => n
            .as_i64()
            .unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
        Value::String(s) => s.parse().unwrap_or(0),
        _ => 0,
    }
}

pub fn json_i32(v: Option<&Value>) -> i32 {
    let Some(v) = v else {
        return 0;
    };
    match v {
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
            } else {
                n.as_f64().unwrap_or(0.0) as i32
            }
        }
        Value::String(s) => s.parse::<f64>().ok().unwrap_or(0.0) as i32,
        _ => 0,
    }
}

pub fn json_f64(v: Option<&Value>) -> f64 {
    let Some(v) = v else {
        return 0.0;
    };
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

pub fn json_str<'a>(v: Option<&'a Value>) -> &'a str {
    v.and_then(Value::as_str).unwrap_or("")
}

pub fn json_id(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => {
            if let Some(u) = n.as_u64() {
                u.to_string()
            } else if let Some(i) = n.as_i64() {
                i.to_string()
            } else {
                n.to_string()
            }
        }
        _ => String::new(),
    }
}

/// U.GG sometimes emits epoch seconds and sometimes epoch milliseconds.
pub fn normalize_epoch_ms(raw: i64) -> i64 {
    if raw <= 0 {
        0
    } else if raw < 10_000_000_000 {
        raw.saturating_mul(1000)
    } else {
        raw
    }
}

pub fn normalize_duration_secs(raw: u32) -> u32 {
    if raw > 100_000 { raw / 1000 } else { raw }
}

pub fn warn_unexpected(field: &str, value: &Value) {
    if value.is_null() {
        return;
    }
    tracing::warn!(
        field,
        kind = json_kind(value),
        "optional field had an unexpected type; defaulting"
    );
}

pub fn json_kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "bool",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

pub fn build_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) YumYum.gg/0.1")
        .timeout(std::time::Duration::from_secs(12))
        .connect_timeout(std::time::Duration::from_secs(8))
        .pool_max_idle_per_host(4)
        .build()
        .expect("reqwest client builds with rustls")
}
