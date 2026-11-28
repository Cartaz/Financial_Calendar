//! Full parity test suite porting all critical edge cases from Python `tests/`.

use std::fs;
use std::path::PathBuf;

use financial_calendar::core::cache::CalendarCache;
use financial_calendar::core::calendar_view::{ViewRow, sort_rows};
use financial_calendar::core::event_matching::{
    build_duplicate_groups, event_identity, events_probably_duplicate,
};
use financial_calendar::core::exporters::{
    csv_text, fold_ics_line, render_csv, render_ics, write_export,
};
use financial_calendar::core::models::{CalendarEvent, CalendarSource, ImpactLevel};
use financial_calendar::core::notification_policy::NotificationPolicy;
use financial_calendar::core::settings::SettingsStore;
use financial_calendar::core::timezones::{format_utc_python_iso, resolve_timezone, try_parse_utc};
use financial_calendar::net::forexfactory::parse_ff_events;
use financial_calendar::net::fxstreet::{extract_event_list, parse_fxstreet_events};
use jiff::{SignedDuration, Timestamp};
use sha2::{Digest, Sha256};

fn row_with_actual(actual: &str, name: &str) -> ViewRow {
    ViewRow {
        date: "21/08/2026".into(),
        time: "14:30".into(),
        country: "USA".into(),
        event_name: name.into(),
        actual: actual.into(),
        forecast: String::new(),
        previous: String::new(),
        deviation: String::new(),
        utc_dt: "2026-08-21T12:30:00+00:00".into(),
        source: CalendarSource::ForexFactory,
        impact: ImpactLevel::High,
        duplicate_group: String::new(),
        countdown: String::new(),
        past: false,
        next_high: false,
    }
}

#[test]
fn test_economic_values_sort_by_signed_magnitude() {
    let vals = [
        "0.3%", "0.25%", "", "-0.5%", "-1.2%", "1.0%", "10K", "9.5K", "-0.1%",
    ];
    let rows: Vec<ViewRow> = vals
        .iter()
        .enumerate()
        .map(|(i, v)| row_with_actual(v, &i.to_string()))
        .collect();

    let asc: Vec<String> = sort_rows(rows.clone(), "actual", false)
        .into_iter()
        .map(|r| r.actual)
        .collect();
    assert_eq!(
        asc,
        vec![
            "-1.2%", "-0.5%", "-0.1%", "0.25%", "0.3%", "1.0%", "9.5K", "10K", ""
        ]
    );

    let desc: Vec<String> = sort_rows(rows, "actual", true)
        .into_iter()
        .map(|r| r.actual)
        .collect();
    assert_eq!(&desc[..3], &["10K", "9.5K", "1.0%"]);
    assert_eq!(desc.last().unwrap(), "");
}

#[test]
fn test_magnitude_suffixes_and_scientific_and_unit_words() {
    let rows: Vec<ViewRow> = ["1.2M", "950K", "1,250K"]
        .iter()
        .map(|v| row_with_actual(v, "x"))
        .collect();
    let asc: Vec<String> = sort_rows(rows, "actual", false)
        .into_iter()
        .map(|r| r.actual)
        .collect();
    assert_eq!(asc, vec!["950K", "1.2M", "1,250K"]);

    let sci: Vec<ViewRow> = ["1.2", "5e-05", "-$1.2B", "$900M", "-1.5e-3"]
        .iter()
        .map(|v| row_with_actual(v, "x"))
        .collect();
    let sci_asc: Vec<String> = sort_rows(sci, "actual", false)
        .into_iter()
        .map(|r| r.actual)
        .collect();
    assert_eq!(sci_asc, vec!["-$1.2B", "-1.5e-3", "5e-05", "1.2", "$900M"]);

    let units: Vec<ViewRow> = ["25bps", "1.2M", "\u{2212}0.5%", "3Bcf", "0.1%"]
        .iter()
        .map(|v| row_with_actual(v, "x"))
        .collect();
    let units_asc: Vec<String> = sort_rows(units, "actual", false)
        .into_iter()
        .map(|r| r.actual)
        .collect();
    assert_eq!(
        units_asc,
        vec!["\u{2212}0.5%", "0.1%", "3Bcf", "25bps", "1.2M"]
    );
}

#[test]
fn test_natural_text_sort() {
    let rows: Vec<ViewRow> = [10, 2, 1]
        .iter()
        .map(|i| row_with_actual("", &format!("Event {i}")))
        .collect();
    let asc: Vec<String> = sort_rows(rows, "event_name", false)
        .into_iter()
        .map(|r| r.event_name)
        .collect();
    assert_eq!(asc, vec!["Event 1", "Event 2", "Event 10"]);
}

