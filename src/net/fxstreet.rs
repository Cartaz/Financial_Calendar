//! FXStreet economic-calendar JSON API scraper (next 7 UTC days).

use std::path::Path;

use jiff::tz::TimeZone;
use jiff::{SignedDuration, Timestamp};
use reqwest::header::{ACCEPT, HeaderMap, HeaderValue, ORIGIN, REFERER, USER_AGENT};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::core::models::{CalendarEvent, CalendarSource, ImpactLevel};
use crate::core::timezones::{
    format_local_hhmm_and_dmy, format_utc_python_iso, normalize_iso_to_utc,
};
use crate::net::http::get_json_bounded;
use crate::net::{ScrapeOutcome, clean_string, format_value, save_debug_json};

const API_BASE: &str = "https://calendar-api.fxsstatic.com";

fn map_volatility(raw: &str) -> ImpactLevel {
    match raw.to_ascii_uppercase().as_str() {
        "HIGH" => ImpactLevel::High,
        "MEDIUM" => ImpactLevel::Mid,
        _ => ImpactLevel::Low,
    }
}

fn map_country(code: &str) -> String {
    match code {
        "US" => "USA",
        "EMU" | "DE" | "FR" | "IT" | "ES" | "NL" | "BE" | "AT" | "PT" | "IE" | "FI" | "GR"
        | "SK" | "SI" | "EE" | "LV" | "LT" | "LU" | "MT" | "CY" => "EUR",
        "UK" => "GBP",
        "JP" => "JPN",
        "CH" => "CHF",
        "CA" => "CAD",
        "AU" => "AUD",
        "NZ" => "NZD",
        "CN" => "CNY",
        "IN" => "INR",
        "KR" => "KRW",
        "SG" => "SGD",
        "HK" => "HKD",
        "TW" => "TWD",
        "MX" => "MXN",
        "BR" => "BRL",
        "ZA" => "ZAR",
        "SE" => "SEK",
        "NO" => "NOK",
        "DK" => "DKK",
        "PL" => "PLN",
        "CZ" => "CZK",
        "HU" => "HUF",
        "TR" => "TRY",
        "RU" => "RUB",
        "TH" => "THB",
        "MY" => "MYR",
        "ID" => "IDN",
        "PH" => "PHP",
        "AR" => "ARS",
        "CL" => "CLP",
        "CO" => "COP",
        "EG" => "EGP",
        "IL" => "ILS",
        "QA" => "QAR",
        "RO" => "RON",
        "AE" => "AED",
        "SA" => "SAR",
        other => other,
    }
    .to_string()
}

pub fn extract_event_list(payload: &Value) -> Result<&[Value], String> {
    if let Some(arr) = payload.as_array() {
        return Ok(arr);
    }
    if let Some(obj) = payload.as_object() {
        for key in ["events", "data", "results", "items"] {
            if let Some(arr) = obj.get(key).and_then(|v| v.as_array()) {
                return Ok(arr);
            }
        }
    }
    Err("Formato FXStreet inatteso".to_string())
}

pub fn parse_fxstreet_events(data: &[Value]) -> Vec<CalendarEvent> {
    let mut events = Vec::with_capacity(data.len());
    for item in data {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let vol = obj
            .get("volatility")
            .and_then(|v| v.as_str())
            .unwrap_or("LOW");
        let impact = map_volatility(vol);

        let date_raw = obj.get("dateUtc").and_then(|v| v.as_str()).unwrap_or("");
        let Ok(dt_utc) = normalize_iso_to_utc(date_raw, "FXStreet dateUtc") else {
            continue;
        };
        let (time_str, date_display) = format_local_hhmm_and_dmy(dt_utc, &TimeZone::UTC);
        let utc_dt_str = format_utc_python_iso(dt_utc);

        let country_code = clean_string(obj.get("countryCode"));
        let region = map_country(&country_code);

        let event_name = clean_string(obj.get("name"));
        if event_name.is_empty() {
            continue;
        }

        let unit = obj.get("unit").and_then(|v| v.as_str());
        let mut previous = format_value(obj.get("previous"), unit);
        if let Some(rev) = obj.get("revised")
            && !rev.is_null()
        {
            previous = format_value(Some(rev), unit);
        }

        events.push(CalendarEvent {
            time: time_str,
            country: region,
            impact,
            event_name,
            actual: format_value(obj.get("actual"), unit),
            forecast: format_value(obj.get("consensus"), unit),
            previous,
            date: date_display,
            utc_dt: utc_dt_str,
            deviation: format_value(obj.get("ratioDeviation"), None),
            source: CalendarSource::FxStreet,
        });
    }
    events
}

pub async fn scrape_fxstreet(
    client: &reqwest::Client,
    debug_data_dir: Option<&Path>,
    cancel: &CancellationToken,
) -> Result<ScrapeOutcome, String> {
    let now = Timestamp::now();
    let from_date = now.to_zoned(TimeZone::UTC).date().to_string();
    let to_date = (now + SignedDuration::from_hours(7 * 24))
        .to_zoned(TimeZone::UTC)
        .date()
        .to_string();
    let url = format!("{API_BASE}/en/api/v1/eventDates/{from_date}/{to_date}");

    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(
        REFERER,
        HeaderValue::from_static("https://www.fxstreet.com/"),
    );
    headers.insert(ORIGIN, HeaderValue::from_static("https://www.fxstreet.com"));
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static(
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36",
        ),
    );

    let query = [
        ("volatilities", "LOW"),
        ("volatilities", "MEDIUM"),
        ("volatilities", "HIGH"),
    ];

    let (payload, retries) = get_json_bounded(client, &url, headers, &query, cancel)
        .await
        .map_err(|e| format!("Impossibile raggiungere l'API FXStreet: {e}"))?;

    if let Some(dir) = debug_data_dir {
        save_debug_json(dir, "fxs_api_response", &payload);
    }

    let raw_events = extract_event_list(&payload)?;
    if raw_events.is_empty() {
        return Err("FXStreet ha restituito zero eventi raw".to_string());
    }
    let raw_count = raw_events.len();
    let events = parse_fxstreet_events(raw_events);
    if events.is_empty() {
        return Err("Nessun evento FXStreet valido dopo il parsing".to_string());
    }
    let skipped_count = raw_count.saturating_sub(events.len());
    Ok(ScrapeOutcome {
        events,
        raw_count,
        skipped_count,
        retries,
    })
}
