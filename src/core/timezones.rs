//! Strict timezone contract shared by settings, queries, and ICS export.
//! Matches `config/timezones.py` and `core/time_utils.py`.

use std::fs;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use jiff::Timestamp;
use jiff::tz::{Offset, TimeZone};
use regex::Regex;

static UTC_OFFSET_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^UTC([+-])(\d{2}):(\d{2})$").unwrap());

/// `/etc/localtime` identity: symlink target plus size/mtime of the zone file it resolves to.
type LocaltimeFingerprint = (Option<PathBuf>, Option<(u64, Option<SystemTime>)>);

/// Parsed `/etc/localtime`, re-read only when the system zone changes (e.g. `timedatectl
/// set-timezone` while the app keeps running) instead of on every view rebuild.
static LOCALTIME_TZ: Mutex<Option<(LocaltimeFingerprint, Option<TimeZone>)>> = Mutex::new(None);

fn localtime_zone() -> Option<TimeZone> {
    cached_tzif_zone(std::path::Path::new("/etc/localtime"), &LOCALTIME_TZ)
}

fn cached_tzif_zone(
    path: &std::path::Path,
    cache: &Mutex<Option<(LocaltimeFingerprint, Option<TimeZone>)>>,
) -> Option<TimeZone> {
    let fingerprint: LocaltimeFingerprint = (
        fs::read_link(path).ok(),
        fs::metadata(path)
            .ok()
            .map(|meta| (meta.len(), meta.modified().ok())),
    );
    let mut cached = cache.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some((known, tz)) = cached.as_ref()
        && *known == fingerprint
    {
        return tz.clone();
    }
    let tz = fs::read(path)
        .ok()
        .and_then(|bytes| TimeZone::tzif("local", &bytes).ok());
    *cached = Some((fingerprint, tz.clone()));
    tz
}

// Exact UTC seconds bounds for years 0001..=9999 (`0001-01-01T00:00:00Z` .. `9999-12-31T23:59:59Z`).
const MIN_UTC_YEAR_1_SECS: i64 = -62_135_596_800;
const MAX_UTC_YEAR_9999_SECS: i64 = 253_402_300_799;

#[derive(Debug, thiserror::Error)]
pub enum TimeError {
    #[error("{0}")]
    Invalid(String),
}

/// Resolve `"local"`, `"UTC"`, `"UTC±HH:MM"` (`-14:00..=+14:00`), or any IANA zone.
pub fn resolve_timezone(value: &str) -> Result<TimeZone, TimeError> {
    let text = value.trim();
    if text == "local" {
        if let Ok(tz_env) = std::env::var("TZ") {
            let stripped = tz_env.strip_prefix(':').unwrap_or(&tz_env);
            if !stripped.is_empty() {
                return TimeZone::get(stripped).map_err(|_| {
                    TimeError::Invalid(format!("Fuso locale TZ non valido: {stripped}"))
                });
            }
        }
        if let Some(tz) = localtime_zone() {
            return Ok(tz);
        }
        return Err(TimeError::Invalid(
            "Fuso locale non disponibile; selezionare una zona IANA".to_string(),
        ));
    }

    if text == "UTC" {
        return Ok(TimeZone::UTC);
    }

    if let Some(caps) = UTC_OFFSET_RE.captures(text) {
        let sign: i32 = if &caps[1] == "+" { 1 } else { -1 };
        let hours: i32 = caps[2].parse().unwrap_or(99);
        let minutes: i32 = caps[3].parse().unwrap_or(99);
        if hours > 14 || minutes > 59 || (hours == 14 && minutes > 0) {
            return Err(TimeError::Invalid(
                "Offset UTC fuori intervallo".to_string(),
            ));
        }
        let total_seconds = sign * (hours * 3600 + minutes * 60);
        let offset = Offset::from_seconds(total_seconds)
            .map_err(|_| TimeError::Invalid("Offset UTC fuori intervallo".to_string()))?;
        return Ok(TimeZone::fixed(offset));
    }

    TimeZone::get(text).map_err(|_| TimeError::Invalid(format!("Fuso orario non valido: {text}")))
}

