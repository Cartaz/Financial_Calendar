//! Thread-safe, atomically persisted user settings with full legacy `ig_*` migration.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use jiff::civil::Date;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use suite_platform::atomic_write_text;

use crate::core::constants::{
    AUTO_REFRESH_OPTIONS, IMPACT_FILTER_OPTIONS, NOTIFICATION_LEAD_OPTIONS, REGIONS, columns_for,
};
use crate::core::models::ActiveSource;
use crate::core::timezones::validate_timezone;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserSettings {
    pub forexfactory_column_order: Vec<usize>,
    pub fxstreet_column_order: Vec<usize>,
    pub combined_column_order: Vec<usize>,

    pub forexfactory_selected_region: String,
    pub forexfactory_selected_impact: String,
    pub fxstreet_selected_region: String,
    pub fxstreet_selected_impact: String,
    pub combined_selected_region: String,
    pub combined_selected_impact: String,

    pub active_source: String,
    pub timezone_name: String,
    pub selected_date: String,
    pub auto_refresh_minutes: u32,
    pub high_notification_minutes: u32,

    pub forexfactory_sort_key: String,
    pub forexfactory_sort_direction: String,
    pub fxstreet_sort_key: String,
    pub fxstreet_sort_direction: String,
    pub combined_sort_key: String,
    pub combined_sort_direction: String,

    pub window_geometry: String,
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            forexfactory_column_order: (0..columns_for(ActiveSource::ForexFactory).len()).collect(),
            fxstreet_column_order: (0..columns_for(ActiveSource::FxStreet).len()).collect(),
            combined_column_order: (0..columns_for(ActiveSource::Combined).len()).collect(),
            forexfactory_selected_region: "ALL".to_string(),
            forexfactory_selected_impact: "ALL".to_string(),
            fxstreet_selected_region: "ALL".to_string(),
            fxstreet_selected_impact: "ALL".to_string(),
            combined_selected_region: "ALL".to_string(),
            combined_selected_impact: "ALL".to_string(),
            active_source: "forexfactory".to_string(),
            timezone_name: "local".to_string(),
            selected_date: String::new(),
            auto_refresh_minutes: 15,
            high_notification_minutes: 0,
            forexfactory_sort_key: String::new(),
            forexfactory_sort_direction: "asc".to_string(),
            fxstreet_sort_key: String::new(),
            fxstreet_sort_direction: "asc".to_string(),
            combined_sort_key: String::new(),
            combined_sort_direction: "asc".to_string(),
            window_geometry: String::new(),
        }
    }
}

impl UserSettings {
    pub fn validate(&self) -> Result<(), String> {
        validate_column_order(
            &self.forexfactory_column_order,
            columns_for(ActiveSource::ForexFactory).len(),
        )?;
        validate_column_order(
            &self.fxstreet_column_order,
            columns_for(ActiveSource::FxStreet).len(),
        )?;
        validate_column_order(
            &self.combined_column_order,
            columns_for(ActiveSource::Combined).len(),
        )?;
        if ActiveSource::from_key(&self.active_source).is_none() {
            return Err(format!("Sorgente non valida: {}", self.active_source));
        }
        validate_timezone(&self.timezone_name).map_err(|e| e.to_string())?;
        normalize_selected_date(&self.selected_date)?;
        if !AUTO_REFRESH_OPTIONS.contains(&self.auto_refresh_minutes) {
            return Err("unsupported auto refresh interval".to_string());
        }
        if !NOTIFICATION_LEAD_OPTIONS.contains(&self.high_notification_minutes) {
            return Err("unsupported notification lead interval".to_string());
        }
        if self.window_geometry.len() > 16_384 {
            return Err("window geometry payload too large".to_string());
        }
        Ok(())
    }

    pub fn active_source_enum(&self) -> ActiveSource {
        ActiveSource::from_key(&self.active_source).unwrap_or(ActiveSource::ForexFactory)
    }

