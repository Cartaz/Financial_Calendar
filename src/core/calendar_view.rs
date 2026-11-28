//! Canonical view queries, sorting (signed economic magnitude + natural),
//! source status/freshness computation, and stale-header protection.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::sync::LazyLock;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use regex::Regex;

use crate::core::constants::{PAST_EVENT_CUTOFF_HOURS, columns_for};
use crate::core::event_matching::{build_duplicate_groups, casefold_str, event_identity};
use crate::core::models::{
    ActiveSource, CalendarEvent, CalendarSource, DataOrigin, ImpactLevel, QuickRange,
};
use crate::core::settings::UserSettings;
use crate::core::timezones::{format_local_hhmm_and_dmy, resolve_timezone, try_parse_utc};

/// Per-source in-memory state owned by the application.
#[derive(Debug, Clone)]
pub struct SourceState {
    pub events: Vec<CalendarEvent>,
    pub origin: DataOrigin,
    pub last_refresh: String,
    pub error: String,
    pub refreshing: bool,
}

impl Default for SourceState {
    fn default() -> Self {
        Self {
            events: Vec::new(),
            origin: DataOrigin::Empty,
            last_refresh: String::new(),
            error: String::new(),
            refreshing: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewRow {
    pub date: String,
    pub time: String,
    pub country: String,
    pub event_name: String,
    pub actual: String,
    pub forecast: String,
    pub previous: String,
    pub deviation: String,
    pub utc_dt: String,
    pub source: CalendarSource,
    pub impact: ImpactLevel,
    pub duplicate_group: String,
    pub countdown: String,
    pub past: bool,
    pub next_high: bool,
}

impl ViewRow {
    pub fn cell_value(&self, col: &str) -> &str {
        match col {
            "date" => &self.date,
            "time" => &self.time,
            "country" => &self.country,
            "impact" => self.impact.as_str(),
            "event_name" => &self.event_name,
            "source" => self.source.display_name(),
            "actual" => &self.actual,
            "forecast" => &self.forecast,
            "previous" => &self.previous,
            "deviation" => &self.deviation,
            _ => "",
        }
    }

    pub fn display_value(&self, col: &str) -> &str {
        let v = self.cell_value(col);
        if v.is_empty() { "—" } else { v }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceStatus {
    pub key: ActiveSource,
    pub label: &'static str,
    pub status: String,
    pub freshness: String,
    pub error: String,
    pub refreshing: bool,
}

#[derive(Debug, Clone)]
pub struct CalendarView {
    pub rows: Vec<ViewRow>,
    pub columns: Vec<&'static str>,
    pub sources: Vec<SourceStatus>,
    pub summary: String,
    pub status: String,
    pub error: String,
    pub active_source: ActiveSource,
    pub sort_key: String,
    pub sort_direction: String,
}

pub fn countdown(seconds: f64) -> String {
    if !seconds.is_finite() || seconds <= 0.0 {
        return String::new();
    }
    let minutes = (seconds / 60.0).ceil() as i64;
    if minutes < 60 {
        return format!("tra {minutes} min");
    }
    let hours = minutes / 60;
    let rem_min = minutes % 60;
    if hours < 24 {
        return if rem_min > 0 {
            format!("tra {hours} h {rem_min} min")
        } else {
            format!("tra {hours} h")
        };
    }
    let days = hours / 24;
    let rem_h = hours % 24;
    if rem_h > 0 {
        format!("tra {days} g {rem_h} h")
    } else {
        format!("tra {days} g")
    }
}

#[derive(Debug, PartialEq, Eq)]
enum NaturalPart {
    Num(u128),
    Text(String),
}

impl Ord for NaturalPart {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a.cmp(b),
            (Self::Text(a), Self::Text(b)) => a.cmp(b),
            (Self::Num(_), Self::Text(_)) => Ordering::Less,
            (Self::Text(_), Self::Num(_)) => Ordering::Greater,
        }
    }
}

impl PartialOrd for NaturalPart {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn natural_key(value: &str) -> Vec<NaturalPart> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut in_digits: Option<bool> = None;

    let flush = |parts: &mut Vec<NaturalPart>, cur: &mut String, digits: bool| {
        if cur.is_empty() {
            return;
        }
        if digits {
            if let Ok(n) = cur.parse::<u128>() {
                parts.push(NaturalPart::Num(n));
            } else {
                parts.push(NaturalPart::Text(casefold_str(cur)));
            }
        } else {
            parts.push(NaturalPart::Text(casefold_str(cur)));
        }
        cur.clear();
    };

    for ch in value.chars() {
        let d = ch.is_ascii_digit();
        if let Some(prev) = in_digits
            && prev != d
        {
            flush(&mut parts, &mut cur, prev);
        }
        cur.push(ch);
        in_digits = Some(d);
    }
    if let Some(prev) = in_digits {
        flush(&mut parts, &mut cur, prev);
    }
    parts
}

// Note: Rust `regex` lacks lookahead, so we capture the optional suffix and trailing char
// manually and reject the magnitude suffix if immediately followed by an ASCII letter (e.g. `25bps`, `3Bcf`).
static NUMBER_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"([+-]?)\s*[$€£¥]?\s*((?:\d+(?:\.\d*)?|\.\d+)(?:[eE][+-]?\d+)?)\s*([KMBT])?([A-Za-z])?",
    )
    .unwrap()
});

