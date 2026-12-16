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
use crate::core::event_matching::{
    build_duplicate_groups_with_ts, casefold_into, casefold_str, event_identity,
};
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
    /// Original chronological rank (`0..rows.len()`) before any column sort, so in-place
    /// re-sorting preserves the exact chronological tie-breaking of `build_calendar_view`.
    row_chron_order: Vec<usize>,
}

impl CalendarView {
    /// Re-sort existing rows in place with exact chronological tie-breaking parity against
    /// `build_calendar_view`, avoiding full event filtering, timestamp formatting and dedup.
    pub fn resort(&mut self, sort_key: &str, sort_direction: &str) {
        let rows = std::mem::take(&mut self.rows);
        let mut order = std::mem::take(&mut self.row_chron_order);
        // `rows` is public: if it was edited behind our back, `zip` would drop rows. Treat the
        // current order as chronological instead of losing data.
        if order.len() != rows.len() {
            order = (0..rows.len()).collect();
        }
        let (rows, order) = sort_rows_with_order(rows, order, sort_key, sort_direction == "desc");
        self.rows = rows;
        self.row_chron_order = order;
        self.sort_key.clear();
        self.sort_key.push_str(sort_key);
        self.sort_direction.clear();
        self.sort_direction.push_str(sort_direction);
    }

    /// Update displayed column order in place without rebuilding rows.
    pub fn reorder_columns(&mut self, order: &[usize]) {
        let base_cols = columns_for(self.active_source);
        self.columns = order
            .iter()
            .filter_map(|&idx| base_cols.get(idx).copied())
            .collect();
    }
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
    let mut parts = Vec::with_capacity(4);
    let mut cur = String::new();
    let mut in_digits: Option<bool> = None;

