pub mod forexfactory;
pub mod fxstreet;
pub mod http;

use std::path::Path;

use serde_json::Value;
use suite_platform::{atomic_write_text, ensure_dir_0700};

use crate::core::models::CalendarEvent;

/// Observability envelope returned by scrapers (matches `core/scraper_metrics.py`).
#[derive(Debug, Clone)]
pub struct ScrapeOutcome {
    pub events: Vec<CalendarEvent>,
    pub raw_count: usize,
    pub skipped_count: usize,
    pub retries: u32,
}

impl ScrapeOutcome {
    pub fn high_discard_warning(&self, source_name: &str) -> Option<String> {
        if self.raw_count >= 5 && (self.skipped_count * 5) >= self.raw_count {
            let pct = (self.skipped_count as f64 / self.raw_count as f64) * 100.0;
            Some(format!(
                "{source_name}: scartato il {pct:.0}% dei record raw ({}/{}) — possibile cambio schema API",
                self.skipped_count, self.raw_count
            ))
        } else {
            None
        }
    }
}

pub fn clean_string(value: Option<&Value>) -> String {
    let Some(v) = value else {
        return String::new();
    };
    let s = match v {
        Value::Null => return String::new(),
        Value::String(s) => s.trim().to_string(),
        other => other.to_string().trim().to_string(),
    };
    if matches!(s.as_str(), "None" | "null" | "N/A" | "-") {
        String::new()
    } else {
        s
    }
}

pub fn format_value(value: Option<&Value>, unit: Option<&str>) -> String {
    let Some(v) = value else {
        return String::new();
    };
    if v.is_null() {
        return String::new();
    }
    let formatted = if let Some(i) = v.as_i64() {
        i.to_string()
    } else if let Some(u) = v.as_u64() {
        u.to_string()
    } else if let Some(f) = v.as_f64() {
        if f.is_finite() && f.fract() == 0.0 && f.abs() < (i64::MAX as f64) {
            (f as i64).to_string()
        } else {
            f.to_string()
        }
    } else if let Some(s) = v.as_str() {
        s.trim().to_string()
    } else {
        v.to_string()
    };
    if formatted.is_empty() {
        return formatted;
    }
    match unit {
        Some(u) if !u.is_empty() => format!("{formatted}{u}"),
        _ => formatted,
    }
}

pub fn save_debug_json(data_dir: &Path, name: &str, payload: &Value) {
    let debug_dir = data_dir.join("debug");
    if ensure_dir_0700(&debug_dir).is_ok()
        && let Ok(pretty) = serde_json::to_string_pretty(payload)
    {
        let _ = atomic_write_text(&debug_dir.join(format!("{name}.json")), &pretty);
    }
}