    pub fn column_order(&self, source: ActiveSource) -> &[usize] {
        match source {
            ActiveSource::ForexFactory => &self.forexfactory_column_order,
            ActiveSource::FxStreet => &self.fxstreet_column_order,
            ActiveSource::Combined => &self.combined_column_order,
        }
    }

    pub fn set_column_order(
        &mut self,
        source: ActiveSource,
        order: Vec<usize>,
    ) -> Result<(), String> {
        let valid = validate_column_order(&order, columns_for(source).len())?;
        match source {
            ActiveSource::ForexFactory => self.forexfactory_column_order = valid,
            ActiveSource::FxStreet => self.fxstreet_column_order = valid,
            ActiveSource::Combined => self.combined_column_order = valid,
        }
        Ok(())
    }

    pub fn selected_region(&self, source: ActiveSource) -> &str {
        match source {
            ActiveSource::ForexFactory => &self.forexfactory_selected_region,
            ActiveSource::FxStreet => &self.fxstreet_selected_region,
            ActiveSource::Combined => &self.combined_selected_region,
        }
    }

    pub fn set_selected_region(&mut self, source: ActiveSource, value: &str) {
        let normalized = normalize_region(value);
        match source {
            ActiveSource::ForexFactory => self.forexfactory_selected_region = normalized,
            ActiveSource::FxStreet => self.fxstreet_selected_region = normalized,
            ActiveSource::Combined => self.combined_selected_region = normalized,
        }
    }

    pub fn selected_impact(&self, source: ActiveSource) -> &str {
        match source {
            ActiveSource::ForexFactory => &self.forexfactory_selected_impact,
            ActiveSource::FxStreet => &self.fxstreet_selected_impact,
            ActiveSource::Combined => &self.combined_selected_impact,
        }
    }

    pub fn set_selected_impact(&mut self, source: ActiveSource, value: &str) {
        let normalized = normalize_impact(value);
        match source {
            ActiveSource::ForexFactory => self.forexfactory_selected_impact = normalized,
            ActiveSource::FxStreet => self.fxstreet_selected_impact = normalized,
            ActiveSource::Combined => self.combined_selected_impact = normalized,
        }
    }

    pub fn sort_key(&self, source: ActiveSource) -> &str {
        match source {
            ActiveSource::ForexFactory => &self.forexfactory_sort_key,
            ActiveSource::FxStreet => &self.fxstreet_sort_key,
            ActiveSource::Combined => &self.combined_sort_key,
        }
    }

    pub fn sort_direction(&self, source: ActiveSource) -> &str {
        match source {
            ActiveSource::ForexFactory => &self.forexfactory_sort_direction,
            ActiveSource::FxStreet => &self.fxstreet_sort_direction,
            ActiveSource::Combined => &self.combined_sort_direction,
        }
    }

    pub fn set_sort(&mut self, source: ActiveSource, key: String, direction: String) {
        let key = normalize_sort_key(source, &key);
        let dir = normalize_sort_direction(&direction);
        match source {
            ActiveSource::ForexFactory => {
                self.forexfactory_sort_key = key;
                self.forexfactory_sort_direction = dir;
            }
            ActiveSource::FxStreet => {
                self.fxstreet_sort_key = key;
                self.fxstreet_sort_direction = dir;
            }
            ActiveSource::Combined => {
                self.combined_sort_key = key;
                self.combined_sort_direction = dir;
            }
        }
    }
}

pub fn validate_column_order(order: &[usize], count: usize) -> Result<Vec<usize>, String> {
    if order.len() != count {
        return Err("column order must be a complete permutation".to_string());
    }
    let mut seen = HashSet::with_capacity(count);
    for &idx in order {
        if idx >= count || !seen.insert(idx) {
            return Err("column order must be a complete permutation".to_string());
        }
    }
    Ok(order.to_vec())
}