    let flush = |parts: &mut Vec<NaturalPart>, cur: &mut String, digits: bool| {
        if cur.is_empty() {
            return;
        }
        if digits && let Ok(n) = cur.parse::<u128>() {
            parts.push(NaturalPart::Num(n));
            cur.clear();
            return;
        }
        if cur.is_ascii() {
            cur.make_ascii_lowercase();
            parts.push(NaturalPart::Text(std::mem::take(cur)));
        } else {
            parts.push(NaturalPart::Text(casefold_str(cur)));
            cur.clear();
        }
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

fn parse_economic_numeric_regex(value: &str) -> Option<f64> {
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

/// ASCII subset of the regex `\\s` class (`is_ascii_whitespace` lacks vertical tab `\\x0B`).
#[inline]
fn is_regex_ascii_space(b: u8) -> bool {
    b == b' ' || (b'\t'..=b'\r').contains(&b)
}

/// Parse the signed magnitude of an economic value (`-0.5%`, `9.5K`, `-$1.2B`, `5e-05`, `−0.5%`, `25bps`, `3Bcf`).
pub fn parse_economic_numeric(value: &str) -> Option<f64> {
    if value.is_empty() || !value.bytes().any(|b| b.is_ascii_digit()) {
        return None;
    }
    if value.len() > 120 {
        return parse_economic_numeric_regex(value);
    }

    // Zero-allocation stack cleaning of `,` and Unicode minus `\u{2212}` (`0xE2 0x88 0x92`).
    let bytes = value.as_bytes();
    let mut buf = [0u8; 128];
    let mut n = 0usize;
    let mut idx = 0usize;
    while idx < bytes.len() {
        let b = bytes[idx];
        if b == b',' {
            idx += 1;
            continue;
        }
        if b == 0xE2 && idx + 2 < bytes.len() && bytes[idx + 1] == 0x88 && bytes[idx + 2] == 0x92 {
            buf[n] = b'-';
            n += 1;
            idx += 3;
            continue;
        }
        // Copy the currency symbols the pattern understands (`€` = E2 82 AC, `£`/`¥` = C2 A3/A5)
        // whole; any other non-ASCII byte (Unicode digits/whitespace) is left to the regex.
        let symbol_len = if b == 0xE2
            && idx + 2 < bytes.len()
            && bytes[idx + 1] == 0x82
            && bytes[idx + 2] == 0xAC
        {
            3
        } else if b == 0xC2
            && idx + 1 < bytes.len()
            && (bytes[idx + 1] == 0xA3 || bytes[idx + 1] == 0xA5)
        {
            2
        } else if b >= 0x80 {
            return parse_economic_numeric_regex(value);
        } else {
            1
        };
        buf[n..n + symbol_len].copy_from_slice(&bytes[idx..idx + symbol_len]);
        n += symbol_len;
        idx += symbol_len;
    }

    let s = &buf[..n];
    let mut start = 0usize;
    while start < n {
        let mut p = start;
        let mut neg = false;
        if s[p] == b'+' {
            p += 1;
        } else if s[p] == b'-' {
            neg = true;
            p += 1;
        }
        while p < n && is_regex_ascii_space(s[p]) {
            p += 1;
        }
        if p < n {
            if s[p] == b'$' {
                p += 1;
            } else if s[p] == 0xE2 && p + 2 < n && s[p + 1] == 0x82 && s[p + 2] == 0xAC {
                p += 3; // €
            } else if s[p] == 0xC2 && p + 1 < n && (s[p + 1] == 0xA3 || s[p + 1] == 0xA5) {
                p += 2; // £ / ¥
            }
        }
        while p < n && is_regex_ascii_space(s[p]) {
            p += 1;
        }

        let num_start = p;
        let has_num = if p < n && s[p].is_ascii_digit() {
            while p < n && s[p].is_ascii_digit() {
                p += 1;
            }
            if p < n && s[p] == b'.' {
                p += 1;
                while p < n && s[p].is_ascii_digit() {
                    p += 1;
                }
            }
            true
        } else if p + 1 < n && s[p] == b'.' && s[p + 1].is_ascii_digit() {
            p += 2;
            while p < n && s[p].is_ascii_digit() {
                p += 1;
            }
            true
        } else {
            false
        };

        if !has_num {
            // Advance past one UTF-8 char
            start += if s[start] < 0x80 {
                1
            } else if s[start] < 0xE0 {
                2
            } else {
                3
            };
            continue;
        }

        if p < n && (s[p] == b'e' || s[p] == b'E') {
            let mut ep = p + 1;
            if ep < n && (s[ep] == b'+' || s[ep] == b'-') {
                ep += 1;
            }
            if ep < n && s[ep].is_ascii_digit() {
                while ep < n && s[ep].is_ascii_digit() {
                    ep += 1;
                }
                p = ep;
            }
        }
        let num_end = p;

        let num_str = std::str::from_utf8(&s[num_start..num_end]).ok()?;
        let mut base: f64 = num_str.parse().ok()?;
        if neg {
            base = -base;
        }

        while p < n && is_regex_ascii_space(s[p]) {
            p += 1;
        }
        let mult = if p < n && matches!(s[p], b'K' | b'M' | b'B' | b'T') {
            let suffix = s[p];
            let next_is_alpha = p + 1 < n && s[p + 1].is_ascii_alphabetic();
            if next_is_alpha {
                1.0
            } else {
                match suffix {
                    b'K' => 1e3,
                    b'M' => 1e6,
                    b'B' => 1e9,
                    b'T' => 1e12,
                    _ => 1.0,
                }
            }
        } else {
            1.0
        };

        let res = base * mult;
        if !res.is_finite() {
            return None;
        }
        return Some(if res == 0.0 { 0.0 } else { res });
    }
    None
}

fn is_numeric_column(key: &str) -> bool {
    matches!(key, "actual" | "forecast" | "previous" | "deviation")
}

fn sort_rows_with_order(
    rows: Vec<ViewRow>,
    order: Vec<usize>,
    key: &str,
    descending: bool,
) -> (Vec<ViewRow>, Vec<usize>) {
    debug_assert_eq!(rows.len(), order.len());
    let mut paired: Vec<(usize, ViewRow)> = order.into_iter().zip(rows).collect();

    if key.is_empty() {
        paired.sort_by_key(|(orig, _)| *orig);
        return paired.into_iter().map(|(o, r)| (r, o)).unzip();
    }

    if key == "impact" {
        paired.sort_by(|(oa, a), (ob, b)| {
            let ord = a.impact.rank().cmp(&b.impact.rank());
            let ord = if descending { ord.reverse() } else { ord };
            ord.then_with(|| oa.cmp(ob))
        });
        return paired.into_iter().map(|(o, r)| (r, o)).unzip();
    }

    if key == "date" {
        paired.sort_by(|(oa, a), (ob, b)| {
            let ord = a.date.rsplit('/').cmp(b.date.rsplit('/'));
            let ord = if descending { ord.reverse() } else { ord };
            ord.then_with(|| oa.cmp(ob))
        });
        return paired.into_iter().map(|(o, r)| (r, o)).unzip();
    }

    if is_numeric_column(key) {
        let mut numeric: Vec<(f64, usize, ViewRow)> = Vec::with_capacity(paired.len());
        let mut non_numeric: Vec<(usize, ViewRow)> = Vec::new();
        for (orig, row) in paired {
            if let Some(val) = parse_economic_numeric(row.cell_value(key)) {
                numeric.push((val, orig, row));
            } else {
                non_numeric.push((orig, row));
            }
        }
        numeric.sort_by(|(a, oa, _), (b, ob, _)| {
            let ord = a.total_cmp(b);
            let ord = if descending { ord.reverse() } else { ord };
            ord.then_with(|| oa.cmp(ob))
        });
        non_numeric.sort_by_key(|(o, _)| *o);
        let mut out_rows = Vec::with_capacity(numeric.len() + non_numeric.len());
        let mut out_order = Vec::with_capacity(numeric.len() + non_numeric.len());
        for (_, o, r) in numeric {
            out_rows.push(r);
            out_order.push(o);
        }
        for (o, r) in non_numeric {
            out_rows.push(r);
            out_order.push(o);
        }
        return (out_rows, out_order);
    }

    // Schwartzian transform: compute each natural sort key once O(N) instead of O(N log N).
    let mut keyed: Vec<(Vec<NaturalPart>, usize, ViewRow)> = paired
        .into_iter()
        .map(|(orig, row)| {
            let k = natural_key(row.cell_value(key));
            (k, orig, row)
        })
        .collect();
    keyed.sort_by(|(ka, oa, _), (kb, ob, _)| {
        let ord = ka.cmp(kb);
        let ord = if descending { ord.reverse() } else { ord };
        ord.then_with(|| oa.cmp(ob))
    });
    keyed.into_iter().map(|(_, o, r)| (r, o)).unzip()
}

/// Sort view rows by column key; empty/non-numeric economic values ALWAYS sort last.
pub fn sort_rows(rows: Vec<ViewRow>, key: &str, descending: bool) -> Vec<ViewRow> {
    let order: Vec<usize> = (0..rows.len()).collect();
    sort_rows_with_order(rows, order, key, descending).0
}

fn filter_source_events_with_ts(
    events: &[CalendarEvent],
    region: &str,
    impact: &str,
    date_dmy: &str,
    target_tz: &TimeZone,
    now: Timestamp,
    out: &mut Vec<(CalendarEvent, Option<Timestamp>)>,
) {
    let cutoff = now - SignedDuration::from_hours(PAST_EVENT_CUTOFF_HOURS);
    let wanted_impact = if impact == "ALL" {
        None
    } else {
        ImpactLevel::from_str_strict(impact)
    };

    out.reserve(events.len());
    for ev in events {
        // Check cheapest predicates before parsing timestamps or formatting local dates.
        if region != "ALL" && ev.country != region {
            continue;
        }
        if let Some(wi) = wanted_impact
            && ev.impact != wi
        {
            continue;
        }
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
        let mut converted = ev.clone();
        converted.time = local_time;
        converted.date = local_date;
        out.push((converted, parsed));
    }
}

pub fn filter_source_events(
    events: &[CalendarEvent],
    region: &str,
    impact: &str,
    date_dmy: &str,
    target_tz: &TimeZone,
    now: Timestamp,
) -> Vec<CalendarEvent> {
    let mut pairs = Vec::new();
    filter_source_events_with_ts(events, region, impact, date_dmy, target_tz, now, &mut pairs);
    pairs.into_iter().map(|(ev, _)| ev).collect()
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

    let mut pairs = Vec::new();
    for &src in active.underlying() {
        if let Some(st) = sources_map.get(&src) {
            filter_source_events_with_ts(
                &st.events, region, impact, &date_dmy, &zone, now, &mut pairs,
            );
        }
    }
    pairs.sort_by_key(|(_, ts)| ts.unwrap_or(Timestamp::MAX));

    let mut events = Vec::with_capacity(pairs.len());
    let mut timestamps = Vec::with_capacity(pairs.len());
    for (ev, ts) in pairs {
        events.push(ev);
        timestamps.push(ts);
    }

    let groups = if active == ActiveSource::Combined {
        build_duplicate_groups_with_ts(&events, &timestamps)
    } else {
        HashMap::new()
    };

    let needle = casefold_str(search.trim());
    let mut haystack = if needle.is_empty() {
        String::new()
    } else {
        String::with_capacity(128)
    };
    let mut rows = Vec::with_capacity(events.len());
    for (ev, ts) in events.into_iter().zip(timestamps) {
        let seconds = ts.map(|t| t.duration_since(now).as_secs_f64());

        if quick_range == QuickRange::Next24 {
            match seconds {
                Some(s) if (0.0..=86_400.0).contains(&s) => {}
                _ => continue,
            }
        }

        if !needle.is_empty() {
            haystack.clear();
            casefold_into(&ev.event_name, &mut haystack);
            haystack.push(' ');
            casefold_into(&ev.country, &mut haystack);
            haystack.push(' ');
            casefold_into(ev.impact.as_str(), &mut haystack);
            haystack.push(' ');
            casefold_into(&ev.actual, &mut haystack);
            haystack.push(' ');
            casefold_into(&ev.forecast, &mut haystack);
            haystack.push(' ');
            casefold_into(&ev.previous, &mut haystack);
            haystack.push(' ');
            casefold_into(&ev.deviation, &mut haystack);
            if !haystack.contains(&needle) {
                continue;
            }
        }

        let dup = if groups.is_empty() {
            String::new()
        } else {
            groups
                .get(&event_identity(&ev))
                .cloned()
                .unwrap_or_default()
        };

        rows.push(ViewRow {
            date: ev.date,
            time: ev.time,
            country: ev.country,
            event_name: ev.event_name,
            actual: ev.actual,
            forecast: ev.forecast,
            previous: ev.previous,
            deviation: ev.deviation,
            utc_dt: ev.utc_dt,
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
    let mut row_chron_order: Vec<usize> = (0..rows.len()).collect();
    if !sort_key.is_empty() {
        (rows, row_chron_order) =
            sort_rows_with_order(rows, row_chron_order, &sort_key, sort_direction == "desc");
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
        row_chron_order,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_economic_numeric_fast_matches_regex_on_edge_cases() {
        let cases = [
            "",
            "—",
            "N/A",
            "0.3%",
            "0.25%",
            "-0.5%",
            "-1.2%",
            "1.0%",
            "10K",
            "9.5K",
            "-0.1%",
            "1.2M",
            "950K",
            "1,250K",
            "1.2",
            "5e-05",
            "-$1.2B",
            "$900M",
            "-1.5e-3",
            "25bps",
            "\u{2212}0.5%",
            "3Bcf",
            "€ 12.5M",
            "£-4.2K",
            "¥100B",
            "abc + € 12.5M",
            ".5%",
            "1.",
            ".",
            "e5",
            "1e+",
            "--5",
            "+-5",
            "0.0",
            "-0.0",
            "3.4T",
            "3.4Tx",
            "-\u{0B}5",
            "5\u{0B}K",
            "€12.5M",
            "-€ 3K",
            "£",
            "¥ x 7",
            "€",
            "1€",
            "−€2.5B",
            "١٢",
            "12\u{00A0}K",
        ];
        for c in cases {
            assert_eq!(
                parse_economic_numeric(c),
                parse_economic_numeric_regex(c),
                "mismatch on {c:?}"
            );
        }
        assert!(try_parse_utc("0001-01-01T00:00:00Z").is_some());
        assert!(try_parse_utc("9999-12-30T21:59:59+00:00").is_some());
        assert!(try_parse_utc("0000-12-31T23:59:59Z").is_none());
        // `as_second` truncates toward zero: fractional instants in year 0 must still fail.
        assert!(try_parse_utc("0000-12-31T23:59:59.5Z").is_none());
        assert!(try_parse_utc("0001-01-01T00:00:00.5Z").is_some());
        assert!(try_parse_utc("+10000-01-01T00:00:00Z").is_none());
        assert!(
            crate::core::timezones::normalize_iso_to_utc("0000-12-31T23:59:59.25Z", "x").is_err()
        );
    }

    #[test]
    fn resort_in_place_matches_full_build_calendar_view_across_all_keys() {
        let now: Timestamp = "2026-06-15T12:00:00Z".parse().unwrap();
        let make_ev = |mins: i64, country: &str, impact: ImpactLevel, name: &str, actual: &str| {
            let ts = now + SignedDuration::from_mins(mins);
            CalendarEvent {
                time: "12:00".to_string(),
                country: country.to_string(),
                impact,
                event_name: name.to_string(),
                actual: actual.to_string(),
                forecast: "1.0%".to_string(),
                previous: "0.9%".to_string(),
                date: "15/06/2026".to_string(),
                utc_dt: format!("{ts}"),
                deviation: String::new(),
                source: CalendarSource::ForexFactory,
            }
        };
        let events = vec![
            make_ev(10, "USA", ImpactLevel::High, "CPI 10", ""),
            make_ev(20, "EUR", ImpactLevel::High, "CPI 2", "1.2%"),
            make_ev(30, "USA", ImpactLevel::Mid, "CPI 10", ""),
            make_ev(40, "GBP", ImpactLevel::Low, "PMI", "-0.5%"),
            make_ev(50, "EUR", ImpactLevel::High, "GDP", "1.2%"),
            make_ev(60, "USA", ImpactLevel::Mid, "Retail Sales", "N/A"),
        ];
        let mut sources = HashMap::new();
        sources.insert(
            CalendarSource::ForexFactory,
            SourceState {
                events,
                origin: DataOrigin::Cache,
                last_refresh: "2026-06-15T11:55:00Z".to_string(),
                error: String::new(),
                refreshing: false,
            },
        );
        let mut settings = UserSettings {
            active_source: "forexfactory".to_string(),
            timezone_name: "UTC".to_string(),
            ..UserSettings::default()
        };

        let mut view = build_calendar_view(&sources, &settings, "", QuickRange::All, Some(now));
        for &(key, dir) in &[
            ("actual", "asc"),
            ("actual", "desc"),
            ("event_name", "asc"),
            ("event_name", "desc"),
            ("impact", "desc"),
            ("impact", "asc"),
            ("country", "asc"),
            ("date", "desc"),
            ("actual", "asc"),
            ("", "asc"),
        ] {
            settings.set_sort(ActiveSource::ForexFactory, key.to_string(), dir.to_string());
            view.resort(key, dir);
            let rebuilt = build_calendar_view(&sources, &settings, "", QuickRange::All, Some(now));
            assert_eq!(
                view.rows, rebuilt.rows,
                "in-place resort disagreed with full rebuild for ({key}, {dir})"
            );
            assert_eq!(view.sort_key, rebuilt.sort_key);
            assert_eq!(view.sort_direction, rebuilt.sort_direction);
        }

        // `rows` is public: a row added from outside must survive the next resort.
        let mut extra = view.rows[0].clone();
        extra.event_name = "Extra".to_string();
        view.rows.push(extra);
        let before = view.rows.len();
        view.resort("event_name", "asc");
        assert_eq!(
            view.rows.len(),
            before,
            "resort dropped rows after an external edit"
        );
        assert!(view.rows.iter().any(|r| r.event_name == "Extra"));
    }
}
