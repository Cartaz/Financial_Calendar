//! Typed domain models for economic-calendar events.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CalendarSource {
    #[serde(rename = "forexfactory")]
    ForexFactory,
    #[serde(rename = "fxstreet")]
    FxStreet,
}

impl CalendarSource {
    pub const ALL: [Self; 2] = [Self::ForexFactory, Self::FxStreet];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ForexFactory => "forexfactory",
            Self::FxStreet => "fxstreet",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::ForexFactory => "ForexFactory",
            Self::FxStreet => "FXStreet",
        }
    }

    pub fn from_key_with_legacy(key: &str) -> Option<Self> {
        match key {
            "forexfactory" | "ig" => Some(Self::ForexFactory),
            "fxstreet" => Some(Self::FxStreet),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ActiveSource {
    #[serde(rename = "forexfactory")]
    ForexFactory,
    #[serde(rename = "fxstreet")]
    FxStreet,
    #[serde(rename = "combined")]
    Combined,
}

impl ActiveSource {
    pub const ALL: [Self; 3] = [Self::ForexFactory, Self::FxStreet, Self::Combined];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::ForexFactory => "forexfactory",
            Self::FxStreet => "fxstreet",
            Self::Combined => "combined",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::ForexFactory => "ForexFactory",
            Self::FxStreet => "FXStreet",
            Self::Combined => "Tutti",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key {
            "forexfactory" | "ig" => Some(Self::ForexFactory),
            "fxstreet" => Some(Self::FxStreet),
            "combined" => Some(Self::Combined),
            _ => None,
        }
    }

    pub fn underlying(self) -> &'static [CalendarSource] {
        match self {
            Self::ForexFactory => &[CalendarSource::ForexFactory],
            Self::FxStreet => &[CalendarSource::FxStreet],
            Self::Combined => &CalendarSource::ALL,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ImpactLevel {
    #[serde(rename = "HIGH")]
    High,
    #[serde(rename = "MID")]
    Mid,
    #[serde(rename = "LOW")]
    Low,
}

impl ImpactLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "HIGH",
            Self::Mid => "MID",
            Self::Low => "LOW",
        }
    }

    pub fn rank(self) -> u8 {
        match self {
            Self::High => 3,
            Self::Mid => 2,
            Self::Low => 1,
        }
    }

    pub fn from_str_strict(s: &str) -> Option<Self> {
        match s {
            "HIGH" => Some(Self::High),
            "MID" => Some(Self::Mid),
            "LOW" => Some(Self::Low),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataOrigin {
    Empty,
    Cache,
    Network,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuickRange {
    All,
    Today,
    Tomorrow,
    Next24,
    Manual,
}

impl QuickRange {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Today => "today",
            Self::Tomorrow => "tomorrow",
            Self::Next24 => "next24",
            Self::Manual => "manual",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "Tutte le date",
            Self::Today => "Oggi",
            Self::Tomorrow => "Domani",
            Self::Next24 => "Prossime 24 h",
            Self::Manual => "Data specifica",
        }
    }

    pub const DISPLAY_OPTIONS: [Self; 5] = [
        Self::All,
        Self::Today,
        Self::Tomorrow,
        Self::Next24,
        Self::Manual,
    ];
}

impl std::fmt::Display for QuickRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarEvent {
    pub time: String,
    pub country: String,
    pub impact: ImpactLevel,
    pub event_name: String,
    pub actual: String,
    pub forecast: String,
    pub previous: String,
    pub date: String,
    pub utc_dt: String,
    pub deviation: String,
    pub source: CalendarSource,
}