/// Parse the signed magnitude of an economic value (`-0.5%`, `9.5K`, `-$1.2B`, `5e-05`, `−0.5%`, `25bps`, `3Bcf`).
pub fn parse_economic_numeric(value: &str) -> Option<f64> {
    let cleaned = value.replace(',', "").replace('\u{2212}', "-");
    let caps = NUMBER_RE.captures(&cleaned)?;
    let sign = caps.get(1).map(|m| m.as_str()).unwrap_or("");
    let num_str = caps.get(2)?.as_str();
    let base: f64 = format!("{sign}{num_str}").parse().ok()?;
    let mult = match (caps.get(3).map(|m| m.as_str()), caps.get(4)) {
        (Some("K"), None) => 1e3,
        (Some("M"), None) => 1e6,
        (Some("B"), None) => 1e9,
        (Some("T"), None) => 1e12,
        _ => 1.0,
    };
    let res = base * mult;
    if !res.is_finite() {
        return None;
    }
    Some(if res == 0.0 { 0.0 } else { res })
}

fn is_numeric_column(key: &str) -> bool {
    matches!(key, "actual" | "forecast" | "previous" | "deviation")
}

/// Sort view rows by column key; empty/non-numeric economic values ALWAYS sort last.
pub fn sort_rows(mut rows: Vec<ViewRow>, key: &str, descending: bool) -> Vec<ViewRow> {
    if key == "impact" {
        rows.sort_by(|a, b| {
            let ord = a.impact.rank().cmp(&b.impact.rank());
            if descending { ord.reverse() } else { ord }
        });
        return rows;
    }

    if key == "date" {
        rows.sort_by(|a, b| {
            let ord = a.date.rsplit('/').cmp(b.date.rsplit('/'));
            if descending { ord.reverse() } else { ord }
        });
        return rows;
    }

    if is_numeric_column(key) {
        let mut numeric: Vec<(f64, ViewRow)> = Vec::with_capacity(rows.len());
        let mut non_numeric: Vec<ViewRow> = Vec::new();
        for row in rows {
            if let Some(val) = parse_economic_numeric(row.cell_value(key)) {
                numeric.push((val, row));
            } else {
                non_numeric.push(row);
            }
        }
        numeric.sort_by(|(a, _), (b, _)| {
            let ord = a.total_cmp(b);
            if descending { ord.reverse() } else { ord }
        });
        let mut out: Vec<ViewRow> = numeric.into_iter().map(|(_, r)| r).collect();
        out.extend(non_numeric);
        return out;
    }

    rows.sort_by(|a, b| {
        let ka = natural_key(a.cell_value(key));
        let kb = natural_key(b.cell_value(key));
        let ord = ka.cmp(&kb);
        if descending { ord.reverse() } else { ord }
    });
    rows
}

