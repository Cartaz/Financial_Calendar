//! Global application metadata, source constants, columns, and embedded flag assets.

use crate::core::models::ActiveSource;

pub struct AppMeta;

impl AppMeta {
    pub const NAME: &'static str = "financial_calendar";
    pub const DISPLAY_NAME: &'static str = "Calendario Finanziario";
    pub const VERSION: &'static str = "2.1.0";
    pub const ICON_NAME: &'static str = "financial-calendar";
}

pub const PAST_EVENT_CUTOFF_HOURS: i64 = 24;

pub const REGIONS: &[&str] = &[
    "ALL", "EUR", "USA", "JPN", "GBP", "CHF", "CAD", "AUD", "NZD", "CNY",
];

pub const IMPACT_FILTER_OPTIONS: &[&str] = &["ALL", "HIGH", "MID", "LOW"];

pub const AUTO_REFRESH_OPTIONS: &[u32] = &[0, 5, 15, 30, 60];
pub const NOTIFICATION_LEAD_OPTIONS: &[u32] = &[0, 5, 15, 30, 60];

pub const COLUMNS_FOREXFACTORY: &[&str] = &[
    "date",
    "time",
    "country",
    "impact",
    "event_name",
    "actual",
    "forecast",
    "previous",
];

pub const COLUMNS_FXSTREET: &[&str] = &[
    "date",
    "time",
    "country",
    "event_name",
    "impact",
    "actual",
    "deviation",
    "forecast",
    "previous",
];

pub const COLUMNS_COMBINED: &[&str] = &[
    "date",
    "time",
    "country",
    "impact",
    "event_name",
    "source",
    "actual",
    "forecast",
    "previous",
    "deviation",
];

pub fn columns_for(source: ActiveSource) -> &'static [&'static str] {
    match source {
        ActiveSource::ForexFactory => COLUMNS_FOREXFACTORY,
        ActiveSource::FxStreet => COLUMNS_FXSTREET,
        ActiveSource::Combined => COLUMNS_COMBINED,
    }
}

pub fn column_label(key: &str) -> &'static str {
    match key {
        "date" => "Data",
        "time" => "Ora",
        "country" => "Paese",
        "impact" => "Impatto",
        "event_name" => "Evento",
        "source" => "Sorgente",
        "actual" => "Attuale",
        "forecast" => "Previsione",
        "previous" => "Precedente",
        "deviation" => "Dev",
        _ => "",
    }
}

pub fn column_width(key: &str) -> f32 {
    match key {
        "event_name" => 340.0,
        "country" => 95.0,
        "source" => 140.0,
        "time" => 80.0,
        _ => 112.0,
    }
}

pub fn source_label(key: &str) -> &'static str {
    match key {
        "forexfactory" => "ForexFactory",
        "fxstreet" => "FXStreet",
        "combined" => "Tutti",
        _ => "",
    }
}

// Pre-rasterized 22x16 country flags and 7x4 dropdown chevron (plus 2x variants for HiDPI)
// generated at build time
// from `assets/flags/*.svg` without runtime `usvg`/`fontdb` system-font scanning.
include!(concat!(env!("OUT_DIR"), "/prerasterized_assets.rs"));

pub const NOTO_SANS_TTF: &[u8] = include_bytes!("../../assets/fonts/NotoSans.ttf");
pub const APP_ICON_PNG: &[u8] = include_bytes!("../../assets/icons/financial-calendar.png");