pub fn normalize_selected_date(value: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let bytes = trimmed.as_bytes();
    let is_yyyy_mm_dd = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 4 || i == 7 || b.is_ascii_digit());
    if !is_yyyy_mm_dd {
        return Err("selected date must be YYYY-MM-DD".to_string());
    }
    let parsed: Date = trimmed
        .parse()
        .map_err(|_| "selected date must be YYYY-MM-DD".to_string())?;
    if !(1..=9999).contains(&parsed.year()) {
        return Err("selected date must be YYYY-MM-DD".to_string());
    }
    Ok(parsed.to_string())
}

fn normalize_region(value: &str) -> String {
    if REGIONS.contains(&value) {
        value.to_string()
    } else {
        "ALL".to_string()
    }
}

fn normalize_impact(value: &str) -> String {
    if IMPACT_FILTER_OPTIONS.contains(&value) {
        value.to_string()
    } else {
        "ALL".to_string()
    }
}

fn normalize_sort_key(source: ActiveSource, value: &str) -> String {
    if value.is_empty() || columns_for(source).contains(&value) {
        value.to_string()
    } else {
        String::new()
    }
}

fn normalize_sort_direction(value: &str) -> String {
    if value == "desc" {
        "desc".to_string()
    } else {
        "asc".to_string()
    }
}

fn json_u32_in(v: &Value, allowed: &[u32]) -> Option<u32> {
    if v.is_boolean() {
        return None;
    }
    let n = if let Some(u) = v.as_u64() {
        u32::try_from(u).ok()?
    } else if let Some(f) = v.as_f64() {
        if f.fract() == 0.0 && f >= 0.0 && f <= u32::MAX as f64 {
            f as u32
        } else {
            return None;
        }
    } else {
        let s = v.as_str()?;
        s.trim().parse::<u32>().ok()?
    };
    allowed.contains(&n).then_some(n)
}

fn json_col_order(v: &Value, count: usize) -> Option<Vec<usize>> {
    let arr = v.as_array()?;
    if arr.len() != count {
        return None;
    }
    let mut out = Vec::with_capacity(count);
    for item in arr {
        if item.is_boolean() {
            return None;
        }
        let n = item.as_u64()?;
        out.push(usize::try_from(n).ok()?);
    }
    validate_column_order(&out, count).ok()
}

fn json_to_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn migrate_legacy_keys(raw: &Map<String, Value>) -> Map<String, Value> {
    let mut migrated = raw.clone();
    for (k, v) in raw {
        if let Some(suffix) = k.strip_prefix("ig_") {
            let new_key = format!("forexfactory_{suffix}");
            migrated.entry(new_key).or_insert_with(|| v.clone());
        }
    }
    if migrated.get("active_source").and_then(|v| v.as_str()) == Some("ig") {
        migrated.insert(
            "active_source".to_string(),
            Value::String("forexfactory".to_string()),
        );
    }
    migrated
}

#[derive(Debug, Clone)]
pub struct SettingsStore {
    path: PathBuf,
    save_state: Arc<Mutex<u64>>,
    pub data: UserSettings,
}