pub fn validate_timezone(value: &str) -> Result<String, TimeError> {
    let trimmed = value.trim();
    let text = if trimmed.is_empty() { "local" } else { trimmed };
    if text.len() > 128 || text.bytes().any(|b| b < 32) {
        return Err(TimeError::Invalid("Fuso orario non valido".to_string()));
    }
    if text != "local" {
        resolve_timezone(text)?;
    }
    Ok(text.to_string())
}

/// Parse an ISO-8601 timestamp strictly requiring an explicit timezone offset (`Z` or `±HH:MM`)
/// and a UTC year in `1..=9999` (matching Python `datetime` bounds and RFC 5545 compatibility).
pub fn try_parse_utc(value: &str) -> Option<Timestamp> {
    let text = value.trim();
    if text.is_empty() {
        return None;
    }
    let ts = text.parse::<Timestamp>().ok()?;
    in_utc_year_range(ts).then_some(ts)
}

/// UTC year in `1..=9999`. `as_second` truncates toward zero, so a fractional instant just
/// before year 1 (negative nanoseconds at the lower bound) must be rejected explicitly.
fn in_utc_year_range(ts: Timestamp) -> bool {
    let sec = ts.as_second();
    (MIN_UTC_YEAR_1_SECS..=MAX_UTC_YEAR_9999_SECS).contains(&sec)
        && !(sec == MIN_UTC_YEAR_1_SECS && ts.subsec_nanosecond() < 0)
}

pub fn normalize_iso_to_utc(value: &str, field_name: &str) -> Result<Timestamp, TimeError> {
    let text = value.trim();
    if text.is_empty() {
        return Err(TimeError::Invalid(format!("{field_name} vuoto")));
    }
    let ts = text.parse::<Timestamp>().map_err(|_| {
        TimeError::Invalid(format!(
            "{field_name} non valido o privo di timezone esplicita: {text}"
        ))
    })?;
    if !in_utc_year_range(ts) {
        return Err(TimeError::Invalid(format!(
            "{field_name} fuori intervallo UTC (1..=9999): {text}"
        )));
    }
    Ok(ts)
}

/// Format a UTC `Timestamp` identically to Python's `datetime.astimezone(timezone.utc).isoformat()`,
/// i.e. `YYYY-MM-DDTHH:MM:SS+00:00` (with `.ffffff` if microseconds != 0).
/// CRITICAL: ICS UIDs hash this exact string — do NOT emit `Z`!
pub fn format_utc_python_iso(ts: Timestamp) -> String {
    let dt = ts.to_zoned(TimeZone::UTC);
    let micros = dt.subsec_nanosecond() / 1_000;
    if micros == 0 {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}+00:00",
            dt.year(),
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second(),
        )
    } else {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}+00:00",
            dt.year(),
            dt.month(),
            dt.day(),
            dt.hour(),
            dt.minute(),
            dt.second(),
            micros,
        )
    }
}

pub fn format_local_hhmm_and_dmy(ts: Timestamp, tz: &TimeZone) -> (String, String) {
    let z = ts.to_zoned(tz.clone());
    (
        format!("{:02}:{:02}", z.hour(), z.minute()),
        format!("{:02}/{:02}/{:04}", z.day(), z.month(), z.year()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_local_zone_follows_symlink_changes() {
        let rome = std::path::Path::new("/usr/share/zoneinfo/Europe/Rome");
        let tokyo = std::path::Path::new("/usr/share/zoneinfo/Asia/Tokyo");
        if !rome.exists() || !tokyo.exists() {
            return; // no system tzdata available
        }
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("localtime");
        let cache = Mutex::new(None);
        let probe: Timestamp = "2026-07-01T12:00:00Z".parse().unwrap();

        std::os::unix::fs::symlink(rome, &link).unwrap();
        let tz = cached_tzif_zone(&link, &cache).unwrap();
        assert_eq!(tz.to_offset(probe).seconds(), 2 * 3600);
        // Second lookup is served from the cache with the same fingerprint.
        let again = cached_tzif_zone(&link, &cache).unwrap();
        assert_eq!(again.to_offset(probe).seconds(), 2 * 3600);

        // `timedatectl set-timezone` swaps the symlink while the app keeps running.
        fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink(tokyo, &link).unwrap();
        let tz = cached_tzif_zone(&link, &cache).unwrap();
        assert_eq!(tz.to_offset(probe).seconds(), 9 * 3600);
    }
}
