//! Atomic persistent JSON cache per source with legacy `calendar_ig.json` migration.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use suite_platform::atomic_write_text;

use crate::core::models::{CalendarEvent, CalendarSource, ImpactLevel};
use crate::core::timezones::{format_utc_python_iso, try_parse_utc};

const CACHE_VERSION: u32 = 1;

#[derive(Debug, Clone)]
pub struct CacheSnapshot {
    pub events: Vec<CalendarEvent>,
    pub refreshed_at: String,
}

fn default_impact() -> String {
    "LOW".to_string()
}

#[derive(Debug, Serialize, Deserialize)]
struct CachedEventDto {
    #[serde(default)]
    time: String,
    #[serde(default)]
    country: String,
    #[serde(default = "default_impact")]
    impact: String,
    #[serde(default)]
    event_name: String,
    #[serde(default)]
    actual: String,
    #[serde(default)]
    forecast: String,
    #[serde(default)]
    previous: String,
    #[serde(default)]
    date: String,
    #[serde(default)]
    utc_dt: String,
    #[serde(default)]
    deviation: String,
    #[serde(default)]
    source: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct CachePayloadDto {
    version: u32,
    source: String,
    refreshed_at: String,
    events: Vec<CachedEventDto>,
}

#[derive(Debug, Serialize)]
struct CachedEventSaveRef<'a> {
    time: &'a str,
    country: &'a str,
    impact: &'a str,
    event_name: &'a str,
    actual: &'a str,
    forecast: &'a str,
    previous: &'a str,
    date: &'a str,
    utc_dt: &'a str,
    deviation: &'a str,
    source: &'a str,
}

#[derive(Debug, Serialize)]
struct CachePayloadSaveRef<'a> {
    version: u32,
    source: &'a str,
    refreshed_at: &'a str,
    events: Vec<CachedEventSaveRef<'a>>,
}

#[derive(Debug, Clone)]
pub struct CalendarCache {
    data_dir: PathBuf,
    save_state: Arc<Mutex<HashMap<CalendarSource, u64>>>,
}

impl CalendarCache {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            save_state: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn path(&self, source: CalendarSource) -> PathBuf {
        self.data_dir
            .join(format!("calendar_{}.json", source.as_str()))
    }

    fn legacy_path(&self, source: CalendarSource) -> Option<PathBuf> {
        match source {
            CalendarSource::ForexFactory => Some(self.data_dir.join("calendar_ig.json")),
            CalendarSource::FxStreet => None,
        }
    }

    pub fn load(&self, source: CalendarSource) -> Option<CacheSnapshot> {
        let mut path = self.path(source);
        if !path.exists() {
            path = self.legacy_path(source)?;
            if !path.exists() {
                return None;
            }
        }
        let text = fs::read_to_string(&path).ok()?;
        let payload: CachePayloadDto = serde_json::from_str(&text).ok()?;
        if payload.version != CACHE_VERSION {
            return None;
        }
        if CalendarSource::from_key_with_legacy(&payload.source) != Some(source) {
            return None;
        }
        if payload.events.is_empty() {
            return None;
        }
        let refreshed_ts = try_parse_utc(&payload.refreshed_at)?;
        let refreshed_at = format_utc_python_iso(refreshed_ts);

        let mut events = Vec::with_capacity(payload.events.len());
        for dto in payload.events {
            let ev_src = if dto.source.is_empty() {
                source
            } else {
                CalendarSource::from_key_with_legacy(&dto.source)?
            };
            if ev_src != source {
                return None;
            }
            let event_name = dto.event_name.trim().to_string();
            if event_name.is_empty() {
                return None;
            }
            if !dto.utc_dt.is_empty() && try_parse_utc(&dto.utc_dt).is_none() {
                return None;
            }
            let impact = ImpactLevel::from_str_strict(&dto.impact)?;
            events.push(CalendarEvent {
                time: dto.time,
                country: dto.country,
                impact,
                event_name,
                actual: dto.actual,
                forecast: dto.forecast,
                previous: dto.previous,
                date: dto.date,
                utc_dt: dto.utc_dt,
                deviation: dto.deviation,
                source: ev_src,
            });
        }

        Some(CacheSnapshot {
            events,
            refreshed_at,
        })
    }