#[test]
fn test_csv_formula_injection_and_economic_numbers() {
    assert_eq!(csv_text("-0.5%"), "-0.5%");
    assert_eq!(csv_text("-1.2K"), "-1.2K");
    assert_eq!(csv_text("+0.3%"), "+0.3%");
    assert_eq!(csv_text("=SUM(A1:A2)"), "'=SUM(A1:A2)");
    assert_eq!(csv_text("+cmd|' /C calc'!A0"), "'+cmd|' /C calc'!A0");
    assert_eq!(csv_text("@evil"), "'@evil");
    assert_eq!(csv_text("\t123"), "'\t123");
}

#[test]
fn test_ics_legacy_uid_and_folding_and_escaping() {
    let mut row = row_with_actual("", "Payrolls, Employment; Report");
    row.forecast = "120K".into();
    row.previous = "110K".into();
    row.duplicate_group = "D1".into();

    let csv_out = render_csv(&[row.clone()]);
    assert!(csv_out.starts_with("source,date,time,country,impact,event_name"));
    assert!(csv_out.contains("\"Payrolls, Employment; Report\""));
    assert!(csv_out.contains(",D1\n"));

    let stamp = try_parse_utc("2026-08-21T10:00:00+00:00").unwrap();
    let (ics_out, written) = render_ics(&[row.clone()], Some(stamp));
    assert_eq!(written, 1);
    assert!(ics_out.contains("BEGIN:VCALENDAR\r\n"));
    assert!(ics_out.contains("DTSTAMP:20260821T100000Z\r\n"));
    assert!(ics_out.contains("DTSTART:20260821T123000Z\r\n"));
    assert!(ics_out.contains("DURATION:PT15M\r\n"));
    assert!(ics_out.contains("SUMMARY:Payrolls\\, Employment\\; Report\r\n"));
    assert!(ics_out.contains("X-FINANCIAL-CALENDAR-DUPLICATE-GROUP:D1\r\n"));
    assert!(ics_out.ends_with("END:VCALENDAR\r\n"));

    // Exact Python legacy UID parity ("forexfactory" -> "ig", "+00:00" format)
    let stable = "ig|2026-08-21T12:30:00+00:00|USA|Payrolls, Employment; Report";
    let digest = Sha256::digest(stable.as_bytes());
    let expected_hex: String = digest[..16].iter().map(|b| format!("{b:02x}")).collect();
    assert!(ics_out.contains(&format!("UID:{expected_hex}@financial-calendar\r\n")));

    // 75-byte UTF-8 folding
    let long = format!("SUMMARY:{}", "àèìòù".repeat(20));
    let parts = fold_ics_line(&long);
    assert!(parts.len() > 1);
    assert!(parts.iter().all(|p| p.len() <= 75));
    assert!(parts[1..].iter().all(|p| p.starts_with(' ')));

    // Atomic export write
    let dir = tempfile::tempdir().unwrap();
    let dst = dir.path().join("calendar.csv");
    assert_eq!(write_export(&dst, "csv", &[row]).unwrap(), 1);
    assert!(dst.exists());
}

#[test]
fn test_duplicate_matching_and_notification_dedup() {
    let now = Timestamp::now();
    let target = now + SignedDuration::from_mins(4);
    let utc = format_utc_python_iso(target);

    let make = |source, name: &str| CalendarEvent {
        time: "12:00".into(),
        country: "USA".into(),
        impact: ImpactLevel::High,
        event_name: name.into(),
        actual: String::new(),
        forecast: "120K".into(),
        previous: "110K".into(),
        date: "21/08/2026".into(),
        utc_dt: utc.clone(),
        deviation: String::new(),
        source,
    };

    let left = make(CalendarSource::ForexFactory, "US Nonfarm Payrolls");
    let right = make(CalendarSource::FxStreet, "Nonfarm Payrolls");
    let unrelated = make(CalendarSource::FxStreet, "Core CPI");

    assert!(events_probably_duplicate(&left, &right));
    assert!(!events_probably_duplicate(&left, &unrelated));

    let groups = build_duplicate_groups(&[left.clone(), right.clone(), unrelated.clone()]);
    assert_eq!(
        groups.get(&event_identity(&left)).map(String::as_str),
        Some("D1")
    );
    assert_eq!(
        groups.get(&event_identity(&right)).map(String::as_str),
        Some("D1")
    );
    assert!(!groups.contains_key(&event_identity(&unrelated)));

    let mut policy = NotificationPolicy::default();
    let first = policy.due_events(&[left.clone(), right.clone()], 5, Some(now), true);
    let second = policy.due_events(&[left, right], 5, Some(now), true);
    assert_eq!(first.len(), 1);
    assert!(second.is_empty());
}

