//! Atomic persistent JSON cache per source with legacy `calendar_ig.json` migration.

use std::fs;
use std::path::PathBuf;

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

#[derive(Debug, Clone)]
pub struct CalendarCache {
    data_dir: PathBuf,
}

impl CalendarCache {
    pub fn new(data_dir: PathBuf) -> Self {
        Self { data_dir }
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
        if events.is_empty() {
            return Err("lista eventi vuota".to_string());
        }
        let ts = try_parse_utc(refreshed_at)
            .ok_or_else(|| "timestamp refresh cache non valido".to_string())?;
        let normalized_ts = format_utc_python_iso(ts);

        let payload = CachePayloadDto {
            version: CACHE_VERSION,
            source: source.as_str().to_string(),
            refreshed_at: normalized_ts,
            events: events
                .iter()
                .map(|e| CachedEventDto {
                    time: e.time.clone(),
                    country: e.country.clone(),
                    impact: e.impact.as_str().to_string(),
                    event_name: e.event_name.clone(),
                    actual: e.actual.clone(),
                    forecast: e.forecast.clone(),
                    previous: e.previous.clone(),
                    date: e.date.clone(),
                    utc_dt: e.utc_dt.clone(),
                    deviation: e.deviation.clone(),
                    source: e.source.as_str().to_string(),
                })
                .collect(),
        };

        let json = serde_json::to_string(&payload).map_err(|e| e.to_string())?;
        atomic_write_text(&self.path(source), &json).map_err(|e| e.to_string())?;

        if let Some(legacy) = self.legacy_path(source) {
            let _ = fs::remove_file(legacy);
        }
        Ok(())
    }
}
