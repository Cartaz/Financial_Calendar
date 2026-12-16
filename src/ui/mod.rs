//! Pixel-exact Dark Neumorphism UI matching `ui/qml/Main.qml` and components.

mod header;
mod log_view;
mod modal_shield;
mod neumorphic;
mod present_epoch;
mod styles;
mod table;
mod text_metrics;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use iced::advanced::image as adv_image;
use iced::alignment::{Horizontal, Vertical};
use iced::keyboard::{self, Key, Modifiers};
use iced::widget::{
    Container, Row, Scrollable, Space, button, column, container, mouse_area, opaque, pick_list,
    row, scrollable, stack, text, text_input, tooltip,
};
use iced::{
    Alignment, Border, Color, Element, Font, Length, Padding, Pixels, Point, Size, Subscription,
    Task, event, window,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde::{Deserialize, Serialize};
use suite_dbus::{DesktopNotifier, save_file_dialog};
use suite_platform::{LogBuffer, XdgPaths};
use suite_ui::theme::ThemeTokens;
use tokio_util::sync::CancellationToken;

use self::header::TableHeader;
use self::log_view::VirtualLogView;
use self::modal_shield::{ComboChevron, ModalBackdrop, ModalBase, ModalShield};
use self::neumorphic::{NeuKind, NeuSurface, neu_inset, neu_raised_soft, neu_raised_strong};
use self::present_epoch::PresentEpoch;
use self::table::VirtualTable;

/// Exact Qt `QFontMetrics` integer line heights for Noto Sans so every row, header,
/// control, and modal lands on exact integer pixel coordinates matching `Main.qml`.
const LH_23: text::LineHeight = text::LineHeight::Absolute(Pixels(32.0));
const LH_22: text::LineHeight = text::LineHeight::Absolute(Pixels(30.0));
const LH_13: text::LineHeight = text::LineHeight::Absolute(Pixels(18.0));
const LH_12: text::LineHeight = text::LineHeight::Absolute(Pixels(17.0));
const LH_11: text::LineHeight = text::LineHeight::Absolute(Pixels(15.0));

/// Qt Quick `Popup { modal: true }` overlay dim color measured from PySide6 6.11 (`rgba(40,40,42,0.50)`).
const MODAL_BACKDROP: Color = Color::from_rgba(40.0 / 255.0, 40.0 / 255.0, 42.0 / 255.0, 0.50);

use crate::core::cache::CalendarCache;
use crate::core::calendar_view::{CalendarView, SourceState, ViewRow, build_calendar_view};
use crate::core::constants::{
    AUTO_REFRESH_OPTIONS, AppMeta, CHEVRON_RGBA_7X4, CHEVRON_RGBA_14X8, IMPACT_FILTER_OPTIONS,
    NOTIFICATION_LEAD_OPTIONS, REGIONS, column_width, columns_for, flag_rgba_22x16,
    flag_rgba_44x32,
};
use crate::core::event_matching::{EventIdentity, event_identity};
use crate::core::exporters::write_export;
use crate::core::models::{ActiveSource, CalendarEvent, CalendarSource, DataOrigin, QuickRange};
use crate::core::notification_policy::NotificationPolicy;
use crate::core::settings::{SettingsStore, UserSettings, normalize_selected_date};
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
    ExportCompleted {
        format: &'static str,
        path: PathBuf,
        result: Result<usize, String>,
    },
    CacheSaved {
        source: CalendarSource,
        seq: u64,
        result: Result<(), String>,
    },
    // Timers & lifecycle
    ClockTick,
    AutoRefreshTick,
    NotificationTick,
    NotificationDelivered(CalendarEvent, bool),
    ToastExpired(u64),
    WindowEvent(window::Id, window::Event),
    GeometrySettled(u64),
    /// Output scale factor, queried when the window opens and after it settles (monitor change).
    ScaleFactorChanged(f32),
    SettingsSaved(Result<(), String>),
    KeyboardShortcut(Key, Modifiers),
    SignalQuit,
    Quit,
}

/// A CSV/ICS export shared by the blocking task and the exit flush; `done` makes sure the
/// file is written once, by whichever side gets there first.
#[derive(Clone)]
struct ExportJob {
    path: PathBuf,
    format: &'static str,
    rows: Arc<Vec<ViewRow>>,
    done: Arc<Mutex<bool>>,
}