pub fn filter_source_events(
    events: &[CalendarEvent],
    region: &str,
    impact: &str,
    date_dmy: &str,
    target_tz: &TimeZone,
    now: Timestamp,
) -> Vec<CalendarEvent> {
    let cutoff = now - SignedDuration::from_hours(PAST_EVENT_CUTOFF_HOURS);
    let wanted_impact = if impact == "ALL" {
        None
    } else {
        ImpactLevel::from_str_strict(impact)
    };

    let mut out = Vec::with_capacity(events.len());
    for ev in events {
        let parsed = if ev.utc_dt.is_empty() {
            None
        } else {
            try_parse_utc(&ev.utc_dt)
        };
        if let Some(ts) = parsed
            && ts < cutoff
        {
            continue;
        }
        let (local_time, local_date) = if let Some(ts) = parsed {
            format_local_hhmm_and_dmy(ts, target_tz)
        } else {
            (ev.time.clone(), ev.date.clone())
        };
        if !date_dmy.is_empty() && local_date != date_dmy {
            continue;
        }
        if region != "ALL" && ev.country != region {
            continue;
        }
        if let Some(wi) = wanted_impact
            && ev.impact != wi
        {
            continue;
        }
        let mut converted = ev.clone();
        converted.time = local_time;
        converted.date = local_date;
        out.push(converted);
    }
    out
}

