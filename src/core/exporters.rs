//! Pure CSV (formula-injection protected) and RFC 5545 ICS exporters.
//! Preserves legacy `"forexfactory" -> "ig"` UID hashing and 75-byte UTF-8 folding.

use std::path::Path;
use std::sync::LazyLock;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use regex::Regex;
use sha2::{Digest, Sha256};
use suite_platform::atomic_write_bytes;

use crate::core::calendar_view::ViewRow;
use crate::core::timezones::{format_utc_python_iso, try_parse_utc};

pub const CSV_COLUMNS: &[&str] = &[
    "source",
    "date",
    "time",
    "country",
    "impact",
    "event_name",
    "actual",
    "forecast",
    "previous",
    "deviation",
    "utc_dt",
    "duplicate_group",
];

static NUMERIC_FORMULA_EXCEPTION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[+-]?(?:\d+(?:[.,]\d*)?|[.,]\d+)(?:[%KMBT])?$").unwrap());

pub fn csv_text(text: &str) -> String {
    let stripped = text.trim_start();
    let is_numeric = NUMERIC_FORMULA_EXCEPTION.is_match(stripped);
    let starts_formula = stripped.starts_with(['=', '+', '-', '@']);
    let starts_ctrl = text.starts_with(['\t', '\r', '\n']);
    if (starts_formula && !is_numeric) || starts_ctrl {
        format!("'{text}")
    } else {
        text.to_string()
    }
}

pub fn render_csv(rows: &[ViewRow]) -> String {
    let mut wtr = csv::WriterBuilder::new()
        .terminator(csv::Terminator::Any(b'\n'))
        .from_writer(Vec::new());

    let _ = wtr.write_record(CSV_COLUMNS);
    for row in rows {
        let record = [
            csv_text(row.source.as_str()),
            csv_text(&row.date),
            csv_text(&row.time),
            csv_text(&row.country),
            csv_text(row.impact.as_str()),
            csv_text(&row.event_name),
            csv_text(&row.actual),
            csv_text(&row.forecast),
            csv_text(&row.previous),
            csv_text(&row.deviation),
            csv_text(&row.utc_dt),
            csv_text(&row.duplicate_group),
        ];
        let _ = wtr.write_record(&record);
    }
    let bytes = wtr.into_inner().unwrap_or_default();
    String::from_utf8(bytes).unwrap_or_default()
}

fn ics_escape(value: &str) -> String {
    let normalized = value.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = String::with_capacity(normalized.len());
    for ch in normalized.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            ';' => out.push_str("\\;"),
            ',' => out.push_str("\\,"),
            other => out.push(other),
        }
    }
    out
}

pub fn fold_ics_line(line: &str) -> Vec<String> {
    if line.len() <= 75 {
        return vec![line.to_string()];
    }
    let mut folded = Vec::new();
    let mut current = String::new();
    for ch in line.chars() {
        let ch_len = ch.len_utf8();
        if !current.is_empty() && current.len() + ch_len > 75 {
            folded.push(current);
            current = String::with_capacity(75);
            current.push(' ');
            current.push(ch);
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        folded.push(current);
    }
    folded
}

fn format_ics_utc_stamp(ts: Timestamp) -> String {
    let dt = ts.to_zoned(TimeZone::UTC);
    format!(
        "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
        dt.year(),
        dt.month(),
        dt.day(),
        dt.hour(),
        dt.minute(),
        dt.second()
    )
}

/// Stable legacy UID: maps `"forexfactory"` -> `"ig"` and formats `dt_utc` as Python `isoformat()`.
pub fn event_uid(source: &str, dt_utc: Timestamp, country: &str, event_name: &str) -> String {
    let uid_source = if source == "forexfactory" {
        "ig"
    } else {
        source
    };
    let stable = format!(
        "{uid_source}|{}|{country}|{event_name}",
        format_utc_python_iso(dt_utc)
    );
    let mut hasher = Sha256::new();
    hasher.update(stable.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(32);
    for byte in &digest[..16] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    format!("{hex}@financial-calendar")
}

pub fn render_ics(rows: &[ViewRow], generated_at: Option<Timestamp>) -> (String, usize) {
    let stamp = generated_at.unwrap_or_else(Timestamp::now);
    let stamp_text = format_ics_utc_stamp(stamp);

    let mut lines = vec![
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".to_string(),
        "PRODID:-//Financial Calendar//Cartaz//IT".to_string(),
        "CALSCALE:GREGORIAN".to_string(),
        "METHOD:PUBLISH".to_string(),
    ];

    let mut written = 0usize;
    for row in rows {
        let Some(dt_utc) = try_parse_utc(&row.utc_dt) else {
            continue;
        };
        written += 1;
        let title = if row.event_name.is_empty() {
            "Evento economico"
        } else {
            row.event_name.as_str()
        };
        let mut desc_parts = Vec::with_capacity(3);
        if !row.country.is_empty() {
            desc_parts.push(row.country.as_str());
        }
        desc_parts.push(row.impact.as_str());
        desc_parts.push(row.source.as_str());
        let description = desc_parts.join(" · ");

        lines.push("BEGIN:VEVENT".to_string());
        lines.push(format!(
            "UID:{}",
            event_uid(row.source.as_str(), dt_utc, &row.country, &row.event_name)
        ));
        lines.push(format!("DTSTAMP:{stamp_text}"));
        lines.push(format!("DTSTART:{}", format_ics_utc_stamp(dt_utc)));
        lines.push("DURATION:PT15M".to_string());
        lines.push(format!("SUMMARY:{}", ics_escape(title)));
        lines.push(format!("DESCRIPTION:{}", ics_escape(&description)));
        if !row.duplicate_group.is_empty() {
            lines.push(format!(
                "X-FINANCIAL-CALENDAR-DUPLICATE-GROUP:{}",
                ics_escape(&row.duplicate_group)
            ));
        }
        lines.push("END:VEVENT".to_string());
    }

    lines.push("END:VCALENDAR".to_string());

    let mut out = String::new();
    for line in lines {
        for part in fold_ics_line(&line) {
            out.push_str(&part);
            out.push_str("\r\n");
        }
    }
    (out, written)
}

pub fn write_export(path: &Path, format: &str, rows: &[ViewRow]) -> Result<usize, String> {
    let (content, count) = match format.trim().to_ascii_lowercase().as_str() {
        "csv" => (render_csv(rows), rows.len()),
        "ics" => render_ics(rows, None),
        other => return Err(format!("Formato export non supportato: {other}")),
    };
    atomic_write_bytes(path, content.as_bytes(), 0o600).map_err(|e| e.to_string())?;
    Ok(count)
}
