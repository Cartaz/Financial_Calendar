//! ForexFactory/Faireconomy JSON feed scraper.

use std::path::Path;

use jiff::tz::TimeZone;
use reqwest::header::{ACCEPT, HeaderMap, HeaderValue, USER_AGENT};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::core::models::{CalendarEvent, CalendarSource, ImpactLevel};
use crate::core::timezones::{
    format_local_hhmm_and_dmy, format_utc_python_iso, normalize_iso_to_utc,
};
use crate::net::http::get_json_bounded;
use crate::net::{ScrapeOutcome, clean_string, save_debug_json};

const API_URL: &str = "https://nfs.faireconomy.media/ff_calendar_thisweek.json";

fn map_impact(raw: &str) -> ImpactLevel {
    match raw {
        "High" => ImpactLevel::High,
        "Medium" => ImpactLevel::Mid,
        _ => ImpactLevel::Low,
    }
}

fn map_country(code: &str) -> String {
    match code {
        "USD" => "USA",
        "EUR" => "EUR",
        "JPY" => "JPN",
        "GBP" => "GBP",
        "CHF" => "CHF",
        "CAD" => "CAD",
        "AUD" => "AUD",
        "NZD" => "NZD",
        "CNY" => "CNY",
        "KRW" => "KRW",
        "SGD" => "SGD",
        "HKD" => "HKD",
        "TWD" => "TWD",
        "MXN" => "MXN",
        "BRL" => "BRL",
        "ZAR" => "ZAR",
        "SEK" => "SEK",
        "NOK" => "NOK",
        "DKK" => "DKK",
        "PLN" => "PLN",
        "CZK" => "CZK",
        "HUF" => "HUF",
        "TRY" => "TRY",
        "RUB" => "RUB",
        "THB" => "THB",
        "MYR" => "MYR",
        "IDR" => "IDN",
        "PHP" => "PHP",
        "INR" => "INR",
        "ILS" => "ILS",
        "SAR" => "SAR",
        "AED" => "AED",
        other => other,
    }
    .to_string()
}

pub fn parse_ff_events(data: &[Value]) -> Vec<CalendarEvent> {
    let mut events = Vec::with_capacity(data.len());
    for item in data {
        let Some(obj) = item.as_object() else {
            continue;
        };
        let impact_str = obj.get("impact").and_then(|v| v.as_str()).unwrap_or("Low");
        let impact = map_impact(impact_str);

        let date_text = clean_string(obj.get("date"));
        let Ok(dt_utc) = normalize_iso_to_utc(&date_text, "ForexFactory date") else {
            continue;
        };
        let (time_str, date_display) = format_local_hhmm_and_dmy(dt_utc, &TimeZone::UTC);
        let utc_dt_str = format_utc_python_iso(dt_utc);

        let country_code = clean_string(obj.get("country"));
        let region = map_country(&country_code);

        let title = {
            let t = clean_string(obj.get("title"));
            if t.is_empty() {
                clean_string(obj.get("name"))
            } else {
                t
            }
        };
        if title.is_empty() {
            continue;
        }

        events.push(CalendarEvent {
            time: time_str,
            country: region,
            impact,
            event_name: title,
            actual: clean_string(obj.get("actual")),
            forecast: clean_string(obj.get("forecast")),
            previous: clean_string(obj.get("previous")),
            date: date_display,
            utc_dt: utc_dt_str,
            deviation: String::new(),
            source: CalendarSource::ForexFactory,
        });
    }
    events
}

pub async fn scrape_forexfactory(
    client: &reqwest::Client,
    debug_data_dir: Option<&Path>,
    cancel: &CancellationToken,
) -> Result<ScrapeOutcome, String> {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(
        USER_AGENT,
        HeaderValue::from_static(
            "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36",
        ),
    );

    let (payload, retries) = get_json_bounded(client, API_URL, headers, &[], cancel)
        .await
        .map_err(|e| format!("Impossibile raggiungere il feed ForexFactory/Faireconomy: {e}"))?;

    if let Some(dir) = debug_data_dir {
        save_debug_json(dir, "ff_api_response", &payload);
    }

    let arr = payload
        .as_array()
        .ok_or_else(|| "Formato ForexFactory inatteso".to_string())?;
    if arr.is_empty() {
        return Err("Il feed ForexFactory ha restituito zero eventi raw".to_string());
    }
    let raw_count = arr.len();
    let events = parse_ff_events(arr);
    if events.is_empty() {
        return Err("Nessun evento ForexFactory valido dopo il parsing".to_string());
    }
    let skipped_count = raw_count.saturating_sub(events.len());
    Ok(ScrapeOutcome {
        events,
        raw_count,
        skipped_count,
        retries,
    })
}