pub fn build_calendar_view(
    sources_map: &HashMap<CalendarSource, SourceState>,
    settings: &UserSettings,
    search: &str,
    quick_range: QuickRange,
    now: Option<Timestamp>,
) -> CalendarView {
    let now = now.unwrap_or_else(Timestamp::now);
    let active = settings.active_source_enum();
    let zone = resolve_timezone(&settings.timezone_name).unwrap_or(TimeZone::UTC);

    let effective_iso_date = match quick_range {
        QuickRange::Today => now.to_zoned(zone.clone()).date().to_string(),
        QuickRange::Tomorrow => now
            .to_zoned(zone.clone())
            .date()
            .tomorrow()
            .map(|d| d.to_string())
            .unwrap_or_default(),
        QuickRange::Manual => settings.selected_date.clone(),
        QuickRange::All | QuickRange::Next24 => String::new(),
    };

    let date_dmy = if effective_iso_date.is_empty() {
        String::new()
    } else {
        effective_iso_date
            .parse::<Date>()
            .map(|d| format!("{:02}/{:02}/{:04}", d.day(), d.month(), d.year()))
            .unwrap_or_default()
    };

    let region = settings.selected_region(active);
    let impact = settings.selected_impact(active);

    let mut events = Vec::new();
    for &src in active.underlying() {
        if let Some(st) = sources_map.get(&src) {
            events.extend(filter_source_events(
                &st.events, region, impact, &date_dmy, &zone, now,
            ));
        }
    }
    events.sort_by_key(|ev| try_parse_utc(&ev.utc_dt).unwrap_or(Timestamp::MAX));

    let groups = if active == ActiveSource::Combined {
        build_duplicate_groups(&events)
    } else {
        HashMap::new()
    };

    let needle = casefold_str(search.trim());
    let mut rows = Vec::with_capacity(events.len());
    for ev in &events {
        let ts = try_parse_utc(&ev.utc_dt);
        let seconds = ts.map(|t| t.duration_since(now).as_secs_f64());

        if quick_range == QuickRange::Next24 {
            match seconds {
                Some(s) if (0.0..=86_400.0).contains(&s) => {}
                _ => continue,
            }
        }

        if !needle.is_empty() {
            let haystack = casefold_str(&format!(
                "{} {} {} {} {} {} {}",
                ev.event_name,
                ev.country,
                ev.impact.as_str(),
                ev.actual,
                ev.forecast,
                ev.previous,
                ev.deviation
            ));
            if !haystack.contains(&needle) {
                continue;
            }
        }

        let dup = groups.get(&event_identity(ev)).cloned().unwrap_or_default();

        rows.push(ViewRow {
            date: ev.date.clone(),
            time: ev.time.clone(),
            country: ev.country.clone(),
            event_name: ev.event_name.clone(),
            actual: ev.actual.clone(),
            forecast: ev.forecast.clone(),
            previous: ev.previous.clone(),
            deviation: ev.deviation.clone(),
            utc_dt: ev.utc_dt.clone(),
            source: ev.source,
            impact: ev.impact,
            duplicate_group: dup,
            countdown: countdown(seconds.unwrap_or(0.0)),
            past: seconds.is_some_and(|s| s < 0.0),
            next_high: false,
        });
    }

    let mut summary = "Nessun evento HIGH imminente".to_string();
    if let Some(next_high) = rows
        .iter_mut()
        .find(|r| r.impact == ImpactLevel::High && !r.countdown.is_empty())
    {
        next_high.next_high = true;
        summary = format!(
            "Prossimo HIGH: {} · {}",
            next_high.event_name, next_high.countdown
        );
    }

    let sort_key = settings.sort_key(active).to_string();
    let sort_direction = settings.sort_direction(active).to_string();
    if !sort_key.is_empty() {
        rows = sort_rows(rows, &sort_key, sort_direction == "desc");
    }

    let base_cols = columns_for(active);
    let columns: Vec<&'static str> = settings
        .column_order(active)
        .iter()
        .filter_map(|&idx| base_cols.get(idx).copied())
        .collect();

    let mut statuses = Vec::with_capacity(3);
    for key in ActiveSource::ALL {
        let selected = key.underlying();
        let mut errors = Vec::new();
        let mut missing = Vec::new();
        let mut refreshing = false;
        let mut any_cache = false;
        let mut oldest_stamp: Option<Timestamp> = None;

        for &src in selected {
            let st = sources_map.get(&src);
            if let Some(s) = st {
                if !s.error.is_empty() {
                    errors.push(format!("{}: {}", src.display_name(), s.error));
                }
                if s.origin == DataOrigin::Empty {
                    missing.push(src.display_name());
                } else if s.origin == DataOrigin::Cache {
                    any_cache = true;
                }
                if s.refreshing {
                    refreshing = true;
                }
                if let Some(ts) = try_parse_utc(&s.last_refresh) {
                    oldest_stamp = Some(match oldest_stamp {
                        Some(prev) => prev.min(ts),
                        None => ts,
                    });
                }
            } else {
                missing.push(src.display_name());
            }
        }

        let age_min = oldest_stamp.map(|st| {
            let secs = now.duration_since(st).as_secs().max(0);
            u32::try_from(secs / 60).unwrap_or(u32::MAX)
        });
        let freshness = match age_min {
            None => "mai".to_string(),
            Some(0) => "adesso".to_string(),
            Some(m) => format!("{m} min fa"),
        };

        let stale_limit = 15u32.max(if settings.auto_refresh_minutes > 0 {
            settings.auto_refresh_minutes.saturating_mul(2)
        } else {
            60
        });

        let status = if refreshing {
            "Aggiornamento…".to_string()
        } else if missing.len() == selected.len() {
            "Nessun dato".to_string()
        } else if !missing.is_empty() || !errors.is_empty() {
            if key == ActiveSource::Combined {
                "Dati parziali".to_string()
            } else {
                "Errore · dati precedenti".to_string()
            }
        } else if any_cache {
            "Dati salvati".to_string()
        } else if age_min.is_some_and(|a| a > stale_limit) {
            "Dati non recenti".to_string()
        } else {
            "Dati aggiornati".to_string()
        };

        let detail = if !errors.is_empty() {
            errors.join("\n")
        } else if !missing.is_empty() {
            format!("Sorgenti senza dati: {}", missing.join(", "))
        } else {
            String::new()
        };

        statuses.push(SourceStatus {
            key,
            label: key.display_name(),
            status,
            freshness,
            error: detail,
            refreshing,
        });
    }

    let current = statuses
        .iter()
        .find(|s| s.key == active)
        .cloned()
        .unwrap_or(SourceStatus {
            key: active,
            label: active.display_name(),
            status: "Nessun dato".to_string(),
            freshness: "mai".to_string(),
            error: String::new(),
            refreshing: false,
        });

    CalendarView {
        rows,
        columns,
        sources: statuses,
        summary,
        status: format!("{} · {}", current.status, current.freshness),
        error: current.error,
        active_source: active,
        sort_key,
        sort_direction,
    }
}