#[test]
fn test_legacy_ig_settings_and_cache_migration() {
    let dir = tempfile::tempdir().unwrap();
    let settings_file = dir.path().join("settings.json");
    fs::write(
        &settings_file,
        r#"{
            "active_source": "ig",
            "ig_selected_region": "USA",
            "ig_selected_impact": "HIGH",
            "ig_sort_key": "impact",
            "ig_sort_direction": "desc",
            "ig_column_order": [1, 0, 2, 3, 4, 5, 6, 7]
        }"#,
    )
    .unwrap();

    let mut store = SettingsStore::new(settings_file.clone());
    store.load();
    assert_eq!(store.data.active_source, "forexfactory");
    assert_eq!(store.data.forexfactory_selected_region, "USA");
    assert_eq!(store.data.forexfactory_selected_impact, "HIGH");
    assert_eq!(store.data.forexfactory_sort_key, "impact");
    assert_eq!(store.data.forexfactory_sort_direction, "desc");
    assert_eq!(&store.data.forexfactory_column_order[..2], &[1, 0]);
    store.save().unwrap();
    let saved = fs::read_to_string(&settings_file).unwrap();
    assert!(!saved.contains("ig_"));

    // Legacy cache migration
    let legacy = dir.path().join("calendar_ig.json");
    fs::write(
        &legacy,
        r#"{"version":1,"source":"ig","refreshed_at":"2026-08-21T10:30:00+00:00","events":[{"time":"12:30","country":"USA","impact":"HIGH","event_name":"Nonfarm Payrolls","actual":"","forecast":"120K","previous":"110K","date":"21/08/2026","utc_dt":"2026-08-21T12:30:00+00:00","deviation":"","source":"ig"}]}"#,
    )
    .unwrap();

    let cache = CalendarCache::new(dir.path().to_path_buf());
    let snap = cache.load(CalendarSource::ForexFactory).unwrap();
    assert_eq!(snap.events[0].source, CalendarSource::ForexFactory);
    cache
        .save(
            CalendarSource::ForexFactory,
            &snap.events,
            &snap.refreshed_at,
        )
        .unwrap();
    assert!(!legacy.exists());
    assert!(dir.path().join("calendar_forexfactory.json").exists());
}

#[test]
fn test_timezones_and_real_fixtures() {
    assert!(resolve_timezone("UTC").is_ok());
    assert!(resolve_timezone("Europe/Rome").is_ok());
    assert!(resolve_timezone("UTC+02:00").is_ok());
    assert!(resolve_timezone("UTC-14:00").is_ok());
    assert!(resolve_timezone("UTC+14:01").is_err());
    assert!(resolve_timezone("Invalid/Zone").is_err());
    assert!(try_parse_utc("2026-08-21T12:30:00").is_none()); // naive rejected!

    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let ff_raw: Vec<serde_json::Value> = serde_json::from_str(
        &fs::read_to_string(root.join("tests/fixtures/forexfactory_api_anonymized.json")).unwrap(),
    )
    .unwrap();
    let fxs_val: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(root.join("tests/fixtures/fxstreet_api_anonymized.json")).unwrap(),
    )
    .unwrap();

    let ff = parse_ff_events(&ff_raw);
    let fxs = parse_fxstreet_events(extract_event_list(&fxs_val).unwrap());
    assert!(!ff.is_empty());
    assert!(!fxs.is_empty());
}

