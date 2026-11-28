//! Global application metadata, source constants, columns, and embedded flag assets.

use crate::core::models::ActiveSource;

pub struct AppMeta;

impl AppMeta {
    pub const NAME: &'static str = "financial_calendar";
    pub const DISPLAY_NAME: &'static str = "Calendario Finanziario";
    pub const VERSION: &'static str = "2.0.0";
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

/// Embedded SVG bytes for all 39 country flags (zero runtime filesystem I/O).
pub fn flag_svg_bytes(country: &str) -> Option<&'static [u8]> {
    match country {
        "USA" => Some(include_bytes!("../../assets/flags/us.svg")),
        "EUR" => Some(include_bytes!("../../assets/flags/eu.svg")),
        "JPN" => Some(include_bytes!("../../assets/flags/jp.svg")),
        "GBP" => Some(include_bytes!("../../assets/flags/gb.svg")),
        "CHF" => Some(include_bytes!("../../assets/flags/ch.svg")),
        "CAD" => Some(include_bytes!("../../assets/flags/ca.svg")),
        "AUD" => Some(include_bytes!("../../assets/flags/au.svg")),
        "NZD" => Some(include_bytes!("../../assets/flags/nz.svg")),
        "CNY" => Some(include_bytes!("../../assets/flags/cn.svg")),
        "KRW" => Some(include_bytes!("../../assets/flags/kr.svg")),
        "SGD" => Some(include_bytes!("../../assets/flags/sg.svg")),
        "HKD" => Some(include_bytes!("../../assets/flags/hk.svg")),
        "TWD" => Some(include_bytes!("../../assets/flags/tw.svg")),
        "MXN" => Some(include_bytes!("../../assets/flags/mx.svg")),
        "BRL" => Some(include_bytes!("../../assets/flags/br.svg")),
        "ZAR" => Some(include_bytes!("../../assets/flags/za.svg")),
        "SEK" => Some(include_bytes!("../../assets/flags/se.svg")),
        "NOK" => Some(include_bytes!("../../assets/flags/no.svg")),
        "DKK" => Some(include_bytes!("../../assets/flags/dk.svg")),
        "PLN" => Some(include_bytes!("../../assets/flags/pl.svg")),
        "CZK" => Some(include_bytes!("../../assets/flags/cz.svg")),
        "HUF" => Some(include_bytes!("../../assets/flags/hu.svg")),
        "TRY" => Some(include_bytes!("../../assets/flags/tr.svg")),
        "RUB" => Some(include_bytes!("../../assets/flags/ru.svg")),
        "THB" => Some(include_bytes!("../../assets/flags/th.svg")),
        "MYR" => Some(include_bytes!("../../assets/flags/my.svg")),
        "IDN" => Some(include_bytes!("../../assets/flags/id.svg")),
        "PHP" => Some(include_bytes!("../../assets/flags/ph.svg")),
        "INR" => Some(include_bytes!("../../assets/flags/in.svg")),
        "ILS" => Some(include_bytes!("../../assets/flags/il.svg")),
        "SAR" => Some(include_bytes!("../../assets/flags/sa.svg")),
        "AED" => Some(include_bytes!("../../assets/flags/ae.svg")),
        "ARS" => Some(include_bytes!("../../assets/flags/ar.svg")),
        "CLP" => Some(include_bytes!("../../assets/flags/cl.svg")),
        "COP" => Some(include_bytes!("../../assets/flags/co.svg")),
        "EGP" => Some(include_bytes!("../../assets/flags/eg.svg")),
        "QAR" => Some(include_bytes!("../../assets/flags/qa.svg")),
        "RON" => Some(include_bytes!("../../assets/flags/ro.svg")),
        _ => None,
    }
}

pub const NOTO_SANS_TTF: &[u8] = include_bytes!("../../assets/fonts/NotoSans.ttf");
pub const APP_ICON_PNG: &[u8] = include_bytes!("../../assets/icons/financial-calendar.png");