impl ExportJob {
    fn run(&self) -> Result<usize, String> {
        let mut done = self.done.lock().unwrap_or_else(|e| e.into_inner());
        if *done {
            return Ok(self.rows.len());
        }
        let written = write_export(&self.path, self.format, &self.rows)?;
        *done = true;
        Ok(written)
    }
}

/// (old index, source, utc_dt, event_name, country) of the selected row.
type SelectedIdentity = (usize, CalendarSource, String, String, String);

pub struct FinancialCalendarApp {
    xdg: XdgPaths,
    debug: bool,
    settings: SettingsStore,
    /// A background settings write was spawned and its `SettingsSaved` is not handled yet.
    /// Cleared only in that handler, so the exit flush also covers a write that failed after
    /// finishing but before the UI saw the error.
    settings_save_in_flight: bool,
    settings_dirty: bool,
    settings_save_seq: u64,
    cache: CalendarCache,
    cache_save_seq: u64,
    pending_cache_saves: HashMap<CalendarSource, u64>,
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
    table_coalesce_rev: u64,
    focused_header: Option<usize>,
    dragging_header: Option<usize>,
    drag_target_header: Option<usize>,

    show_logs: bool,
    show_settings: bool,
    settings_tz_draft: String,
    settings_date_draft: String,

    exporting: bool,
    pending_export_rows: Option<Vec<ViewRow>>,
    /// Export being written on the blocking pool; finished synchronously on exit if needed.
    export_job: Option<ExportJob>,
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
    flag_handles: HashMap<&'static str, adv_image::Handle>,
    chevron_handle: adv_image::Handle,
    /// Scale factor > 1: flags/chevron use their 2x rasters so they map ~1:1 onto physical pixels.
    hidpi: bool,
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
            settings_save_in_flight: false,
            settings_dirty: false,
            settings_save_seq: 0,
            cache,
            cache_save_seq: 0,
            pending_cache_saves: HashMap::new(),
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
            table_coalesce_rev: 1,
            focused_header: None,
            dragging_header: None,
            drag_target_header: None,
            show_logs: false,
            show_settings: false,
            settings_tz_draft,
            settings_date_draft,
            exporting: false,
            pending_export_rows: None,
            export_job: None,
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
            // Until the first ScaleFactorChanged, assume HiDPI: the vector path is right at any
            // scale, while 1x baked plates would be upscaled (blurry) on a 2x display.
            flag_handles: flag_handles(true),
            chevron_handle: chevron_handle(true),
            hidpi: true,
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
        self.rebuild_view_impl(true);
    }

    /// Identity of the selected event, so the highlight can follow it when rows move.
    fn selected_identity(&self) -> Option<SelectedIdentity> {
        let idx = self.selected_row?;
        let row = self.view.rows.get(idx)?;
        Some((
            idx,
            row.source,
            row.utc_dt.clone(),
            row.event_name.clone(),
            row.country.clone(),
        ))
    }

    /// Re-point the selection at the same event after a re-sort or rebuild; clear it if the
    /// event is no longer shown instead of highlighting whatever row took its index. Among
    /// indistinguishable duplicates, keep the one nearest the old index.
    fn restore_selection(&mut self, id: Option<SelectedIdentity>) {
        self.selected_row = id.and_then(|(old, src, dt, name, country)| {
            self.view
                .rows
                .iter()
                .enumerate()
                .filter(|(_, r)| {
                    r.source == src
                        && r.utc_dt == dt
                        && r.event_name == name
                        && r.country == country
                })
                .map(|(i, _)| i)
                .min_by_key(|&i| i.abs_diff(old))
        });
    }

    fn rebuild_view_preserve_partial_damage(&mut self) {
        self.rebuild_view_impl(false);
    }

    fn rebuild_view_impl(&mut self, coalesce_bulk: bool) {
        let new_view = build_calendar_view(
            &self.sources,
            &self.settings.data,
            &self.active_search,
            self.quick_range,
            None,
        );
        let bulk_changed = coalesce_bulk
            && (new_view.rows.len() != self.view.rows.len()
                || new_view
                    .rows
                    .iter()
                    .take(15)
                    .zip(self.view.rows.iter().take(15))
                    .any(|(a, b)| a.event_name != b.event_name || a.utc_dt != b.utc_dt));
        let selected = self.selected_identity();
        self.view = new_view;
        self.restore_selection(selected);
        if bulk_changed {
            self.table_coalesce_rev = self.table_coalesce_rev.wrapping_add(1);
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

    fn spawn_settings_save(&mut self, json: String) -> Task<Message> {
        self.settings_save_in_flight = true;
        self.settings_dirty = false;
        self.settings_save_seq = self.settings_save_seq.wrapping_add(1);
        let seq = self.settings_save_seq;
        let path = self.settings.path().to_path_buf();
        let save_state = self.settings.save_state();
        Task::perform(
            async move {
                tokio::task::spawn_blocking(move || {
                    SettingsStore::write_serialized_locked(&path, &save_state, &json, Some(seq))
                })
                .await
                .unwrap_or_else(|e| Err(format!("Impossibile salvare la modifica: {e}")))
            },
            Message::SettingsSaved,
        )
    }

    /// Validate and mutate settings synchronously on the UI thread, then persist `settings.json`
    /// asynchronously on the blocking pool (one write in flight, later changes coalesced via
    /// `settings_dirty`; writes ordered by the sequence check in `write_serialized_locked` under
    /// `SettingsStore::save_state`; flushed synchronously on exit) so disk `fsync` never stalls
    /// a 120Hz frame.
    fn mutate_settings(
        &mut self,
        f: impl FnOnce(&mut UserSettings) -> Result<(), String>,
    ) -> Result<Task<Message>, String> {
        let Some(json) = self.settings.update_in_memory(f)? else {
            return Ok(Task::none());
        };
        if self.settings_save_in_flight {
            self.settings_dirty = true;
            return Ok(Task::none());
        }
        Ok(self.spawn_settings_save(json))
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
        let mut geom_changed = false;
        if let Ok(json) = serde_json::to_string(&to_save) {
            let payload = format!("qml:{json}");
            if let Ok(Some(_)) = self.settings.update_in_memory(|s| {
                s.window_geometry = payload;
                Ok(())
            }) {
                geom_changed = true;
            }
        }
        if geom_changed || self.settings_dirty || self.settings_save_in_flight {
            self.settings_save_seq = self.settings_save_seq.wrapping_add(1);
            // Last chance to persist: the in-memory log dies with the process, so report on stderr.
            if let Err(err) = self.settings.save_sequenced(self.settings_save_seq) {
                eprintln!(
                    "financial-calendar: salvataggio impostazioni in chiusura fallito: {err}"
                );
            }
            self.settings_dirty = false;
        }
    }

    fn shutdown_and_exit(&mut self) -> Task<Message> {
        if self.shutting_down {
            return iced::exit();
        }
        self.shutting_down = true;
        self.cancel.cancel();
        self.save_geometry_now();
        let dirty_sources: Vec<CalendarSource> = self
            .pending_cache_saves
            .drain()
            .map(|(src, _)| src)
            .collect();
        for src in dirty_sources {
            if let Some(st) = self.sources.get(&src)
                && !st.events.is_empty()
                && !st.last_refresh.is_empty()
            {
                self.cache_save_seq = self.cache_save_seq.wrapping_add(1);
                if let Err(err) = self.cache.save_sequenced(
                    src,
                    &st.events,
                    &st.last_refresh,
                    self.cache_save_seq,
                ) {
                    eprintln!("financial-calendar: salvataggio cache in chiusura fallito: {err}");
                }
            }
        }
        if let Some(job) = self.export_job.take()
            && let Err(err) = job.run()
        {
            eprintln!("financial-calendar: export in chiusura fallito: {err}");
        }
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
                        let events_for_cache = outcome.events.clone();
                        let ts_for_cache = ts.clone();
                        let cache = self.cache.clone();
                        self.cache_save_seq = self.cache_save_seq.wrapping_add(1);
                        let seq = self.cache_save_seq;
                        self.pending_cache_saves.insert(source, seq);
                        let cache_task = Task::perform(
                            async move {
                                tokio::task::spawn_blocking(move || {
                                    cache.save_sequenced(
                                        source,
                                        &events_for_cache,
                                        &ts_for_cache,
                                        seq,
                                    )
                                })
                                .await
                                .unwrap_or_else(|e| Err(format!("task cache interrotto: {e}")))
                            },
                            move |result| Message::CacheSaved {
                                source,
                                seq,
                                result,
                            },
                        );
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
                        return Task::batch([cache_task, self.check_notifications()]);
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
                let save_task = match self.mutate_settings(|s| {
                    s.active_source = src.as_str().to_string();
                    Ok(())
                }) {
                    Ok(t) => t,
                    Err(err) => return self.show_feedback(err),
                };
                self.focused_header = None;
                self.dragging_header = None;
                self.rebuild_view();
                save_task
            }
            Message::SetRegion(region) => {
                let active = self.settings.data.active_source_enum();
                let save_task = match self.mutate_settings(|s| {
                    s.set_selected_region(active, &region);
                    Ok(())
                }) {
                    Ok(t) => t,
                    Err(err) => return self.show_feedback(err),
                };
                self.rebuild_view();
                save_task
            }
            Message::SetImpact(impact) => {
                let active = self.settings.data.active_source_enum();
                let save_task = match self.mutate_settings(|s| {
                    s.set_selected_impact(active, &impact);
                    Ok(())
                }) {
                    Ok(t) => t,
                    Err(err) => return self.show_feedback(err),
                };
                self.rebuild_view();
                save_task
            }
            Message::SetQuickRange(range) => {
                if range == QuickRange::Manual {
                    self.settings_tz_draft = self.settings.data.timezone_name.clone();
                    self.settings_date_draft = self.settings.data.selected_date.clone();
                    self.show_settings = true;
                    return Task::none();
                }
                let save_task = match self.mutate_settings(|s| {
                    s.selected_date.clear();
                    Ok(())
                }) {
                    Ok(t) => t,
                    Err(err) => return self.show_feedback(err),
                };
                self.quick_range = range;
                self.rebuild_view();
                save_task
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
                let save_task = match self.mutate_settings(|s| {
                    s.set_sort(active, col_key.to_string(), next_dir.to_string());
                    Ok(())
                }) {
                    Ok(t) => t,
                    Err(err) => return self.show_feedback(err),
                };
                self.focused_header = Some(index);
                let prev_top: Vec<(String, String)> = self
                    .view
                    .rows
                    .iter()
                    .take(15)
                    .map(|r| (r.event_name.clone(), r.utc_dt.clone()))
                    .collect();
                let selected = self.selected_identity();
                self.view.resort(col_key, next_dir);
                self.restore_selection(selected);
                if self
                    .view
                    .rows
                    .iter()
                    .take(15)
                    .zip(prev_top.iter())
                    .any(|(a, (name, dt))| a.event_name != *name || a.utc_dt != *dt)
                {
                    self.table_coalesce_rev = self.table_coalesce_rev.wrapping_add(1);
                }
                save_task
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
                let save_task = match self.mutate_settings(|s| s.set_column_order(active, order)) {
                    Ok(t) => t,
                    Err(err) => return self.show_feedback(err),
                };
                self.focused_header = Some(new);
                self.view
                    .reorder_columns(self.settings.data.column_order(active));
                save_task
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
                let distant = self.selected_row.is_some_and(|prev| prev.abs_diff(idx) > 1);
                if self.selected_row != Some(idx) {
                    self.selected_row = Some(idx);
                    if distant {
                        self.table_coalesce_rev = self.table_coalesce_rev.wrapping_add(1);
                    }
                }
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
                let save_task = match self.mutate_settings(|s| {
                    s.auto_refresh_minutes = mins;
                    Ok(())
                }) {
                    Ok(t) => t,
                    Err(err) => return self.show_feedback(err),
                };
                self.logs.info(if mins > 0 {
                    format!("Auto-refresh configurato ogni {mins} minuti")
                } else {
                    "Auto-refresh disattivato".to_string()
                });
                self.rebuild_view();
                save_task
            }
            Message::SetNotificationLead(mins) => {
                let save_task = match self.mutate_settings(|s| {
                    s.high_notification_minutes = mins;
                    Ok(())
                }) {
                    Ok(t) => t,
                    Err(err) => return self.show_feedback(err),
                };
                self.logs.info(if mins > 0 {
                    format!("Notifiche HIGH configurate con anticipo di {mins} minuti")
                } else {
                    "Notifiche HIGH disattivate".to_string()
                });
                Task::batch([save_task, self.check_notifications()])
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
                let rows = self.pending_export_rows.take().unwrap_or_default();
                if self.shutting_down {
                    self.exporting = false;
                    return Task::none();
                }
                let Some(path) = path else {
                    self.exporting = false;
                    return Task::none();
                };
                let job = ExportJob {
                    path: path.clone(),
                    format,
                    rows: Arc::new(rows),
                    done: Arc::new(Mutex::new(false)),
                };
                let bg = job.clone();
                self.export_job = Some(job);
                Task::perform(
                    async move {
                        let result = tokio::task::spawn_blocking(move || bg.run())
                            .await
                            .unwrap_or_else(|e| Err(format!("task export interrotto: {e}")));
                        (format, path, result)
                    },
                    |(format, path, result)| Message::ExportCompleted {
                        format,
                        path,
                        result,
                    },
                )
            }
            Message::ExportCompleted {
                format,
                path,
                result,
            } => {
                self.exporting = false;
                self.export_job = None;
                if self.shutting_down {
                    return Task::none();
                }
                match result {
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
            Message::CacheSaved {
                source,
                seq,
                result,
            } => {
                // A failed write stays pending so the exit flush retries it.
                if result.is_ok() && self.pending_cache_saves.get(&source).copied() == Some(seq) {
                    self.pending_cache_saves.remove(&source);
                }
                if let Err(err) = result {
                    self.logs.warn(format!(
                        "{}: impossibile aggiornare cache: {err}",
                        source.as_str()
                    ));
                }
                Task::none()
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
                        let scale = window::get_scale_factor(id).map(Message::ScaleFactorChanged);
                        if self.maximized {
                            return Task::batch([window::maximize(id, true), scale]);
                        }
                        return scale;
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
                // A settled move/resize may have landed on a monitor with another scale.
                match self.window_id {
                    Some(id) => window::get_scale_factor(id).map(Message::ScaleFactorChanged),
                    None => Task::none(),
                }
            }
            Message::ScaleFactorChanged(scale) => {
                let hidpi = scale > 1.01;
                if hidpi != self.hidpi {
                    self.hidpi = hidpi;
                    self.flag_handles = flag_handles(hidpi);
                    self.chevron_handle = chevron_handle(hidpi);
                }
                Task::none()
            }
            Message::SettingsSaved(result) => {
                self.settings_save_in_flight = false;
                let mut tasks = Vec::new();
                let mut respawned = false;
                if self.settings_dirty && !self.shutting_down {
                    match self.settings.serialize() {
                        Ok(json) => {
                            tasks.push(self.spawn_settings_save(json));
                            respawned = true;
                        }
                        Err(err) => {
                            self.settings_dirty = false;
                            self.logs.warn(&err);
                            tasks.push(self.show_feedback(err));
                        }
                    }
                }
                if let Err(err) = result {
                    self.logs.warn(&err);
                    tasks.push(self.show_feedback(err));
                    // The in-memory change is kept. Unless a newer full snapshot is already being
                    // written, retry it with the next change or on exit (`save_geometry_now`
                    // flushes while `settings_dirty`), without a retry loop.
                    if !respawned {
                        self.settings_dirty = true;
                    }
                }
                Task::batch(tasks)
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
                let save_task = match self.mutate_settings(|s| {
                    s.timezone_name = valid.clone();
                    Ok(())
                }) {
                    Ok(t) => t,
                    Err(err) => return self.show_feedback(err),
                };
                self.settings_tz_draft = valid;
                self.rebuild_view_preserve_partial_damage();
                save_task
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
                let save_task = match self.mutate_settings(|s| {
                    s.selected_date = valid.clone();
                    Ok(())
                }) {
                    Ok(t) => t,
                    Err(err) => return self.show_feedback(err),
                };
                self.settings_date_draft = valid.clone();
                self.quick_range = if valid.is_empty() {
                    QuickRange::All
                } else {
                    QuickRange::Manual
                };
                self.rebuild_view();
                save_task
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
            .baked_plate(!self.hidpi)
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
        let baked = !self.hidpi;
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
            .style(if baked {
                styles::neu_pick_list_baked
            } else {
                styles::neu_pick_list
            })
            .menu_style(styles::neu_pick_list_menu);

        neu_raised_soft(ComboChevron::new(
            picker,
            self.chevron_handle.clone(),
            baked,
        ))
        .radius(ThemeTokens::CONTROL_RADIUS)
        .width(Length::Fixed(width))
        .height(Length::Fixed(40.0))
        .interactive(true)
        .baked_plate(baked)
        .into()
    }

    pub fn view(&self) -> Element<'_, Message> {
        // 1. Header bar (Main.qml:31-43, exact 53px height = 32 + 4 + 17, spacing 5)
        let title_font = Font {
            weight: iced::font::Weight::Semibold,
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
            Space::with_width(Length::Fill),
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
            .baked_plate(!self.hidpi)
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
            container(
                text(format!("{} eventi", self.view.rows.len()))
                    .size(13)
                    .line_height(LH_13)
                    .color(ThemeTokens::MUTED)
                    .wrapping(text::Wrapping::None),
            )
            // Fixed width keeps the toolbar layout stable while counts change; it only grows
            // (one 13px digit advance per extra digit) for counts of 10000 or more.
            .width(Length::Fixed(
                76.0 + 8.0 * self.view.rows.len().to_string().len().saturating_sub(4) as f32,
            ))
            .align_x(Horizontal::Right),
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
            let log_area = container(VirtualLogView::new(self.logs.snapshot()))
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

        // Window theme palette already clears every damage rect to `ThemeTokens::SURFACE`,
        // so omitting a redundant full-screen container background saves 1.12M px overdraw per rect.
        let base: Element<'_, Message> = container(main_col)
            .padding(22)
            .width(Length::Fill)
            .height(Length::Fill)
            .into();

        // Always keep `Stack` as root so toggling the settings modal preserves child[0]'s
        // widget Tree instead of destroying/re-shaping all base text layers (6 -> 1 damage rect).
        let base = ModalBase::new(base, self.show_settings);
        let root: Element<'_, Message> = if self.show_settings {
            stack![base, self.view_settings_modal()].into()
        } else {
            stack![base].into()
        };
        let overlay_signature = u64::from(self.show_settings) | (u64::from(self.show_logs) << 1);
        PresentEpoch::new(root, overlay_signature).into()
    }

    fn view_table_card(&self) -> Element<'_, Message> {
        let cols = &self.view.columns;
        let col_widths: Vec<f32> = cols.iter().map(|&c| column_width(c)).collect();
        let table_w: f32 = col_widths.iter().sum();
        let card_inner_w = (self.window_size.width - 64.0).max(0.0);
        let content_w = table_w.max(card_inner_w);

        // Consolidated 2-layer header bar (height 42px, NeuHeaderDelegate parity across 8/9/10 cols)
        let header: Element<'_, Message> = TableHeader::new(
            cols,
            col_widths.clone(),
            content_w,
            &self.view.sort_key,
            &self.view.sort_direction,
            self.focused_header,
            self.dragging_header,
            Message::HeaderDragStart,
            Message::HeaderHover,
            || Message::HeaderDragEnd,
        )
        .into();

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
            VirtualTable::new(
                &self.view.rows,
                cols,
                col_widths,
                table_w,
                content_w,
                self.selected_row,
                self.table_coalesce_rev,
                &self.flag_handles,
                Message::SelectRow,
            )
            .into()
        };

        let table_inner = column![header, Space::with_height(Length::Fixed(10.0)), body]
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
                Space::with_width(Length::Fill),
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

        let backdrop = mouse_area(ModalBackdrop::new(
            opaque(popup),
            MODAL_BACKDROP,
            ThemeTokens::PANEL_RADIUS,
        ))
        .on_press(Message::CloseSettings);

        // Keep the table/header underneath from scrolling or hovering through the backdrop.
        ModalShield::new(backdrop).into()
    }
}

