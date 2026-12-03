//! Pixel-exact Dark Neumorphism UI matching `ui/qml/Main.qml` and components.

mod neumorphic;
mod styles;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use iced::alignment::{Horizontal, Vertical};
use iced::keyboard::{self, Key, Modifiers};
use iced::widget::{
    Column, Container, Row, Scrollable, Space, button, column, container, mouse_area, opaque,
    pick_list, row, scrollable, stack, svg, text, text_input, tooltip,
};
use iced::{
    Alignment, Background, Border, Color, Element, Font, Length, Padding, Pixels, Point, Size,
    Subscription, Task, event, window,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use suite_dbus::{DesktopNotifier, save_file_dialog};
use suite_platform::{LogBuffer, XdgPaths};
use suite_ui::theme::ThemeTokens;
use suite_ui::window_root;
use tokio_util::sync::CancellationToken;

use self::neumorphic::{NeuKind, NeuSurface, neu_inset, neu_raised_soft, neu_raised_strong};

/// Crisp 7x4 chevron SVG matching `NeuComboBox.qml`'s `"⌄"` indicator in `Theme.muted` (`#878787`).
const CHEVRON_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 7 4"><path d="M0.7 0.7 L3.5 3.2 L6.3 0.7" fill="none" stroke="#878787" stroke-width="1.15" stroke-linecap="round" stroke-linejoin="round"/></svg>"##;

/// Exact Qt `QFontMetrics` integer line heights for Noto Sans so every row, header,
/// control, and modal lands on exact integer pixel coordinates matching `Main.qml`.
const LH_23: text::LineHeight = text::LineHeight::Absolute(Pixels(32.0));
const LH_22: text::LineHeight = text::LineHeight::Absolute(Pixels(30.0));
const LH_13: text::LineHeight = text::LineHeight::Absolute(Pixels(18.0));
const LH_12: text::LineHeight = text::LineHeight::Absolute(Pixels(17.0));
const LH_11: text::LineHeight = text::LineHeight::Absolute(Pixels(15.0));
const LH_10: text::LineHeight = text::LineHeight::Absolute(Pixels(14.0));

/// Qt Quick `Popup { modal: true }` overlay dim color measured from PySide6 6.11 (`rgba(40,40,42,0.50)`).
const MODAL_BACKDROP: Color = Color::from_rgba(40.0 / 255.0, 40.0 / 255.0, 42.0 / 255.0, 0.50);

use crate::core::cache::CalendarCache;
use crate::core::calendar_view::{CalendarView, SourceState, ViewRow, build_calendar_view};
use crate::core::constants::{
    AUTO_REFRESH_OPTIONS, AppMeta, IMPACT_FILTER_OPTIONS, NOTIFICATION_LEAD_OPTIONS, REGIONS,
    column_label, column_width, columns_for, flag_svg_bytes,
};
use crate::core::event_matching::{EventIdentity, event_identity};
use crate::core::exporters::write_export;
use crate::core::models::{
    ActiveSource, CalendarEvent, CalendarSource, DataOrigin, ImpactLevel, QuickRange,
};
use crate::core::notification_policy::NotificationPolicy;
use crate::core::settings::{SettingsStore, normalize_selected_date};
use crate::core::timezones::{format_utc_python_iso, resolve_timezone, validate_timezone};
use crate::net::ScrapeOutcome;
use crate::net::forexfactory::scrape_forexfactory;
use crate::net::fxstreet::scrape_fxstreet;
use crate::net::http::build_http_client;

#[derive(Debug, Clone)]
pub struct AppFlags {
    pub debug: bool,
    pub autostart: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedGeometry {
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    maximized: bool,
}

#[derive(Debug, Clone)]
pub enum Message {
    // Actions
    RefreshSource(ActiveSource),
    RefreshCompleted {
        source: CalendarSource,
        result: Result<ScrapeOutcome, String>,
    },
    SelectSource(ActiveSource),
    SetRegion(String),
    SetImpact(String),
    SetQuickRange(QuickRange),
    SearchEdited(String),
    SearchDebounceFired(u64),
    SortColumn {
        index: usize,
        shown: Vec<&'static str>,
    },
    MoveColumn {
        old: usize,
        new: usize,
        shown: Vec<&'static str>,
    },
    FocusHeader(usize),
    HeaderDragStart(usize),
    HeaderHover(usize),
    HeaderDragEnd,
    SelectRow(usize),
    ToggleLogs,
    CopyLogs,
    OpenSettings,
    CloseSettings,
    SettingsTzChanged(String),
    SettingsTzCommit,
    SettingsDateChanged(String),
    SettingsDateCommit,
    SetAutoRefresh(u32),
    SetNotificationLead(u32),
    ExportClicked(&'static str),
    ExportPathChosen {
        format: &'static str,
        path: Option<PathBuf>,
    },
    // Timers & lifecycle
    ClockTick,
    AutoRefreshTick,
    NotificationTick,
    NotificationDelivered(CalendarEvent, bool),
    ToastExpired(u64),
    WindowEvent(window::Id, window::Event),
    GeometrySettled(u64),
    KeyboardShortcut(Key, Modifiers),
    SignalQuit,
    Quit,
}

pub struct FinancialCalendarApp {
    xdg: XdgPaths,
    debug: bool,
    settings: SettingsStore,
    cache: CalendarCache,
    http_client: reqwest::Client,
    notifier: DesktopNotifier,
    notification_policy: NotificationPolicy,
    in_flight_notifications: HashSet<EventIdentity>,
    cancel: CancellationToken,
    logs: LogBuffer,

    sources: HashMap<CalendarSource, SourceState>,
    search_input: String,
    active_search: String,
    search_seq: u64,
    quick_range: QuickRange,
    view: CalendarView,

    selected_row: Option<usize>,
    focused_header: Option<usize>,
    dragging_header: Option<usize>,
    drag_target_header: Option<usize>,

    show_logs: bool,
    show_settings: bool,
    settings_tz_draft: String,
    settings_date_draft: String,

    exporting: bool,
    pending_export_rows: Option<Vec<ViewRow>>,
    feedback: String,
    feedback_seq: u64,

    // Window geometry tracking with 250ms settle debounce (exact match to ui/window.py)
    window_id: Option<window::Id>,
    window_size: Size,
    window_pos: Point,
    normal_geom: SavedGeometry,
    pending_geom: Option<SavedGeometry>,
    geom_seq: u64,
    maximized: bool,
    shutting_down: bool,

    // Embedded SVG handles cache (zero per-frame re-parsing)
    flag_handles: HashMap<&'static str, svg::Handle>,
    chevron_handle: svg::Handle,
    #[allow(dead_code)]
    started_at: Instant,
}

impl FinancialCalendarApp {
    pub fn initial_window_bounds() -> (f32, f32, window::Position) {
        let xdg = XdgPaths::for_app(AppMeta::NAME);
        let mut store = SettingsStore::new(xdg.config_dir.join("settings.json"));
        store.load();
        if let Some(geom) = parse_saved_geometry(&store.data.window_geometry) {
            let w = geom.width.clamp(820, 3840) as f32;
            let h = geom.height.clamp(560, 2160) as f32;
            let pos = if geom.x == 0 && geom.y == 0 {
                window::Position::Default
            } else {
                window::Position::Specific(Point::new(geom.x as f32, geom.y as f32))
            };
            return (w, h, pos);
        }
        (1360.0, 820.0, window::Position::Default)
    }

    pub fn new(flags: AppFlags) -> (Self, Task<Message>) {
        let xdg = XdgPaths::for_app(AppMeta::NAME);
        let _ = xdg.ensure_config_and_data();

        let logs = LogBuffer::new(250);
        logs.info(format!(
            "Avvio {} v{} (Rust nativo)",
            AppMeta::DISPLAY_NAME,
            AppMeta::VERSION
        ));

        let mut settings = SettingsStore::new(xdg.config_dir.join("settings.json"));
        settings.load();

        let cache = CalendarCache::new(xdg.data_dir.clone());
        let mut sources = HashMap::new();
        for src in CalendarSource::ALL {
            let mut st = SourceState::default();
            if let Some(snap) = cache.load(src) {
                logs.info(format!(
                    "Cache {} caricata: {} eventi",
                    src.as_str(),
                    snap.events.len()
                ));
                st.events = snap.events;
                st.origin = DataOrigin::Cache;
                st.last_refresh = snap.refreshed_at;
            }
            sources.insert(src, st);
        }

        let quick_range = if settings.data.selected_date.is_empty() {
            QuickRange::All
        } else {
            QuickRange::Manual
        };

        let view = build_calendar_view(&sources, &settings.data, "", quick_range, None);

        let initial_geom =
            parse_saved_geometry(&settings.data.window_geometry).unwrap_or(SavedGeometry {
                x: 0,
                y: 0,
                width: 1360,
                height: 820,
                maximized: false,
            });
        let maximized = initial_geom.maximized;
        let window_size = Size::new(
            initial_geom.width.max(820) as f32,
            initial_geom.height.max(560) as f32,
        );
        let window_pos = Point::new(initial_geom.x as f32, initial_geom.y as f32);

        let http_client = build_http_client().expect("HTTP client initialization");
        let notifier = DesktopNotifier::new(AppMeta::DISPLAY_NAME, AppMeta::ICON_NAME);

        let settings_tz_draft = settings.data.timezone_name.clone();
        let settings_date_draft = settings.data.selected_date.clone();

        let mut app = Self {
            xdg,
            debug: flags.debug,
            settings,
            cache,
            http_client,
            notifier,
            notification_policy: NotificationPolicy::default(),
            in_flight_notifications: HashSet::new(),
            cancel: CancellationToken::new(),
            logs,
            sources,
            search_input: String::new(),
            active_search: String::new(),
            search_seq: 0,
            quick_range,
            view,
            selected_row: None,
            focused_header: None,
            dragging_header: None,
            drag_target_header: None,
            show_logs: false,
            show_settings: false,
            settings_tz_draft,
            settings_date_draft,
            exporting: false,
            pending_export_rows: None,
            feedback: String::new(),
            feedback_seq: 0,
            window_id: None,
            window_size,
            window_pos,
            normal_geom: initial_geom,
            pending_geom: None,
            geom_seq: 0,
            maximized,
            shutting_down: false,
            flag_handles: {
                let mut map = HashMap::new();
                for code in [
                    "USA", "EUR", "JPN", "GBP", "CHF", "CAD", "AUD", "NZD", "CNY", "KRW", "SGD",
                    "HKD", "TWD", "MXN", "BRL", "ZAR", "SEK", "NOK", "DKK", "PLN", "CZK", "HUF",
                    "TRY", "RUB", "THB", "MYR", "IDN", "PHP", "INR", "ILS", "SAR", "AED", "ARS",
                    "CLP", "COP", "EGP", "QAR", "RON",
                ] {
                    if let Some(bytes) = flag_svg_bytes(code) {
                        map.insert(code, svg::Handle::from_memory(bytes));
                    }
                }
                map
            },
            chevron_handle: svg::Handle::from_memory(CHEVRON_SVG),
            started_at: Instant::now(),
        };

        let mut tasks = Vec::new();
        if flags.autostart {
            tasks.push(app.trigger_refresh(ActiveSource::Combined));
            tasks.push(app.check_notifications());
        }
        (app, Task::batch(tasks))
    }

    fn rebuild_view(&mut self) {
        self.view = build_calendar_view(
            &self.sources,
            &self.settings.data,
            &self.active_search,
            self.quick_range,
            None,
        );
        if let Some(sel) = self.selected_row
            && sel >= self.view.rows.len()
        {
            self.selected_row = None;
        }
    }

    fn show_feedback(&mut self, msg: impl Into<String>) -> Task<Message> {
        self.feedback = msg.into();
        self.feedback_seq = self.feedback_seq.wrapping_add(1);
        let seq = self.feedback_seq;
        Task::perform(
            async move {
                tokio::time::sleep(Duration::from_secs(8)).await;
                seq
            },
            Message::ToastExpired,
        )
    }

    fn trigger_refresh(&mut self, target: ActiveSource) -> Task<Message> {
        if self.shutting_down {
            return Task::none();
        }
        let mut tasks = Vec::new();
        for &src in target.underlying() {
            let st = self.sources.entry(src).or_default();
            if st.refreshing {
                continue;
            }
            st.refreshing = true;
            self.logs.info(format!("{}: avvio refresh", src.as_str()));

            let client = self.http_client.clone();
            let cancel = self.cancel.clone();
            let debug_dir = self.debug.then(|| self.xdg.data_dir.clone());

            tasks.push(Task::perform(
                async move {
                    let result = match src {
                        CalendarSource::ForexFactory => {
                            scrape_forexfactory(&client, debug_dir.as_deref(), &cancel).await
                        }
                        CalendarSource::FxStreet => {
                            scrape_fxstreet(&client, debug_dir.as_deref(), &cancel).await
                        }
                    };
                    (src, result)
                },
                |(source, result)| Message::RefreshCompleted { source, result },
            ));
        }
        self.rebuild_view();
        Task::batch(tasks)
    }

    fn check_notifications(&mut self) -> Task<Message> {
        let lead = self.settings.data.high_notification_minutes;
        if lead == 0 || self.shutting_down {
            return Task::none();
        }
        let zone = resolve_timezone(&self.settings.data.timezone_name)
            .or_else(|_| resolve_timezone("local"))
            .unwrap_or(TimeZone::UTC);

        let now = Timestamp::now();
        let mut all_high = Vec::new();
        for src in CalendarSource::ALL {
            if let Some(st) = self.sources.get(&src) {
                all_high.extend(crate::core::calendar_view::filter_source_events(
                    &st.events,
                    "ALL",
                    "HIGH",
                    "",
                    &TimeZone::UTC,
                    now,
                ));
            }
        }

        let due = self
            .notification_policy
            .due_events(&all_high, lead, Some(now), false);

        let mut tasks = Vec::new();
        for item in due {
            let id = event_identity(&item.event);
            if !self.in_flight_notifications.insert(id) {
                continue;
            }
            let z = item.event_ts.to_zoned(zone.clone());
            let title = format!("Evento HIGH tra {} min", item.remaining_minutes);
            let body = format!(
                "{} · {} · {:02}:{:02}",
                item.event.country,
                item.event.event_name,
                z.hour(),
                z.minute()
            );
            let notifier = self.notifier.clone();
            let ev = item.event;
            tasks.push(Task::perform(
                async move {
                    let ok = notifier.notify(&title, &body, 7000).await.is_ok();
                    (ev, ok)
                },
                |(ev, ok)| Message::NotificationDelivered(ev, ok),
            ));
        }
        Task::batch(tasks)
    }

    fn save_geometry_now(&mut self) {
        let (geom, maximized) = if let Some(ref pending) = self.pending_geom {
            (pending.clone(), false)
        } else {
            (self.normal_geom.clone(), self.maximized)
        };
        let to_save = SavedGeometry {
            x: geom.x,
            y: geom.y,
            width: geom.width.max(820),
            height: geom.height.max(560),
            maximized,
        };
        if let Ok(json) = serde_json::to_string(&to_save) {
            let payload = format!("qml:{json}");
            let _ = self.settings.update_and_save(|s| {
                s.window_geometry = payload;
                Ok(())
            });
        }
    }

    fn shutdown_and_exit(&mut self) -> Task<Message> {
        if self.shutting_down {
            return iced::exit();
        }
        self.shutting_down = true;
        self.cancel.cancel();
        self.save_geometry_now();
        self.logs.info("Chiusura ordinata completata");
        iced::exit()
    }

    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::RefreshSource(target) => self.trigger_refresh(target),
            Message::RefreshCompleted { source, result } => {
                if self.shutting_down {
                    return Task::none();
                }
                match result {
                    Ok(outcome) => {
                        let count = outcome.events.len();
                        if let Some(warn) = outcome.high_discard_warning(source.display_name()) {
                            self.logs.warn(warn);
                        }
                        let ts = format_utc_python_iso(Timestamp::now());
                        if let Err(err) = self.cache.save(source, &outcome.events, &ts) {
                            self.logs.warn(format!(
                                "{}: impossibile aggiornare cache: {err}",
                                source.as_str()
                            ));
                        }
                        let st = self.sources.entry(source).or_default();
                        st.events = outcome.events;
                        st.origin = DataOrigin::Network;
                        st.last_refresh = ts;
                        st.error.clear();
                        st.refreshing = false;
                        self.logs.info(format!(
                            "{}: refresh completato, {count} eventi (raw={}, scartati={}, retry={})",
                            source.as_str(),
                            outcome.raw_count,
                            outcome.skipped_count,
                            outcome.retries
                        ));
                        self.rebuild_view();
                        return self.check_notifications();
                    }
                    Err(err) => {
                        let st = self.sources.entry(source).or_default();
                        st.error = err.clone();
                        st.refreshing = false;
                        self.logs
                            .error(format!("{}: errore refresh: {err}", source.as_str()));
                        self.rebuild_view();
                    }
                }
                Task::none()
            }
            Message::SelectSource(src) => {
                if let Err(err) = self.settings.update_and_save(|s| {
                    s.active_source = src.as_str().to_string();
                    Ok(())
                }) {
                    return self.show_feedback(err);
                }
                self.focused_header = None;
                self.dragging_header = None;
                self.rebuild_view();
                Task::none()
            }
            Message::SetRegion(region) => {
                let active = self.settings.data.active_source_enum();
                if let Err(err) = self.settings.update_and_save(|s| {
                    s.set_selected_region(active, &region);
                    Ok(())
                }) {
                    return self.show_feedback(err);
                }
                self.rebuild_view();
                Task::none()
            }
            Message::SetImpact(impact) => {
                let active = self.settings.data.active_source_enum();
                if let Err(err) = self.settings.update_and_save(|s| {
                    s.set_selected_impact(active, &impact);
                    Ok(())
                }) {
                    return self.show_feedback(err);
                }
                self.rebuild_view();
                Task::none()
            }
            Message::SetQuickRange(range) => {
                if range == QuickRange::Manual {
                    self.settings_tz_draft = self.settings.data.timezone_name.clone();
                    self.settings_date_draft = self.settings.data.selected_date.clone();
                    self.show_settings = true;
                    return Task::none();
                }
                if let Err(err) = self.settings.update_and_save(|s| {
                    s.selected_date.clear();
                    Ok(())
                }) {
                    return self.show_feedback(err);
                }
                self.quick_range = range;
                self.rebuild_view();
                Task::none()
            }
            Message::SearchEdited(val) => {
                self.search_input = val.chars().take(1000).collect();
                self.search_seq = self.search_seq.wrapping_add(1);
                let seq = self.search_seq;
                Task::perform(
                    async move {
                        tokio::time::sleep(Duration::from_millis(250)).await;
                        seq
                    },
                    Message::SearchDebounceFired,
                )
            }
            Message::SearchDebounceFired(seq) => {
                if seq == self.search_seq {
                    self.active_search = self.search_input.clone();
                    self.rebuild_view();
                }
                Task::none()
            }
            Message::SortColumn { index, shown } => {
                if self.view.columns != shown {
                    return Task::none();
                }
                let Some(&col_key) = shown.get(index) else {
                    return Task::none();
                };
                let active = self.settings.data.active_source_enum();
                let next_dir = if self.settings.data.sort_key(active) == col_key
                    && self.settings.data.sort_direction(active) == "asc"
                {
                    "desc"
                } else {
                    "asc"
                };
                if let Err(err) = self.settings.update_and_save(|s| {
                    s.set_sort(active, col_key.to_string(), next_dir.to_string());
                    Ok(())
                }) {
                    return self.show_feedback(err);
                }
                self.focused_header = Some(index);
                self.rebuild_view();
                Task::none()
            }
            Message::MoveColumn { old, new, shown } => {
                if self.view.columns != shown || old == new {
                    return Task::none();
                }
                let active = self.settings.data.active_source_enum();
                let mut order = self.settings.data.column_order(active).to_vec();
                if old >= order.len() || new >= order.len() {
                    return Task::none();
                }
                let item = order.remove(old);
                order.insert(new, item);
                if let Err(err) = self
                    .settings
                    .update_and_save(|s| s.set_column_order(active, order))
                {
                    return self.show_feedback(err);
                }
                self.focused_header = Some(new);
                self.rebuild_view();
                Task::none()
            }
            Message::FocusHeader(col) => {
                self.focused_header = Some(col);
                Task::none()
            }
            Message::HeaderDragStart(col) => {
                self.dragging_header = Some(col);
                self.drag_target_header = Some(col);
                self.focused_header = Some(col);
                Task::none()
            }
            Message::HeaderHover(col) => {
                if self.dragging_header.is_some() {
                    self.drag_target_header = Some(col);
                }
                Task::none()
            }
            Message::HeaderDragEnd => {
                let drag = self.dragging_header.take();
                let target = self.drag_target_header.take();
                if let (Some(old), Some(new)) = (drag, target) {
                    let shown = self.view.columns.clone();
                    if old != new {
                        return self.update(Message::MoveColumn { old, new, shown });
                    }
                    return self.update(Message::SortColumn { index: old, shown });
                }
                Task::none()
            }
            Message::SelectRow(idx) => {
                self.selected_row = Some(idx);
                Task::none()
            }
            Message::ToggleLogs => {
                self.show_logs = !self.show_logs;
                Task::none()
            }
            Message::CopyLogs => {
                let text = self.logs.format_all();
                match arboard::Clipboard::new().and_then(|mut cb| cb.set_text(text)) {
                    Ok(()) => self.show_feedback("Log copiati negli appunti"),
                    Err(e) => self.show_feedback(format!("Copia log non riuscita: {e}")),
                }
            }
            Message::OpenSettings => {
                self.settings_tz_draft = self.settings.data.timezone_name.clone();
                self.settings_date_draft = self.settings.data.selected_date.clone();
                self.show_settings = true;
                Task::none()
            }
            Message::CloseSettings => {
                let tz_task = self.commit_settings_tz();
                let date_task = self.commit_settings_date();
                self.show_settings = false;
                self.rebuild_view();
                Task::batch([tz_task, date_task])
            }
            Message::SettingsTzChanged(v) => {
                self.settings_tz_draft = v;
                Task::none()
            }
            Message::SettingsTzCommit => self.commit_settings_tz(),
            Message::SettingsDateChanged(v) => {
                self.settings_date_draft = v;
                Task::none()
            }
            Message::SettingsDateCommit => self.commit_settings_date(),
            Message::SetAutoRefresh(mins) => {
                if let Err(err) = self.settings.update_and_save(|s| {
                    s.auto_refresh_minutes = mins;
                    Ok(())
                }) {
                    return self.show_feedback(err);
                }
                self.logs.info(if mins > 0 {
                    format!("Auto-refresh configurato ogni {mins} minuti")
                } else {
                    "Auto-refresh disattivato".to_string()
                });
                self.rebuild_view();
                Task::none()
            }
            Message::SetNotificationLead(mins) => {
                if let Err(err) = self.settings.update_and_save(|s| {
                    s.high_notification_minutes = mins;
                    Ok(())
                }) {
                    return self.show_feedback(err);
                }
                self.logs.info(if mins > 0 {
                    format!("Notifiche HIGH configurate con anticipo di {mins} minuti")
                } else {
                    "Notifiche HIGH disattivate".to_string()
                });
                self.check_notifications()
            }
            Message::ExportClicked(fmt) => {
                if self.exporting || self.shutting_down || self.view.rows.is_empty() {
                    return Task::none();
                }
                self.exporting = true;
                self.pending_export_rows = Some(self.view.rows.clone());
                let now = jiff::Zoned::now();
                let default_name =
                    format!("financial-calendar-{}.{fmt}", now.strftime("%Y%m%d-%H%M"));
                let (title, filter_name) = if fmt == "csv" {
                    ("Esporta CSV", "CSV (*.csv)")
                } else {
                    ("Esporta ICS", "iCalendar (*.ics)")
                };
                Task::perform(
                    async move {
                        let path =
                            save_file_dialog(title, &default_name, filter_name, &[fmt]).await;
                        (fmt, path)
                    },
                    |(format, path)| Message::ExportPathChosen { format, path },
                )
            }
            Message::ExportPathChosen { format, path } => {
                self.exporting = false;
                let rows = self.pending_export_rows.take().unwrap_or_default();
                if self.shutting_down {
                    return Task::none();
                }
                let Some(path) = path else {
                    return Task::none();
                };
                match write_export(&path, format, &rows) {
                    Ok(written) => {
                        let msg = if format == "ics" {
                            format!("Esportati {written} eventi ICS in {}", path.display())
                        } else {
                            format!("Esportati {written} eventi CSV in {}", path.display())
                        };
                        self.logs.info(&msg);
                        self.show_feedback(msg)
                    }
                    Err(err) => {
                        self.logs.error(format!("Errore export {format}: {err}"));
                        self.show_feedback(format!("Export non riuscito: {err}"))
                    }
                }
            }
            Message::ClockTick => {
                self.rebuild_view();
                Task::none()
            }
            Message::AutoRefreshTick => {
                if self.settings.data.auto_refresh_minutes > 0 {
                    return self.trigger_refresh(ActiveSource::Combined);
                }
                Task::none()
            }
            Message::NotificationTick => self.check_notifications(),
            Message::NotificationDelivered(ev, delivered) => {
                self.in_flight_notifications.remove(&event_identity(&ev));
                if delivered {
                    self.notification_policy.mark_delivered(ev);
                } else {
                    self.logs.warn("Notifica desktop non consegnata");
                }
                Task::none()
            }
            Message::ToastExpired(seq) => {
                if seq == self.feedback_seq {
                    self.feedback.clear();
                }
                Task::none()
            }
            Message::WindowEvent(id, wev) => {
                self.window_id = Some(id);
                match wev {
                    window::Event::Opened { position, size } => {
                        self.window_size = size;
                        if let Some(p) = position {
                            self.window_pos = p;
                        }
                        if self.maximized {
                            return window::maximize(id, true);
                        }
                    }
                    window::Event::Resized(size) => {
                        self.window_size = size;
                        return self.schedule_geometry_settle();
                    }
                    window::Event::Moved(pos) => {
                        self.window_pos = pos;
                        return self.schedule_geometry_settle();
                    }
                    window::Event::CloseRequested => {
                        return self.shutdown_and_exit();
                    }
                    _ => {}
                }
                Task::none()
            }
            Message::GeometrySettled(seq) => {
                if seq == self.geom_seq
                    && let Some(pending) = self.pending_geom.take()
                {
                    self.normal_geom = pending;
                    self.maximized = false;
                }
                Task::none()
            }
            Message::KeyboardShortcut(key, modifiers) => {
                if modifiers.control()
                    && let Key::Character(ref c) = key
                {
                    match c.to_ascii_lowercase().as_str() {
                        "r" => return self.trigger_refresh(ActiveSource::ForexFactory),
                        "f" => return self.trigger_refresh(ActiveSource::FxStreet),
                        "q" => return self.shutdown_and_exit(),
                        _ => {}
                    }
                }
                if modifiers.alt()
                    && let Some(col) = self.focused_header
                {
                    let shown = self.view.columns.clone();
                    match key {
                        Key::Named(keyboard::key::Named::ArrowLeft) if col > 0 => {
                            return self.update(Message::MoveColumn {
                                old: col,
                                new: col - 1,
                                shown,
                            });
                        }
                        Key::Named(keyboard::key::Named::ArrowRight) if col + 1 < shown.len() => {
                            return self.update(Message::MoveColumn {
                                old: col,
                                new: col + 1,
                                shown,
                            });
                        }
                        _ => {}
                    }
                }
                if key == Key::Named(keyboard::key::Named::Escape) && self.show_settings {
                    return self.update(Message::CloseSettings);
                }
                Task::none()
            }
            Message::SignalQuit | Message::Quit => self.shutdown_and_exit(),
        }
    }

    fn commit_settings_tz(&mut self) -> Task<Message> {
        let draft = self.settings_tz_draft.clone();
        if draft == self.settings.data.timezone_name {
            return Task::none();
        }
        match validate_timezone(&draft) {
            Ok(valid) => {
                if let Err(err) = self.settings.update_and_save(|s| {
                    s.timezone_name = valid.clone();
                    Ok(())
                }) {
                    return self.show_feedback(err);
                }
                self.settings_tz_draft = valid;
                self.rebuild_view();
                Task::none()
            }
            Err(err) => {
                self.settings_tz_draft = self.settings.data.timezone_name.clone();
                self.show_feedback(err.to_string())
            }
        }
    }

    fn commit_settings_date(&mut self) -> Task<Message> {
        let draft = self.settings_date_draft.clone();
        if draft == self.settings.data.selected_date {
            return Task::none();
        }
        match normalize_selected_date(&draft) {
            Ok(valid) => {
                if let Err(err) = self.settings.update_and_save(|s| {
                    s.selected_date = valid.clone();
                    Ok(())
                }) {
                    return self.show_feedback(err);
                }
                self.settings_date_draft = valid.clone();
                self.quick_range = if valid.is_empty() {
                    QuickRange::All
                } else {
                    QuickRange::Manual
                };
                self.rebuild_view();
                Task::none()
            }
            Err(err) => {
                self.settings_date_draft = self.settings.data.selected_date.clone();
                self.show_feedback(err)
            }
        }
    }

    fn schedule_geometry_settle(&mut self) -> Task<Message> {
        self.pending_geom = Some(SavedGeometry {
            x: self.window_pos.x.round() as i32,
            y: self.window_pos.y.round() as i32,
            width: self.window_size.width.round() as i32,
            height: self.window_size.height.round() as i32,
            maximized: false,
        });
        self.geom_seq = self.geom_seq.wrapping_add(1);
        let seq = self.geom_seq;
        Task::perform(
            async move {
                tokio::time::sleep(Duration::from_millis(250)).await;
                seq
            },
            Message::GeometrySettled,
        )
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let mut subs = vec![
            // 30s clock tick (countdown + freshness)
            iced::time::every(Duration::from_secs(30)).map(|_| Message::ClockTick),
            // Window events & keyboard shortcuts
            event::listen_with(|ev, _status, id| match ev {
                iced::Event::Window(wev) => Some(Message::WindowEvent(id, wev)),
                iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) => {
                    Some(Message::KeyboardShortcut(key, modifiers))
                }
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(
                    iced::mouse::Button::Left,
                )) => Some(Message::HeaderDragEnd),
                _ => None,
            }),
            // POSIX SIGTERM / SIGINT clean shutdown (zero polling timer!)
            Subscription::run(posix_signal_stream),
        ];

        let refresh_mins = self.settings.data.auto_refresh_minutes;
        if refresh_mins > 0 {
            subs.push(
                iced::time::every(Duration::from_secs(u64::from(refresh_mins) * 60))
                    .map(|_| Message::AutoRefreshTick),
            );
        }

        if self.settings.data.high_notification_minutes > 0 {
            subs.push(
                iced::time::every(Duration::from_secs(30)).map(|_| Message::NotificationTick),
            );
        }

        Subscription::batch(subs)
    }

    fn flag_handle(&self, country: &str) -> Option<svg::Handle> {
        self.flag_handles.get(country).cloned()
    }

    fn neu_btn<'a>(
        &self,
        label: impl Into<String>,
        height: f32,
        emphasized: bool,
        checked: bool,
        enabled: bool,
        on_press: Option<Message>,
    ) -> Element<'a, Message> {
        let txt = label.into();
        let kind = if checked {
            NeuKind::Inset
        } else {
            NeuKind::RaisedSoft
        };
        let mut btn = button(
            text(txt)
                .size(13)
                .line_height(LH_13)
                .wrapping(text::Wrapping::None)
                .width(Length::Shrink)
                .height(Length::Fill)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center),
        )
        .padding([0, 14])
        .width(Length::Shrink)
        .height(Length::Fill)
        .style(styles::neu_button_inner(emphasized, checked, enabled));

        if enabled && let Some(msg) = on_press {
            btn = btn.on_press(msg);
        }

        NeuSurface::new(btn, kind)
            .radius(ThemeTokens::CONTROL_RADIUS)
            .height(Length::Fixed(height))
            .width(Length::Shrink)
            .min_width(78.0)
            .opacity(if enabled { 1.0 } else { 0.4 })
            .interactive(!checked && enabled)
            .into()
    }

    fn neu_combo<'a, T, L, V, F>(
        &self,
        options: L,
        selected: Option<V>,
        width: f32,
        on_selected: F,
    ) -> Element<'a, Message>
    where
        T: ToString + PartialEq + Clone + 'a,
        L: std::borrow::Borrow<[T]> + 'a,
        V: std::borrow::Borrow<T> + 'a,
        F: Fn(T) -> Message + 'a,
    {
        let picker = pick_list(options, selected, on_selected)
            .width(Length::Fill)
            .padding(Padding {
                top: 11.0,
                right: 28.0,
                bottom: 11.0,
                left: 14.0,
            })
            .text_size(13)
            .text_line_height(LH_13)
            .handle(pick_list::Handle::None)
            .style(styles::neu_pick_list)
            .menu_style(styles::neu_pick_list_menu);

        let chevron_overlay = container(
            svg(self.chevron_handle.clone())
                .width(Length::Fixed(7.0))
                .height(Length::Fixed(4.0)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(Padding {
            top: 22.0,
            right: 15.0,
            bottom: 0.0,
            left: 0.0,
        })
        .align_x(Horizontal::Right)
        .align_y(Vertical::Top);

        neu_raised_soft(stack![picker, chevron_overlay])
            .radius(ThemeTokens::CONTROL_RADIUS)
            .width(Length::Fixed(width))
            .height(Length::Fixed(40.0))
            .interactive(true)
            .into()
    }

    pub fn view(&self) -> Element<'_, Message> {
        // 1. Header bar (Main.qml:31-43, exact 53px height = 32 + 4 + 17, spacing 5)
        let title_font = Font {
            // Noto Sans SemiBold is not installed everywhere, and would fall back to Bold.
            weight: iced::font::Weight::Medium,
            ..Font::with_name(ThemeTokens::FONT_NAME)
        };
        let title_col = column![
            text("Calendario finanziario")
                .size(23)
                .line_height(LH_23)
                .font(title_font)
                .color(ThemeTokens::TEXT),
            text(&self.view.status)
                .size(12)
                .line_height(LH_12)
                .color(ThemeTokens::MUTED),
        ]
        .spacing(4);

        let header_bar = row![
            title_col,
            Space::new().width(Length::Fill),
            self.neu_btn(
                "Aggiorna tutto",
                40.0,
                true,
                false,
                true,
                Some(Message::RefreshSource(ActiveSource::Combined)),
            ),
            self.neu_btn(
                "Impostazioni",
                40.0,
                false,
                false,
                true,
                Some(Message::OpenSettings),
            ),
            self.neu_btn(
                "Log",
                40.0,
                false,
                self.show_logs,
                true,
                Some(Message::ToggleLogs),
            ),
        ]
        .spacing(5)
        .height(Length::Fixed(53.0))
        .align_y(Alignment::Center);

        // 2. Source selector bar (Main.qml:44-66, height 62px, 3 equal buttons, spacing 14px)
        let mut source_row = Row::new().spacing(14).height(Length::Fixed(62.0));
        for src in &self.view.sources {
            let is_active = self.view.active_source == src.key;
            let btn_label = format!(
                "{}  ·  {}",
                src.label,
                if src.refreshing {
                    "Aggiornamento…"
                } else {
                    src.freshness.as_str()
                }
            );
            let inner = button(
                container(text(btn_label).size(13).line_height(LH_13))
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(Horizontal::Center)
                    .align_y(Vertical::Center),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .padding([0, 14])
            .style(styles::neu_button_inner(false, is_active, true))
            .on_press(Message::SelectSource(src.key));

            let surface: Element<'_, Message> = NeuSurface::new(
                inner,
                if is_active {
                    NeuKind::Inset
                } else {
                    NeuKind::RaisedSoft
                },
            )
            .radius(ThemeTokens::CONTROL_RADIUS)
            .width(Length::FillPortion(1))
            .height(Length::Fixed(62.0))
            .interactive(!is_active)
            .into();

            let wrapped = tooltip(
                surface,
                container(text(&src.status).size(12).line_height(LH_12))
                    .padding([6, 10])
                    .style(styles::tooltip_box),
                tooltip::Position::Bottom,
            );
            source_row = source_row.push(container(wrapped).width(Length::FillPortion(1)));
        }

        // 3. Filters row (Main.qml:67-100, height 40px, spacing 12px)
        let active = self.view.active_source;
        let region_options: Vec<String> = REGIONS.iter().map(|s| (*s).to_string()).collect();
        let current_region = Some(self.settings.data.selected_region(active).to_string());
        let region_picker =
            self.neu_combo(region_options, current_region, 126.0, Message::SetRegion);

        let impact_options: Vec<String> = IMPACT_FILTER_OPTIONS
            .iter()
            .map(|s| (*s).to_string())
            .collect();
        let current_impact = Some(self.settings.data.selected_impact(active).to_string());
        let impact_picker =
            self.neu_combo(impact_options, current_impact, 126.0, Message::SetImpact);

        let range_picker = self.neu_combo(
            QuickRange::DISPLAY_OPTIONS.as_slice(),
            Some(self.quick_range),
            156.0,
            Message::SetQuickRange,
        );

        let search_field = neu_inset(
            text_input("Cerca evento o valore…", &self.search_input)
                .on_input(Message::SearchEdited)
                .padding(Padding {
                    top: 11.0,
                    right: 14.0,
                    bottom: 11.0,
                    left: 14.0,
                })
                .size(13)
                .line_height(LH_13)
                .style(styles::neu_text_input)
                .width(Length::Fill),
        )
        .radius(ThemeTokens::CONTROL_RADIUS)
        .width(Length::Fill)
        .height(Length::Fixed(40.0));

        let filters_row = row![region_picker, impact_picker, range_picker, search_field]
            .spacing(12)
            .height(Length::Fixed(40.0))
            .align_y(Alignment::Center);

        // 4. Summary & Export row (Main.qml:101-107, spacing 5, height 32)
        let can_export = !self.exporting && !self.view.rows.is_empty();
        let summary_row = row![
            container(
                text(&self.view.summary)
                    .size(13)
                    .line_height(LH_13)
                    .color(ThemeTokens::ACCENT)
                    .wrapping(text::Wrapping::None)
            )
            .width(Length::Fill)
            .clip(true),
            text(format!("{} eventi", self.view.rows.len()))
                .size(13)
                .line_height(LH_13)
                .color(ThemeTokens::MUTED)
                .wrapping(text::Wrapping::None),
            self.neu_btn(
                "CSV",
                32.0,
                false,
                false,
                can_export,
                Some(Message::ExportClicked("csv")),
            ),
            self.neu_btn(
                "ICS",
                32.0,
                false,
                false,
                can_export,
                Some(Message::ExportClicked("ics")),
            ),
        ]
        .spacing(5)
        .height(Length::Fixed(32.0))
        .align_y(Alignment::Center);

        // 5. Table Card (Main.qml:108-220, RaisedSurface strong radius 22, inner margin 10)
        let table_card = self.view_table_card();

        let mut main_col = column![header_bar, source_row, filters_row, summary_row, table_card]
            .spacing(14)
            .width(Length::Fill)
            .height(Length::Fill);

        // 6. Feedback / Error bar (Main.qml:221)
        let banner_text = if !self.feedback.is_empty() {
            Some((self.feedback.as_str(), ThemeTokens::TEXT))
        } else if !self.view.error.is_empty() {
            Some((self.view.error.as_str(), ThemeTokens::ACCENT))
        } else {
            None
        };
        if let Some((txt, col)) = banner_text {
            main_col = main_col.push(text(txt).size(13).line_height(LH_13).color(col));
        }

        // 7. Collapsible Log Pane (Main.qml:437-463, Copia log anchored flush top-right)
        if self.show_logs {
            let log_h = (self.window_size.height * 0.2).round().clamp(90.0, 160.0);
            let entries = self.logs.snapshot();
            let mut log_list = Column::new().spacing(0).width(Length::Fill);
            for entry in entries {
                let col = if entry.level == "ERROR" {
                    ThemeTokens::ACCENT
                } else {
                    ThemeTokens::MUTED
                };
                log_list = log_list.push(
                    text(format!(
                        "{} [{}] {}",
                        entry.time, entry.level, entry.message
                    ))
                    .size(11)
                    .line_height(LH_11)
                    .color(col),
                );
            }
            let log_scroll = scrollable(log_list)
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new()
                        .width(6)
                        .scroller_width(6)
                        .margin(0),
                ))
                .height(Length::Fill)
                .width(Length::Fill)
                .style(styles::neu_scrollbar);

            let log_area = container(log_scroll)
                .padding(Padding {
                    top: 12.0,
                    right: 108.0,
                    bottom: 12.0,
                    left: 12.0,
                })
                .width(Length::Fill)
                .height(Length::Fill);

            let copy_btn = container(self.neu_btn(
                "Copia log",
                40.0,
                false,
                false,
                true,
                Some(Message::CopyLogs),
            ))
            .width(Length::Fill)
            .height(Length::Fill)
            .align_x(Horizontal::Right)
            .align_y(Vertical::Top);

            let log_pane = neu_inset(stack![log_area, copy_btn])
                .radius(ThemeTokens::CONTROL_RADIUS)
                .width(Length::Fill)
                .height(Length::Fixed(log_h));

            main_col = main_col.push(log_pane);
        }

        let mut layers = vec![
            container(main_col)
                .padding(22)
                .width(Length::Fill)
                .height(Length::Fill)
                .into(),
        ];
        if self.show_settings {
            layers.push(self.view_settings_modal());
        }
        window_root(stack(layers)).into()
    }

    fn view_table_card(&self) -> Element<'_, Message> {
        let cols = &self.view.columns;
        let col_widths: Vec<f32> = cols.iter().map(|&c| column_width(c)).collect();
        let table_w: f32 = col_widths.iter().sum();
        let card_inner_w = (self.window_size.width - 64.0).max(0.0);
        let content_w = table_w.max(card_inner_w);

        // Header row (height 42px, NeuHeaderDelegate — exact widths matching CalendarTableModel.columnWidth)
        let mut header_row = Row::new().height(Length::Fixed(42.0));
        for (col_idx, &col_key) in cols.iter().enumerate() {
            let suffix = if self.view.sort_key == col_key {
                if self.view.sort_direction == "asc" {
                    " ↑"
                } else {
                    " ↓"
                }
            } else {
                ""
            };
            let label = format!("{}{suffix}", column_label(col_key));
            let is_focused =
                self.focused_header == Some(col_idx) || self.dragging_header == Some(col_idx);
            let is_pressed = self.dragging_header == Some(col_idx);
            let label_color = if is_focused {
                ThemeTokens::ACCENT
            } else {
                ThemeTokens::TEXT
            };

            let cell_content = container(
                text(label)
                    .size(13)
                    .line_height(LH_13)
                    .color(label_color)
                    .wrapping(text::Wrapping::None),
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .padding([0, 8])
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center);

            let surface = NeuSurface::new(
                cell_content,
                if is_pressed {
                    NeuKind::Inset
                } else {
                    NeuKind::RaisedSoft
                },
            )
            .radius(ThemeTokens::CONTROL_RADIUS)
            .focused(is_focused)
            .interactive(!is_pressed)
            .width(Length::Fill)
            .height(Length::Fill);

            let interactive = mouse_area(
                container(surface)
                    .padding(3)
                    .width(Length::Fixed(col_widths[col_idx]))
                    .height(Length::Fixed(42.0)),
            )
            .interaction(iced::mouse::Interaction::Pointer)
            .on_press(Message::HeaderDragStart(col_idx))
            .on_enter(Message::HeaderHover(col_idx))
            .on_release(Message::HeaderDragEnd);

            let tipped = tooltip(
                interactive,
                container(
                    text("Ordina · Alt+← / Alt+→ sposta la colonna")
                        .size(11)
                        .line_height(LH_11),
                )
                .padding([5, 8])
                .style(styles::tooltip_box),
                tooltip::Position::Bottom,
            );
            header_row = header_row.push(tipped);
        }

        // Body rows (height 48px each, separated by 10px gap below header matching Main.qml:376-380)
        let body: Element<'_, Message> = if self.view.rows.is_empty() {
            let any_refreshing = self.view.sources.iter().any(|s| s.refreshing);
            let empty_msg = if any_refreshing {
                "Caricamento…"
            } else {
                "Nessun evento per questi filtri"
            };
            container(
                text(empty_msg)
                    .size(13)
                    .line_height(LH_13)
                    .color(ThemeTokens::MUTED),
            )
            .width(Length::Fixed(content_w))
            .height(Length::Fill)
            .align_x(Horizontal::Center)
            .align_y(Vertical::Center)
            .into()
        } else {
            let mut rows_col = Column::new().width(Length::Fixed(content_w));
            for (row_idx, row_data) in self.view.rows.iter().enumerate() {
                let is_selected = self.selected_row == Some(row_idx);
                let is_next_high = row_data.next_high;

                let mut cells = Row::new()
                    .width(Length::Fixed(table_w))
                    .height(Length::Fixed(46.0))
                    .align_y(Alignment::Center);

                for (col_idx, &col_key) in cols.iter().enumerate() {
                    let w = col_widths[col_idx];
                    let display = row_data.display_value(col_key);
                    let txt_color = if is_selected
                        || (col_key == "impact" && row_data.impact == ImpactLevel::High)
                    {
                        ThemeTokens::ACCENT
                    } else if row_data.past {
                        ThemeTokens::MUTED
                    } else {
                        ThemeTokens::TEXT
                    };

                    let cell_inner: Element<'_, Message> = if col_key == "country" {
                        let mut r = Row::new().spacing(7).align_y(Alignment::Center);
                        if let Some(handle) = self.flag_handle(&row_data.country) {
                            r = r.push(
                                svg(handle)
                                    .width(Length::Fixed(22.0))
                                    .height(Length::Fixed(16.0)),
                            );
                        }
                        r = r.push(
                            text(display)
                                .size(12)
                                .line_height(LH_12)
                                .color(txt_color)
                                .wrapping(text::Wrapping::None),
                        );
                        r.into()
                    } else if col_key == "event_name"
                        && (!row_data.countdown.is_empty() || !row_data.duplicate_group.is_empty())
                    {
                        let sub = if row_data.duplicate_group.is_empty() {
                            row_data.countdown.clone()
                        } else if row_data.countdown.is_empty() {
                            format!("corrispondenza {}", row_data.duplicate_group)
                        } else {
                            format!(
                                "{}  ·  corrispondenza {}",
                                row_data.countdown, row_data.duplicate_group
                            )
                        };
                        let name_elided = elide_right(display, (w - 20.0).max(20.0), 6.7);
                        column![
                            text(name_elided)
                                .size(12)
                                .line_height(LH_12)
                                .color(txt_color)
                                .wrapping(text::Wrapping::None),
                            text(sub)
                                .size(10)
                                .line_height(LH_10)
                                .color(ThemeTokens::MUTED)
                                .wrapping(text::Wrapping::None),
                        ]
                        .spacing(0)
                        .into()
                    } else {
                        let text_elided = elide_right(display, (w - 20.0).max(20.0), 6.7);
                        text(text_elided)
                            .size(12)
                            .line_height(LH_12)
                            .color(txt_color)
                            .wrapping(text::Wrapping::None)
                            .into()
                    };

                    cells = cells.push(
                        container(cell_inner)
                            .width(Length::Fixed(w))
                            .height(Length::Fill)
                            .padding([0, 10])
                            .align_y(Vertical::Center)
                            .clip(true),
                    );
                }

                // Exact 1px top (selected) + 1px bottom border (nextHigh -> accent, selected -> insetLight, else divider)
                let top_line: Element<'_, Message> = if is_selected {
                    container(
                        Space::new()
                            .width(Length::Fixed(table_w))
                            .height(Length::Fixed(1.0)),
                    )
                    .style(|_| container::Style {
                        background: Some(Background::Color(ThemeTokens::INSET_DARK)),
                        ..Default::default()
                    })
                    .into()
                } else {
                    Space::new()
                        .width(Length::Fixed(table_w))
                        .height(Length::Fixed(1.0))
                        .into()
                };

                let bottom_color = if is_next_high {
                    ThemeTokens::ACCENT
                } else if is_selected {
                    ThemeTokens::INSET_LIGHT
                } else {
                    ThemeTokens::DIVIDER
                };
                let bottom_line = container(
                    Space::new()
                        .width(Length::Fixed(table_w))
                        .height(Length::Fixed(1.0)),
                )
                .style(move |_| container::Style {
                    background: Some(Background::Color(bottom_color)),
                    ..Default::default()
                });

                let row_widget = mouse_area(
                    container(column![top_line, cells, bottom_line])
                        .width(Length::Fixed(table_w))
                        .height(Length::Fixed(48.0))
                        .style(|_| container::Style {
                            background: Some(Background::Color(ThemeTokens::SURFACE)),
                            ..Default::default()
                        }),
                )
                .on_press(Message::SelectRow(row_idx));

                rows_col = rows_col.push(row_widget);
            }

            Scrollable::with_direction(
                rows_col,
                scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new()
                        .width(6)
                        .scroller_width(6)
                        .margin(0),
                ),
            )
            .style(styles::neu_scrollbar)
            .width(Length::Fixed(content_w))
            .height(Length::Fill)
            .into()
        };

        let clipped_header = container(header_row)
            .width(Length::Fixed(content_w))
            .height(Length::Fixed(42.0))
            .clip(true);

        let table_inner = column![
            clipped_header,
            Space::new().height(Length::Fixed(10.0)),
            body
        ]
        .width(Length::Fixed(content_w))
        .height(Length::Fill);

        let h_scroll = Scrollable::with_direction(
            table_inner,
            scrollable::Direction::Horizontal(
                scrollable::Scrollbar::new()
                    .width(6)
                    .scroller_width(6)
                    .margin(0),
            ),
        )
        .style(styles::neu_scrollbar)
        .width(Length::Fill)
        .height(Length::Fill);

        neu_raised_strong(
            container(h_scroll)
                .padding(10)
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .radius(ThemeTokens::CARD_RADIUS)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn view_settings_modal(&self) -> Element<'_, Message> {
        let tz_input = neu_inset(
            text_input("Fuso orario", &self.settings_tz_draft)
                .on_input(Message::SettingsTzChanged)
                .on_submit(Message::SettingsTzCommit)
                .padding(Padding {
                    top: 11.0,
                    right: 14.0,
                    bottom: 11.0,
                    left: 14.0,
                })
                .size(13)
                .line_height(LH_13)
                .style(styles::neu_text_input)
                .width(Length::Fill),
        )
        .radius(ThemeTokens::CONTROL_RADIUS)
        .width(Length::Fill)
        .height(Length::Fixed(40.0));

        let date_input = neu_inset(
            text_input("AAAA-MM-GG", &self.settings_date_draft)
                .on_input(Message::SettingsDateChanged)
                .on_submit(Message::SettingsDateCommit)
                .padding(Padding {
                    top: 11.0,
                    right: 14.0,
                    bottom: 11.0,
                    left: 14.0,
                })
                .size(13)
                .line_height(LH_13)
                .style(styles::neu_text_input)
                .width(Length::Fill),
        )
        .radius(ThemeTokens::CONTROL_RADIUS)
        .width(Length::Fill)
        .height(Length::Fixed(40.0));

        let auto_opts: Vec<u32> = AUTO_REFRESH_OPTIONS.to_vec();
        let auto_picker = self.neu_combo(
            auto_opts,
            Some(self.settings.data.auto_refresh_minutes),
            126.0,
            Message::SetAutoRefresh,
        );

        let notif_opts: Vec<u32> = NOTIFICATION_LEAD_OPTIONS.to_vec();
        let notif_picker = self.neu_combo(
            notif_opts,
            Some(self.settings.data.high_notification_minutes),
            126.0,
            Message::SetNotificationLead,
        );

        let content = column![
            text("Impostazioni")
                .size(22)
                .line_height(LH_22)
                .color(ThemeTokens::TEXT),
            text("Fuso orario · local, UTC o Europe/Rome")
                .size(13)
                .line_height(LH_13)
                .color(ThemeTokens::MUTED),
            tz_input,
            text("Data specifica · AAAA-MM-GG (vuoto: tutte)")
                .size(13)
                .line_height(LH_13)
                .color(ThemeTokens::MUTED),
            date_input,
            row![
                text("Aggiornamento automatico (min)")
                    .size(13)
                    .line_height(LH_13)
                    .color(ThemeTokens::TEXT)
                    .width(Length::Fill),
                auto_picker,
            ]
            .align_y(Alignment::Center),
            row![
                text("Anticipo notifiche HIGH (min)")
                    .size(13)
                    .line_height(LH_13)
                    .color(ThemeTokens::TEXT)
                    .width(Length::Fill),
                notif_picker,
            ]
            .align_y(Alignment::Center),
            text("0 disattiva · Ctrl+R ForexFactory · Ctrl+F FXStreet")
                .size(11)
                .line_height(LH_11)
                .color(ThemeTokens::MUTED),
            row![
                Space::new().width(Length::Fill),
                self.neu_btn(
                    "Chiudi",
                    40.0,
                    false,
                    false,
                    true,
                    Some(Message::CloseSettings),
                ),
            ],
        ]
        .spacing(16);

        let popup = container(content)
            .width(Length::Fixed(460.0))
            .padding(26)
            .style(styles::modal_box);

        let backdrop = mouse_area(
            container(opaque(popup))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Horizontal::Center)
                .align_y(Vertical::Center)
                .style(|_| container::Style {
                    background: Some(Background::Color(MODAL_BACKDROP)),
                    ..Default::default()
                }),
        )
        .on_press(Message::CloseSettings);

        backdrop.into()
    }
}