impl SettingsStore {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            save_state: Arc::new(Mutex::new(0)),
            data: UserSettings::default(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn save_state(&self) -> Arc<Mutex<u64>> {
        Arc::clone(&self.save_state)
    }

    pub fn load(&mut self) {
        if !self.path.exists() {
            self.data = UserSettings::default();
            return;
        }
        let Ok(content) = fs::read_to_string(&self.path) else {
            self.data = UserSettings::default();
            return;
        };
        let Ok(Value::Object(raw_obj)) = serde_json::from_str::<Value>(&content) else {
            self.data = UserSettings::default();
            return;
        };

        let raw = migrate_legacy_keys(&raw_obj);
        let mut s = UserSettings::default();

        if let Some(v) = raw.get("forexfactory_column_order")
            && let Some(ord) = json_col_order(v, columns_for(ActiveSource::ForexFactory).len())
        {
            s.forexfactory_column_order = ord;
        }
        if let Some(v) = raw.get("fxstreet_column_order")
            && let Some(ord) = json_col_order(v, columns_for(ActiveSource::FxStreet).len())
        {
            s.fxstreet_column_order = ord;
        }
        if let Some(v) = raw.get("combined_column_order")
            && let Some(ord) = json_col_order(v, columns_for(ActiveSource::Combined).len())
        {
            s.combined_column_order = ord;
        }

        if let Some(v) = raw.get("forexfactory_selected_region") {
            s.forexfactory_selected_region = normalize_region(&json_to_str(v));
        }
        if let Some(v) = raw.get("fxstreet_selected_region") {
            s.fxstreet_selected_region = normalize_region(&json_to_str(v));
        }
        if let Some(v) = raw.get("combined_selected_region") {
            s.combined_selected_region = normalize_region(&json_to_str(v));
        }
        if let Some(v) = raw.get("forexfactory_selected_impact") {
            s.forexfactory_selected_impact = normalize_impact(&json_to_str(v));
        }
        if let Some(v) = raw.get("fxstreet_selected_impact") {
            s.fxstreet_selected_impact = normalize_impact(&json_to_str(v));
        }
        if let Some(v) = raw.get("combined_selected_impact") {
            s.combined_selected_impact = normalize_impact(&json_to_str(v));
        }

        // Legacy flat region/impact fallback
        if let Some(v) = raw.get("selected_region") {
            let reg = normalize_region(&json_to_str(v));
            if !raw.contains_key("forexfactory_selected_region") {
                s.forexfactory_selected_region = reg.clone();
            }
            if !raw.contains_key("fxstreet_selected_region") {
                s.fxstreet_selected_region = reg;
            }
        }
        if let Some(v) = raw.get("selected_impact") {
            let imp = normalize_impact(&json_to_str(v));
            if !raw.contains_key("forexfactory_selected_impact") {
                s.forexfactory_selected_impact = imp.clone();
            }
            if !raw.contains_key("fxstreet_selected_impact") {
                s.fxstreet_selected_impact = imp;
            }
        }

        if let Some(v) = raw.get("active_source") {
            let txt = json_to_str(v);
            if let Some(src) = ActiveSource::from_key(&txt) {
                s.active_source = src.as_str().to_string();
            }
        }
        if let Some(v) = raw.get("timezone_name")
            && let Ok(tz) = validate_timezone(&json_to_str(v))
        {
            s.timezone_name = tz;
        }
        if let Some(v) = raw.get("selected_date")
            && let Ok(d) = normalize_selected_date(&json_to_str(v))
        {
            s.selected_date = d;
        }
        if let Some(v) = raw.get("auto_refresh_minutes")
            && let Some(m) = json_u32_in(v, AUTO_REFRESH_OPTIONS)
        {
            s.auto_refresh_minutes = m;
        }
        if let Some(v) = raw.get("high_notification_minutes")
            && let Some(m) = json_u32_in(v, NOTIFICATION_LEAD_OPTIONS)
        {
            s.high_notification_minutes = m;
        }

        if let Some(v) = raw.get("forexfactory_sort_key") {
            s.forexfactory_sort_key =
                normalize_sort_key(ActiveSource::ForexFactory, &json_to_str(v));
        }
        if let Some(v) = raw.get("forexfactory_sort_direction") {
            s.forexfactory_sort_direction = normalize_sort_direction(&json_to_str(v));
        }
        if let Some(v) = raw.get("fxstreet_sort_key") {
            s.fxstreet_sort_key = normalize_sort_key(ActiveSource::FxStreet, &json_to_str(v));
        }
        if let Some(v) = raw.get("fxstreet_sort_direction") {
            s.fxstreet_sort_direction = normalize_sort_direction(&json_to_str(v));
        }
        if let Some(v) = raw.get("combined_sort_key") {
            s.combined_sort_key = normalize_sort_key(ActiveSource::Combined, &json_to_str(v));
        }
        if let Some(v) = raw.get("combined_sort_direction") {
            s.combined_sort_direction = normalize_sort_direction(&json_to_str(v));
        }
        if let Some(v) = raw.get("window_geometry") {
            let txt = json_to_str(v);
            if txt.len() <= 16_384 {
                s.window_geometry = txt;
            }
        }

        self.data = s;
    }

    pub fn serialize(&self) -> Result<String, String> {
        serde_json::to_string_pretty(&self.data)
            .map_err(|e| format!("serializzazione impostazioni fallita: {e}"))
    }

    pub fn write_serialized_locked(
        path: &Path,
        state: &Mutex<u64>,
        json: &str,
        seq: Option<u64>,
    ) -> Result<(), String> {
        let mut latest = state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = seq {
            if s < *latest {
                return Ok(());
            }
            *latest = s;
        }
        atomic_write_text(path, json).map_err(|e| format!("Impossibile salvare la modifica: {e}"))
    }

    pub fn save(&self) -> Result<(), String> {
        let json = self.serialize()?;
        Self::write_serialized_locked(&self.path, &self.save_state, &json, None)
    }

    pub fn save_sequenced(&self, seq: u64) -> Result<(), String> {
        let json = self.serialize()?;
        Self::write_serialized_locked(&self.path, &self.save_state, &json, Some(seq))
    }

    /// Validate and apply a mutation in memory atomically; rolls back on error.
    /// Returns `Ok(Some(json))` when settings changed and need persistence, or `Ok(None)` if unchanged.
    pub fn update_in_memory(
        &mut self,
        f: impl FnOnce(&mut UserSettings) -> Result<(), String>,
    ) -> Result<Option<String>, String> {
        let previous = self.data.clone();
        if let Err(err) = f(&mut self.data) {
            self.data = previous;
            return Err(err);
        }
        if let Err(err) = self.data.validate() {
            self.data = previous;
            return Err(err);
        }
        if self.data == previous {
            return Ok(None);
        }
        match self.serialize() {
            Ok(json) => Ok(Some(json)),
            Err(err) => {
                self.data = previous;
                Err(err)
            }
        }
    }

    /// Apply a mutation atomically; if validation or disk save fails, roll back in-memory state.
    pub fn update_and_save(
        &mut self,
        f: impl FnOnce(&mut UserSettings) -> Result<(), String>,
    ) -> Result<(), String> {
        let previous = self.data.clone();
        let Some(json) = self.update_in_memory(f)? else {
            return Ok(());
        };
        if let Err(err) = Self::write_serialized_locked(&self.path, &self.save_state, &json, None) {
            self.data = previous;
            return Err(err);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_in_memory_validates_rolls_back_and_persists_locked() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("settings.json");
        let mut store = SettingsStore::new(path.clone());

        // No-op returns Ok(None)
        assert_eq!(store.update_in_memory(|_| Ok(())).unwrap(), None);

        // Invalid mutation rolls back
        assert!(
            store
                .update_in_memory(|s| {
                    s.active_source = "invalid".to_string();
                    Ok(())
                })
                .is_err()
        );
        assert_eq!(store.data.active_source, "forexfactory");

        // Valid mutation serializes and round-trips through locked atomic write
        let json = store
            .update_in_memory(|s| {
                s.active_source = "combined".to_string();
                Ok(())
            })
            .unwrap()
            .expect("changed settings produce json");
        SettingsStore::write_serialized_locked(store.path(), &store.save_state(), &json, Some(2))
            .expect("locked write");

        // Stale sequenced write must not overwrite newer persisted snapshot.
        let stale_json = serde_json::to_string_pretty(&UserSettings::default()).unwrap();
        SettingsStore::write_serialized_locked(
            store.path(),
            &store.save_state(),
            &stale_json,
            Some(1),
        )
        .expect("stale write skipped");

        let mut reloaded = SettingsStore::new(path);
        reloaded.load();
        assert_eq!(reloaded.data.active_source, "combined");
    }
}