    pub fn save(
        &self,
        source: CalendarSource,
        events: &[CalendarEvent],
        refreshed_at: &str,
    ) -> Result<(), String> {
        self.save_inner(source, events, refreshed_at, None)
    }

    /// Persist cache serialized under `save_state`, skipping stale writes whose `seq`
    /// is older than the last write committed for `source`.
    pub fn save_sequenced(
        &self,
        source: CalendarSource,
        events: &[CalendarEvent],
        refreshed_at: &str,
        seq: u64,
    ) -> Result<(), String> {
        self.save_inner(source, events, refreshed_at, Some(seq))
    }

    fn save_inner(
        &self,
        source: CalendarSource,
        events: &[CalendarEvent],
        refreshed_at: &str,
        seq: Option<u64>,
    ) -> Result<(), String> {
        if events.is_empty() {
            return Err("lista eventi vuota".to_string());
        }
        let ts = try_parse_utc(refreshed_at)
            .ok_or_else(|| "timestamp refresh cache non valido".to_string())?;
        let normalized_ts = format_utc_python_iso(ts);

        let payload = CachePayloadSaveRef {
            version: CACHE_VERSION,
            source: source.as_str(),
            refreshed_at: &normalized_ts,
            events: events
                .iter()
                .map(|e| CachedEventSaveRef {
                    time: &e.time,
                    country: &e.country,
                    impact: e.impact.as_str(),
                    event_name: &e.event_name,
                    actual: &e.actual,
                    forecast: &e.forecast,
                    previous: &e.previous,
                    date: &e.date,
                    utc_dt: &e.utc_dt,
                    deviation: &e.deviation,
                    source: e.source.as_str(),
                })
                .collect(),
        };

        let json = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
        let mut guard = self.save_state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = seq {
            let latest = guard.entry(source).or_insert(0);
            if s < *latest {
                return Ok(());
            }
            *latest = s;
        }
        atomic_write_text(&self.path(source), &json).map_err(|e| e.to_string())?;

        if let Some(legacy) = self.legacy_path(source) {
            let _ = fs::remove_file(legacy);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_roundtrips_and_serializes_concurrent_writes() {
        let dir = std::env::temp_dir().join(format!(
            "fc_cache_test_{}_{}",
            std::process::id(),
            jiff::Timestamp::now().as_nanosecond()
        ));
        fs::create_dir_all(&dir).unwrap();
        let cache = CalendarCache::new(dir.clone());
        let events = vec![CalendarEvent {
            time: "14:30".to_string(),
            country: "USD".to_string(),
            impact: ImpactLevel::High,
            event_name: "CPI y/y".to_string(),
            actual: "3.1%".to_string(),
            forecast: "3.0%".to_string(),
            previous: "3.2%".to_string(),
            date: "2026-04-01".to_string(),
            utc_dt: "2026-04-01T12:30:00+00:00".to_string(),
            deviation: "+0.1".to_string(),
            source: CalendarSource::FxStreet,
        }];

        let mut handles = Vec::new();
        for i in 0..4 {
            let c = cache.clone();
            let ev = events.clone();
            handles.push(std::thread::spawn(move || {
                let ts = format!("2026-04-01T12:00:0{i}+00:00");
                c.save(CalendarSource::FxStreet, &ev, &ts).unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        let loaded = cache
            .load(CalendarSource::FxStreet)
            .expect("cache should load cleanly");
        assert_eq!(loaded.events.len(), 1);
        assert_eq!(loaded.events[0].event_name, "CPI y/y");
        assert_eq!(loaded.events[0].impact, ImpactLevel::High);

        // Stale sequenced write must not overwrite a newer committed sequence.
        cache
            .save_sequenced(
                CalendarSource::FxStreet,
                &events,
                "2026-04-01T12:10:00+00:00",
                10,
            )
            .unwrap();
        cache
            .save_sequenced(
                CalendarSource::FxStreet,
                &events,
                "2026-04-01T12:05:00+00:00",
                5,
            )
            .unwrap();
        let after_stale = cache.load(CalendarSource::FxStreet).unwrap();
        assert_eq!(after_stale.refreshed_at, "2026-04-01T12:10:00+00:00");

        let _ = fs::remove_dir_all(&dir);
    }
}