const FLAG_CODES: [&str; 38] = [
    "USA", "EUR", "JPN", "GBP", "CHF", "CAD", "AUD", "NZD", "CNY", "KRW", "SGD", "HKD", "TWD",
    "MXN", "BRL", "ZAR", "SEK", "NOK", "DKK", "PLN", "CZK", "HUF", "TRY", "RUB", "THB", "MYR",
    "IDN", "PHP", "INR", "ILS", "SAR", "AED", "ARS", "CLP", "COP", "EGP", "QAR", "RON",
];

/// 22x16 flag bitmaps, or their 44x32 rasters on HiDPI (drawn into the same 22x16 logical box).
fn flag_handles(hidpi: bool) -> HashMap<&'static str, adv_image::Handle> {
    FLAG_CODES
        .iter()
        .filter_map(|&code| {
            let handle = if hidpi {
                flag_rgba_44x32(code).map(|b| adv_image::Handle::from_rgba(44, 32, b))
            } else {
                flag_rgba_22x16(code).map(|b| adv_image::Handle::from_rgba(22, 16, b))
            };
            handle.map(|h| (code, h))
        })
        .collect()
}

fn chevron_handle(hidpi: bool) -> adv_image::Handle {
    if hidpi {
        adv_image::Handle::from_rgba(14, 8, CHEVRON_RGBA_14X8)
    } else {
        adv_image::Handle::from_rgba(7, 4, CHEVRON_RGBA_7X4)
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
    iced::stream::channel(2, |mut output| async move {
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
    })
}

#[allow(dead_code)]
fn _unused(_: Container<'_, Message>, _: Padding, _: Border, _: &[&str]) {
    let _ = columns_for(ActiveSource::Combined);
}