#[test]
fn test_cycle1_regression_invariants() {
    use financial_calendar::core::calendar_view::{
        SourceState, build_calendar_view, countdown, filter_source_events,
    };
    use financial_calendar::core::models::{ActiveSource, DataOrigin, QuickRange};
    use financial_calendar::core::settings::{UserSettings, normalize_selected_date};
    use std::collections::HashMap;

    // 1. Subsecond 15-min duplicate window (P0 #1)
    let make_at = |src, utc: &str, name: &str| CalendarEvent {
        time: "12:00".into(),
        country: "USA".into(),
        impact: ImpactLevel::High,
        event_name: name.into(),
        actual: String::new(),
        forecast: String::new(),
        previous: String::new(),
        date: "21/08/2026".into(),
        utc_dt: utc.into(),
        deviation: String::new(),
        source: src,
    };
    let a = make_at(
        CalendarSource::ForexFactory,
        "2026-08-21T12:00:00.900+00:00",
        "Großhandel Index",
    );
    let b = make_at(
        CalendarSource::FxStreet,
        "2026-08-21T12:15:00.100+00:00",
        "Grosshandel Index",
    );
    assert!(events_probably_duplicate(&a, &b));

    // 2. Timestamp year < 1 overflow rejected (P0 #2)
    assert!(try_parse_utc("0001-01-01T00:00:00+14:00").is_none());
    let dir = tempfile::tempdir().unwrap();
    let cache = CalendarCache::new(dir.path().to_path_buf());
    assert!(
        cache
            .save(
                CalendarSource::ForexFactory,
                std::slice::from_ref(&a),
                "0001-01-01T00:00:00+14:00"
            )
            .is_err()
    );

    // 3. Cache missing "impact" defaults to LOW, explicit invalid impact rejected (P1 #6)
    fs::write(
        dir.path().join("calendar_forexfactory.json"),
        r#"{"version":1,"source":"forexfactory","refreshed_at":"2026-08-21T10:00:00+00:00","events":[{"event_name":"No Impact Key","utc_dt":"2026-08-21T12:00:00+00:00"}]}"#,
    )
    .unwrap();
    let snap = cache.load(CalendarSource::ForexFactory).unwrap();
    assert_eq!(snap.events[0].impact, ImpactLevel::Low);

    // 4. Strict YYYY-MM-DD date validation (P1 #5)
    assert!(normalize_selected_date("2026-08-24T12:30:00").is_err());
    assert!(normalize_selected_date("0000-01-01").is_err());
    assert_eq!(normalize_selected_date("2026-08-24").unwrap(), "2026-08-24");

    // 5. SettingsStore::update_and_save validates & rolls back (P1 #7)
    let mut store = SettingsStore::new(dir.path().join("settings.json"));
    assert!(
        store
            .update_and_save(|s| {
                s.auto_refresh_minutes = 7;
                Ok(())
            })
            .is_err()
    );
    assert_eq!(store.data.auto_refresh_minutes, 15);
    assert!(
        store
            .update_and_save(|s| {
                s.window_geometry = "x".repeat(20_000);
                Ok(())
            })
            .is_err()
    );
    assert!(store.data.window_geometry.is_empty());

    // 6. countdown(NaN), DST Europe/Rome, QuickRange::All ignoring stale selected_date
    assert_eq!(countdown(f64::NAN), "");
    assert_eq!(countdown(-5.0), "");
    let tz_rome = resolve_timezone("Europe/Rome").unwrap();
    let now = try_parse_utc("2026-03-28T20:00:00+00:00").unwrap();
    let winter = make_at(
        CalendarSource::ForexFactory,
        "2026-03-29T00:30:00+00:00",
        "Before DST",
    );
    let summer = make_at(
        CalendarSource::ForexFactory,
        "2026-03-29T02:30:00+00:00",
        "After DST",
    );
    let converted = filter_source_events(&[winter, summer], "ALL", "ALL", "", &tz_rome, now);
    assert_eq!(converted[0].time, "01:30"); // UTC+1
    assert_eq!(converted[1].time, "04:30"); // UTC+2

    let mut sources = HashMap::new();
    sources.insert(
        CalendarSource::ForexFactory,
        SourceState {
            events: vec![a],
            origin: DataOrigin::Network,
            last_refresh: "2026-08-21T11:55:00+00:00".into(),
            error: String::new(),
            refreshing: false,
        },
    );
    let settings = UserSettings {
        selected_date: "2020-01-01".into(),
        active_source: ActiveSource::ForexFactory.as_str().into(),
        ..Default::default()
    };
    let view = build_calendar_view(
        &sources,
        &settings,
        "grosshandel",
        QuickRange::All,
        Some(try_parse_utc("2026-08-21T11:55:00+00:00").unwrap()),
    );
    assert_eq!(view.rows.len(), 1);
    assert!(view.rows[0].next_high);

    // 7. ICS skips invalid timestamps and counts accurately
    let bad = row_with_actual("", "Bad Timestamp");
    let mut bad_mut = bad.clone();
    bad_mut.utc_dt = "not-a-date".into();
    let (_ics, count) = render_ics(&[bad_mut], None);
    assert_eq!(count, 0);
}

#[test]
fn test_cycle2_http_cancel_and_discard_metrics() {
    use financial_calendar::net::ScrapeOutcome;
    use financial_calendar::net::http::{HttpError, build_http_client, get_json_bounded};
    use reqwest::header::HeaderMap;
    use tokio_util::sync::CancellationToken;

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    rt.block_on(async {
        let client = build_http_client().unwrap();
        let cancel = CancellationToken::new();
        cancel.cancel();
        let err = get_json_bounded(
            &client,
            "http://127.0.0.1:1/",
            HeaderMap::new(),
            &[],
            &cancel,
        )
        .await
        .unwrap_err();
        assert!(matches!(err, HttpError::Cancelled));
    });

    let high_discard = ScrapeOutcome {
        events: Vec::new(),
        raw_count: 10,
        skipped_count: 2,
        retries: 0,
    };
    assert!(high_discard.high_discard_warning("FXStreet").is_some());

    let low_discard = ScrapeOutcome {
        events: Vec::new(),
        raw_count: 10,
        skipped_count: 1,
        retries: 0,
    };
    assert!(low_discard.high_discard_warning("FXStreet").is_none());
}