/// Approximate right-elision (`…`) matching QML `Text.ElideRight` for single-line table cells.
fn elide_right(s: &str, max_width_px: f32, avg_char_px: f32) -> String {
    let max_chars = (max_width_px / avg_char_px).floor().max(4.0) as usize;
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn parse_saved_geometry(encoded: &str) -> Option<SavedGeometry> {
    let payload = encoded.strip_prefix("qml:")?;
    serde_json::from_str::<SavedGeometry>(payload).ok()
}

async fn wait_next_signal(sig: &mut Option<tokio::signal::unix::Signal>) {
    if let Some(s) = sig.as_mut() {
        s.recv().await;
    } else {
        std::future::pending::<()>().await;
    }
}

fn posix_signal_stream() -> impl iced::futures::Stream<Item = Message> {
    iced::stream::channel(
        2,
        |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            use iced::futures::SinkExt as _;
            use tokio::signal::unix::{SignalKind, signal};

            let mut sigterm = signal(SignalKind::terminate()).ok();
            let mut sigint = signal(SignalKind::interrupt()).ok();

            // First signal: request graceful shutdown (cancel HTTP, save geometry, exit cleanly).
            tokio::select! {
                _ = wait_next_signal(&mut sigterm) => {
                    let _ = output.send(Message::SignalQuit).await;
                }
                _ = wait_next_signal(&mut sigint) => {
                    let _ = output.send(Message::SignalQuit).await;
                }
            }

            // Second signal: force immediate termination if shutdown hangs (parity with Python restore_previous_signals).
            tokio::select! {
                _ = wait_next_signal(&mut sigterm) => std::process::exit(143),
                _ = wait_next_signal(&mut sigint) => std::process::exit(130),
            }
        },
    )
}

#[allow(dead_code)]
fn _unused(_: Container<'_, Message>, _: Padding, _: Border, _: &[&str]) {
    let _ = columns_for(ActiveSource::Combined);
}
