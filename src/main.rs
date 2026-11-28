//! Financial Calendar — Native Rust Dark Neumorphism desktop application.
//! Uses `iced` (`tiny-skia`) with bounded thread pools (2 Tokio + 2 Rayon workers)
//! and system glibc allocator for ultra-low PSS on CachyOS / KDE Plasma Wayland.

use std::path::PathBuf;
use std::time::Instant;

use financial_calendar::core::calendar_view::{ViewRow, sort_rows};
use financial_calendar::core::constants::{APP_ICON_PNG, AppMeta, NOTO_SANS_TTF};
use financial_calendar::core::event_matching::{build_duplicate_groups, event_identity};
use financial_calendar::core::exporters::{render_csv, render_ics};
use financial_calendar::net::forexfactory::parse_ff_events;
use financial_calendar::net::fxstreet::{extract_event_list, parse_fxstreet_events};
use financial_calendar::ui::{AppFlags, FinancialCalendarApp};
use iced::window;
use suite_ui::theme::{ThemeTokens, app_theme};

fn load_window_icon() -> Option<window::Icon> {
    let img = image::load_from_memory(APP_ICON_PNG).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    window::icon::from_rgba(img.into_raw(), w, h).ok()
}

fn run_core_benchmark(root: PathBuf) {
    let ff_text =
        std::fs::read_to_string(root.join("tests/fixtures/forexfactory_api_anonymized.json"))
            .expect("ff fixture");
    let fxs_text =
        std::fs::read_to_string(root.join("tests/fixtures/fxstreet_api_anonymized.json"))
            .expect("fxs fixture");
    let ff_raw: Vec<serde_json::Value> = serde_json::from_str(&ff_text).expect("ff json");
    let fxs_val: serde_json::Value = serde_json::from_str(&fxs_text).expect("fxs json");

    let n = 2000usize;
    let t0 = Instant::now();
    let mut last_events = 0usize;
    let mut last_groups = 0usize;
    let mut last_csv = 0usize;
    let mut last_ics = 0usize;

    for _ in 0..n {
        let mut all_ev = parse_ff_events(&ff_raw);
        let fxs_list = extract_event_list(&fxs_val).unwrap();
        all_ev.extend(parse_fxstreet_events(fxs_list));
        let groups = build_duplicate_groups(&all_ev);
        let rows: Vec<ViewRow> = all_ev
            .iter()
            .map(|e| ViewRow {
                date: e.date.clone(),
                time: e.time.clone(),
                country: e.country.clone(),
                event_name: e.event_name.clone(),
                actual: e.actual.clone(),
                forecast: e.forecast.clone(),
                previous: e.previous.clone(),
                deviation: e.deviation.clone(),
                utc_dt: e.utc_dt.clone(),
                source: e.source,
                impact: e.impact,
                duplicate_group: groups.get(&event_identity(e)).cloned().unwrap_or_default(),
                countdown: String::new(),
                past: false,
                next_high: false,
            })
            .collect();
        let sorted = sort_rows(rows, "actual", true);
        let csv_out = render_csv(&sorted);
        let (ics_out, _) = render_ics(&sorted, None);
        last_events = all_ev.len();
        last_groups = groups.len();
        last_csv = csv_out.len();
        last_ics = ics_out.len();
    }
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "RUST_CORE_PIPELINE_AVG_MS={:.4} (events={}, groups={}, csv_bytes={}, ics_bytes={})",
        elapsed_ms / (n as f64),
        last_events,
        last_groups,
        last_csv,
        last_ics
    );
}

fn main() -> iced::Result {
    // Bound worker thread pools BEFORE iced/tokio/rayon initialize (prevents 36 idle threads on 18-core CPUs!).
    // SAFETY: called at the very start of main() before any secondary threads exist.
    unsafe {
        if std::env::var_os("TOKIO_WORKER_THREADS").is_none() {
            std::env::set_var("TOKIO_WORKER_THREADS", "2");
        }
        if std::env::var_os("RAYON_NUM_THREADS").is_none() {
            std::env::set_var("RAYON_NUM_THREADS", "2");
        }
        if std::env::var_os("MALLOC_ARENA_MAX").is_none() {
            std::env::set_var("MALLOC_ARENA_MAX", "2");
        }
    }

    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--bench-core") {
        let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        run_core_benchmark(root);
        return Ok(());
    }

    let debug = args.iter().any(|a| a == "--debug");
    let no_autostart = args.iter().any(|a| a == "--no-autostart");

    let (init_w, init_h, init_pos) = FinancialCalendarApp::initial_window_bounds();
    let window_settings = window::Settings {
        size: iced::Size::new(init_w, init_h),
        min_size: Some(iced::Size::new(820.0, 560.0)),
        position: init_pos,
        icon: load_window_icon(),
        exit_on_close_request: false,
        platform_specific: window::settings::PlatformSpecific {
            application_id: AppMeta::NAME.to_string(),
            ..Default::default()
        },
        ..Default::default()
    };

    iced::application(
        |_state: &FinancialCalendarApp| AppMeta::DISPLAY_NAME.to_string(),
        FinancialCalendarApp::update,
        FinancialCalendarApp::view,
    )
    .subscription(FinancialCalendarApp::subscription)
    .theme(|_| app_theme())
    .font(NOTO_SANS_TTF)
    .default_font(iced::Font::with_name(ThemeTokens::FONT_NAME))
    .settings(iced::Settings {
        default_text_size: iced::Pixels(13.0),
        default_font: iced::Font::with_name(ThemeTokens::FONT_NAME),
        ..Default::default()
    })
    .window(window_settings)
    .run_with(move || {
        FinancialCalendarApp::new(AppFlags {
            debug,
            autostart: !no_autostart,
        })
    })
}
