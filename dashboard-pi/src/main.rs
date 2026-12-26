use dashboard_core::board_config::{
    BoardConfig, CalendarConfig, FootballProvider, IdeasConfig, active_competition_indices,
    load_board_config,
};
use dashboard_core::calendar::{CALENDAR_PANEL_ID, CalendarSource, CalendarStore};
use dashboard_core::clock::local_clock;
use dashboard_core::daylight::daylight_window;
use dashboard_core::departures::{
    DepartureFetchError, DeparturesBoard, DeparturesPanelState, DeparturesSource, DeviationsSource,
    RawDeparture, RawDeviation, parse_sl_departures_response, parse_sl_deviations_response,
};
use dashboard_core::flat::{
    CalendarPanelView, DESIGN_WIDTH, FlatDashboardFrame, IdeasPanelView, VersionLabel, Viewport,
    local_civil_now, render_flat_dashboard, use_night_palette,
};
use dashboard_core::ideas::{
    IDEAS_PANEL_ID, IdeasPanelState, IdeasSource, IdeasStore, day_weather, pick_titles,
    picks_with_replacements,
};
use dashboard_core::render::{
    StandingsRenderContext, StationHeaderMeta, StationLayoutInput, add_idea_hit_regions,
    bottom_panel_ids, compute_dashboard_layout, hit_test, selected_panel_index,
};
use dashboard_core::schedule::{
    DisplayPowerControl, DisplayState, OverrideState, active_override_power,
    is_within_display_window, reconcile, resolved_power,
};
use dashboard_core::standings::{
    HighlightlySeasonSource, StandingsBoard, StandingsFetchError, StandingsPanelState,
    StandingsRow, StandingsSource, fetch_highlightly_standings,
    parse_football_data_standings_response, parse_highlightly_current_season_response,
    parse_highlightly_standings_response,
};
use dashboard_core::theme::{Theme, glance_palette, load_display_font, load_sans_font};
use dashboard_core::touch::{
    DisplayContext, TouchConfig, TouchEffect, TouchMode, TouchState, TouchTarget, apply_tap,
    apply_touch, revert_idle,
};
use dashboard_core::weather::{
    WeatherFetchError, WeatherPanelState, WeatherReading, WeatherSnapshotStore, WeatherSource,
    parse_open_meteo_response,
};
use dashboard_pi::cache::DashboardCache;
use dashboard_pi::google_sheets::{GoogleSheetsIdeasSource, IDEAS_POLL_INTERVAL};
use dashboard_pi::http::{MAX_API_RESPONSE_BYTES, percent_encode_path_segment, read_bounded_text};
use dashboard_pi::ical::{CALENDAR_POLL_INTERVAL, IcalCalendarSource};
use dashboard_pi::power::WakeSignal;
use dashboard_pi::telemetry::{self, observe_poll};
use dashboard_pi::update_agent::read_persisted_state;
use dashboard_pi::version::VERSION;
use dashboard_pi::{atomic_fs, cache, power, remote_control};
use jiff::civil::Date;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;
use time::OffsetDateTime;

const WEATHER_REFRESH_INTERVAL: StdDuration = StdDuration::from_secs(15 * 60);
const WEATHER_HTTP_TIMEOUT: StdDuration = StdDuration::from_secs(5);
const DEPARTURES_REFRESH_INTERVAL: StdDuration = StdDuration::from_secs(30);
const DEVIATIONS_REFRESH_INTERVAL: StdDuration = StdDuration::from_secs(120);
const SL_HTTP_TIMEOUT: StdDuration = StdDuration::from_secs(5);
const STANDINGS_REFRESH_INTERVAL: StdDuration = StdDuration::from_secs(60 * 60);
const STANDINGS_HTTP_TIMEOUT: StdDuration = StdDuration::from_secs(10);
const DISPLAY_POWER_RECONCILE_INTERVAL: StdDuration = StdDuration::from_secs(60);
/// Pause between frames. The panel is a clock and countdowns: nothing on it
/// moves faster than the 2 px rotation line, and every frame costs the
/// dashboard, Xwayland and the compositor a full redraw.
const FRAME_PAUSE: StdDuration = StdDuration::from_millis(100);
/// Pause while the screen is blanked: only a tap or a power change matters,
/// and PI-09 allows a tap 1 s to light the panel.
const BLANKED_FRAME_PAUSE: StdDuration = StdDuration::from_millis(200);
/// Pause while the next tap of a multi-tap may come. Macroquad reports at most
/// one press per frame, so quick taps would merge at the normal frame rate.
const MULTI_TAP_FRAME_PAUSE: StdDuration = StdDuration::from_millis(16);
const BOARD_CONFIG_PATH_ENV_VAR: &str = "BOARD_CONFIG_PATH";
const DEFAULT_BOARD_CONFIG_PATH: &str = "board.toml";
const OVERRIDE_FILE_PATH_ENV_VAR: &str = "OVERRIDE_FILE_PATH";
const DEFAULT_OVERRIDE_FILE_PATH: &str = "override-state.json";
const TOUCH_WAKE_FILE_PATH_ENV_VAR: &str = "TOUCH_WAKE_FILE_PATH";
const DEFAULT_TOUCH_WAKE_FILE_PATH: &str = "touch-wake-until.txt";
const DASHBOARD_CACHE_PATH_ENV_VAR: &str = "DASHBOARD_CACHE_PATH";
const DEFAULT_DASHBOARD_CACHE_PATH: &str = "dashboard-cache.json";
const IDEAS_SHEET_ID_ENV_VAR: &str = "IDEAS_SHEET_ID";
const REMOTE_CONTROL_TOKEN_ENV_VAR: &str = "REMOTE_CONTROL_TOKEN";
const REMOTE_CONTROL_BIND_ADDRESS_ENV_VAR: &str = "REMOTE_CONTROL_BIND_ADDRESS";
const REMOTE_CONTROL_BIND_ADDRESS_DEFAULT: &str = "0.0.0.0:8080";
const HEALTH_FILE_PATH_ENV_VAR: &str = "HEALTH_FILE_PATH";
const DEFAULT_HEALTH_FILE_PATH: &str = "health.txt";
const UPDATE_STATE_PATH_ENV_VAR: &str = "UPDATE_STATE_PATH";
const DEFAULT_UPDATE_STATE_PATH: &str = "update-state.json";

#[derive(Clone)]
struct CachePersister {
    path: Arc<PathBuf>,
    save_lock: Arc<Mutex<()>>,
    weather_store: Arc<Mutex<WeatherSnapshotStore>>,
    departures_board: Arc<Mutex<DeparturesBoard>>,
    standings_board: Arc<Mutex<StandingsBoard>>,
    calendar_store: Arc<Mutex<CalendarStore>>,
    ideas_store: Arc<Mutex<IdeasStore>>,
}

impl CachePersister {
    fn save(&self) {
        let _save_guard = self.save_lock.lock().expect("cache save mutex poisoned");
        let weather = self
            .weather_store
            .lock()
            .expect("weather store mutex poisoned")
            .export_snapshot();
        let departures = self
            .departures_board
            .lock()
            .expect("departures board mutex poisoned")
            .export_snapshot();
        let standings = self
            .standings_board
            .lock()
            .expect("standings board mutex poisoned")
            .export_snapshot();
        let calendar = self
            .calendar_store
            .lock()
            .expect("calendar store mutex poisoned")
            .export_snapshot();
        let ideas = self
            .ideas_store
            .lock()
            .expect("ideas store mutex poisoned")
            .export_snapshot();

        let snapshot = DashboardCache {
            weather,
            departures,
            standings,
            calendar,
            ideas,
        };
        if let Err(error) = cache::save_cache_atomic(&self.path, &snapshot) {
            dashboard_pi::log_warn!("dashboard cache save failed: {error}");
        }
    }
}

/// Trims the same way `control.html` trims the token before sending it
/// (`tokenInput.value.trim()`) - an env var with incidental surrounding
/// whitespace (e.g. from a systemd `EnvironmentFile`) must not become a
/// token the browser client can never actually match.
fn parse_remote_control_token(raw: Option<String>) -> Option<String> {
    raw.map(|token| token.trim().to_string())
        .filter(|token| !token.is_empty())
}

/// The sheet set on this device, or `board.toml`'s when it is unset, blank or
/// unusable: a typo there must not take the whole dashboard down.
fn ideas_config(device_sheet: Option<String>, board: Option<IdeasConfig>) -> Option<IdeasConfig> {
    let Some(sheet) = device_sheet.filter(|sheet| !sheet.trim().is_empty()) else {
        return board;
    };
    match IdeasConfig::parse(IDEAS_SHEET_ID_ENV_VAR, &sheet) {
        Ok(ideas) => Some(ideas),
        Err(error) => {
            dashboard_pi::log_warn!("{error}; using board.toml's ideas sheet");
            board
        }
    }
}

fn touch_wake_active(touch_state: &TouchState, now_utc: OffsetDateTime) -> bool {
    touch_state.mode == TouchMode::Wake && touch_state.wake_until.is_some_and(|u| now_utc < u)
}

/// A touch-driven wake already requested its own departures refresh
/// (`touch::wake()` -> `TouchEffect::RefreshDeparturesRequested`,
/// dispatched as soon as the tap is handled); only the display-power
/// reconciliation loop's own schedule/override-driven wake needs this
/// second trigger, or a touch wake during standby fetches twice.
fn should_refresh_departures_on_wake(
    power_was_off: bool,
    power_on: bool,
    touch_wake_active: bool,
) -> bool {
    power_was_off && power_on && !touch_wake_active
}

fn effective_display_power(
    display_state: DisplayState,
    touch_state: &TouchState,
    now_utc: OffsetDateTime,
) -> bool {
    resolved_power(display_state) || touch_wake_active(touch_state, now_utc)
}

fn sync_touch_wake_file(previous_mode: TouchMode, next: &TouchState, touch_wake_path: &Path) {
    if next.mode == TouchMode::Wake {
        if previous_mode != TouchMode::Wake
            && let Some(until) = next.wake_until
            && let Err(error) = power::write_touch_wake_until_atomic(touch_wake_path, until)
        {
            dashboard_pi::log_warn!("touch-wake file write failed: {error}");
        }
    } else if previous_mode == TouchMode::Wake
        && let Err(error) = power::clear_touch_wake_file(touch_wake_path)
    {
        dashboard_pi::log_warn!("touch-wake file clear failed: {error}");
    }
}

fn notify_all_departures(departures_wakes: &HashMap<u32, WakeSignal>) {
    for signal in departures_wakes.values() {
        signal.notify();
    }
}

#[allow(clippy::too_many_arguments)]
fn dispatch_touch_effects(
    effects: &[TouchEffect],
    power_wake: &WakeSignal,
    weather_wake: &WakeSignal,
    departures_wakes: &HashMap<u32, WakeSignal>,
    standings_wakes: &HashMap<String, WakeSignal>,
    calendar_wake: &WakeSignal,
    ideas_wake: &WakeSignal,
) {
    for effect in effects {
        match effect {
            TouchEffect::WakeDisplay => power_wake.notify(),
            TouchEffect::RefreshDeparturesRequested => notify_all_departures(departures_wakes),
            // Changes the picks of the frame being drawn, so the main loop
            // carries it out itself.
            TouchEffect::ReplaceIdea { .. } => {}
            TouchEffect::RequestPanelRefetch { provider } => {
                if provider == "weather" {
                    weather_wake.notify();
                } else if provider == "departures" {
                    notify_all_departures(departures_wakes);
                } else if let Some(site_str) = provider.strip_prefix("departures:") {
                    if let Ok(site_id) = site_str.parse::<u32>()
                        && let Some(signal) = departures_wakes.get(&site_id)
                    {
                        signal.notify();
                    }
                } else if provider == CALENDAR_PANEL_ID {
                    calendar_wake.notify();
                } else if provider == IDEAS_PANEL_ID {
                    ideas_wake.notify();
                } else if provider == "standings" {
                    for signal in standings_wakes.values() {
                        signal.notify();
                    }
                } else if let Some(competition_id) = provider.strip_prefix("standings:")
                    && let Some(signal) = standings_wakes.get(competition_id)
                {
                    signal.notify();
                }
            }
        }
    }
}

fn spawn_calendar_poll_thread(
    calendar: CalendarConfig,
    time_zone: jiff::tz::TimeZone,
    store: Arc<Mutex<CalendarStore>>,
    cache_persister: CachePersister,
    wake_signal: WakeSignal,
) {
    std::thread::spawn(move || {
        let mut source = IcalCalendarSource::new(time_zone);
        loop {
            match observe_poll("calendar", None, || {
                source.fetch_events(&calendar.ical_url_ref)
            }) {
                Ok(events) => {
                    store
                        .lock()
                        .expect("calendar store mutex poisoned")
                        .record_success(events, OffsetDateTime::now_utc());
                    cache_persister.save();
                }
                // Never log event content or the address; the error text
                // carries neither.
                Err(error) => dashboard_pi::log_warn!("calendar fetch failed: {error}"),
            }
            wake_signal.wait_timeout(CALENDAR_POLL_INTERVAL);
        }
    });
}

fn spawn_ideas_poll_thread(
    ideas: IdeasConfig,
    store: Arc<Mutex<IdeasStore>>,
    cache_persister: CachePersister,
    wake_signal: WakeSignal,
) {
    std::thread::spawn(move || {
        let mut source = GoogleSheetsIdeasSource::new();
        loop {
            match observe_poll("ideas", None, || source.fetch_ideas(&ideas.spreadsheet_id)) {
                Ok(bank) => {
                    if bank.skipped_rows > 0 {
                        dashboard_pi::log_warn!(
                            "ideas sheet: {} rows could not be read",
                            bank.skipped_rows
                        );
                    }
                    store
                        .lock()
                        .expect("ideas store mutex poisoned")
                        .record_success(bank, OffsetDateTime::now_utc());
                    cache_persister.save();
                }
                Err(error) => dashboard_pi::log_warn!("ideas fetch failed: {error}"),
            }
            wake_signal.wait_timeout(IDEAS_POLL_INTERVAL);
        }
    });
}

struct OpenMeteoWeatherSource {
    client: reqwest::blocking::Client,
    latitude: f64,
    longitude: f64,
}

impl OpenMeteoWeatherSource {
    fn new(latitude: f64, longitude: f64) -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(WEATHER_HTTP_TIMEOUT)
            .build()
            .expect("reqwest client must build");
        Self {
            client,
            latitude,
            longitude,
        }
    }
}

impl WeatherSource for OpenMeteoWeatherSource {
    fn fetch(&mut self) -> Result<WeatherReading, WeatherFetchError> {
        let url = format!(
            "https://api.open-meteo.com/v1/forecast?latitude={}&longitude={}&current=temperature_2m,relative_humidity_2m&hourly=precipitation_probability,weather_code,temperature_2m&daily=precipitation_probability_max&forecast_days=2&timezone=auto",
            self.latitude, self.longitude
        );
        let response = self
            .client
            .get(&url)
            .send()
            .map_err(|error| WeatherFetchError::MissingData(error.to_string()))?
            .error_for_status()
            .map_err(|error| WeatherFetchError::MissingData(error.to_string()))?;
        let body = read_bounded_text(response, MAX_API_RESPONSE_BYTES)
            .map_err(WeatherFetchError::MissingData)?;
        parse_open_meteo_response(&body)
    }
}

/// Tells the update agent this build started, by writing its version to the
/// health file the agent waits for.
fn report_healthy(health_path: &Path) {
    if let Err(error) = atomic_fs::write_bytes_atomic(health_path, VERSION.as_bytes()) {
        dashboard_pi::log_error!(
            "could not write health file {}: {error}",
            health_path.display()
        );
    }
}

fn spawn_weather_refresh_thread(
    mut source: OpenMeteoWeatherSource,
    store: Arc<Mutex<WeatherSnapshotStore>>,
    wake_signal: WakeSignal,
    cache_persister: CachePersister,
) {
    std::thread::spawn(move || {
        loop {
            match observe_poll("weather", None, || source.fetch()) {
                Ok(reading) => {
                    {
                        let mut guard = store.lock().expect("weather store mutex poisoned");
                        guard.record_success(reading);
                    }
                    cache_persister.save();
                }
                Err(error) => dashboard_pi::log_warn!("weather fetch failed: {error}"),
            }
            wake_signal.wait_timeout(WEATHER_REFRESH_INTERVAL);
        }
    });
}

struct SlDeparturesSource {
    client: reqwest::blocking::Client,
    time_zone: String,
}

impl SlDeparturesSource {
    fn new(time_zone: String) -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(SL_HTTP_TIMEOUT)
            .build()
            .expect("reqwest client must build");
        Self { client, time_zone }
    }
}

impl DeparturesSource for SlDeparturesSource {
    fn fetch_departures(&mut self, site_id: u32) -> Result<Vec<RawDeparture>, DepartureFetchError> {
        let url = format!("https://transport.integration.sl.se/v1/sites/{site_id}/departures");
        let response = self
            .client
            .get(&url)
            .send()
            .map_err(|error| DepartureFetchError::MissingData(error.to_string()))?
            .error_for_status()
            .map_err(|error| DepartureFetchError::MissingData(error.to_string()))?;
        let body = read_bounded_text(response, MAX_API_RESPONSE_BYTES)
            .map_err(DepartureFetchError::MissingData)?;
        parse_sl_departures_response(&body, &self.time_zone)
    }
}

struct SlDeviationsSource {
    client: reqwest::blocking::Client,
}

impl SlDeviationsSource {
    fn new() -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(SL_HTTP_TIMEOUT)
            .build()
            .expect("reqwest client must build");
        Self { client }
    }
}

impl DeviationsSource for SlDeviationsSource {
    fn fetch_deviations(&mut self, site_id: u32) -> Result<Vec<RawDeviation>, DepartureFetchError> {
        let url = format!("https://deviations.integration.sl.se/v1/messages?site={site_id}");
        let response = self
            .client
            .get(&url)
            .send()
            .map_err(|error| DepartureFetchError::MissingData(error.to_string()))?
            .error_for_status()
            .map_err(|error| DepartureFetchError::MissingData(error.to_string()))?;
        let body = read_bounded_text(response, MAX_API_RESPONSE_BYTES)
            .map_err(DepartureFetchError::MissingData)?;
        parse_sl_deviations_response(&body)
    }
}

fn spawn_departures_refresh_threads(
    board_config: &BoardConfig,
    board: Arc<Mutex<DeparturesBoard>>,
    wake_signals: &HashMap<u32, WakeSignal>,
    cache_persister: CachePersister,
) {
    let site_ids: HashSet<u32> = board_config
        .stations
        .iter()
        .map(|station| station.site_id)
        .collect();
    let time_zone = board_config.time_zone.clone();

    for site_id in site_ids.clone() {
        let board = Arc::clone(&board);
        let wake_signal = wake_signals
            .get(&site_id)
            .cloned()
            .unwrap_or_else(WakeSignal::new);
        let persister = cache_persister.clone();
        let mut source = SlDeparturesSource::new(time_zone.clone());
        std::thread::spawn(move || {
            loop {
                match observe_poll("departures", Some(&site_id.to_string()), || {
                    source.fetch_departures(site_id)
                }) {
                    Ok(departures) => {
                        {
                            let mut guard = board.lock().expect("departures board mutex poisoned");
                            guard.record_departures_success(
                                site_id,
                                departures,
                                OffsetDateTime::now_utc(),
                            );
                        }
                        persister.save();
                    }
                    Err(error) => dashboard_pi::log_warn!(
                        "departures fetch failed for site {site_id}: {error}"
                    ),
                }
                wake_signal.wait_timeout(DEPARTURES_REFRESH_INTERVAL);
            }
        });
    }

    for site_id in site_ids {
        let board = Arc::clone(&board);
        let persister = cache_persister.clone();
        let mut source = SlDeviationsSource::new();
        std::thread::spawn(move || {
            loop {
                match observe_poll("deviations", Some(&site_id.to_string()), || {
                    source.fetch_deviations(site_id)
                }) {
                    Ok(deviations) => {
                        {
                            let mut guard = board.lock().expect("departures board mutex poisoned");
                            guard.record_deviations_success_at(
                                site_id,
                                deviations,
                                OffsetDateTime::now_utc(),
                            );
                        }
                        persister.save();
                    }
                    Err(error) => dashboard_pi::log_warn!(
                        "deviations fetch failed for site {site_id}: {error}"
                    ),
                }
                std::thread::sleep(DEVIATIONS_REFRESH_INTERVAL);
            }
        });
    }
}

/// A key set to a blank string (e.g. an empty `EnvironmentFile` entry) must
/// fail the same way an unset one does, rather than being sent to the
/// upstream API as an empty credential and surfacing as a confusing 401.
fn required_api_key(env_var: &str, raw: Option<String>) -> Result<String, StandingsFetchError> {
    raw.map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| StandingsFetchError::MissingData(format!("{env_var} is not set")))
}

struct FootballDataStandingsSource {
    client: reqwest::blocking::Client,
    api_key: Result<String, StandingsFetchError>,
}

impl FootballDataStandingsSource {
    fn new() -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(STANDINGS_HTTP_TIMEOUT)
            .build()
            .expect("reqwest client must build");
        let env_var = "FOOTBALL_DATA_ORG_API_KEY";
        let api_key = required_api_key(env_var, std::env::var(env_var).ok());
        Self { client, api_key }
    }
}

impl StandingsSource for FootballDataStandingsSource {
    fn fetch_standings(
        &mut self,
        competition_code: &str,
    ) -> Result<Vec<StandingsRow>, StandingsFetchError> {
        let api_key = self.api_key.clone()?;
        let url = format!(
            "https://api.football-data.org/v4/competitions/{}/standings",
            percent_encode_path_segment(competition_code)
        );
        let response = self
            .client
            .get(&url)
            .header("X-Auth-Token", api_key)
            .send()
            .map_err(|error| StandingsFetchError::MissingData(error.to_string()))?
            .error_for_status()
            .map_err(|error| StandingsFetchError::MissingData(error.to_string()))?;
        let body = read_bounded_text(response, MAX_API_RESPONSE_BYTES)
            .map_err(StandingsFetchError::MissingData)?;
        parse_football_data_standings_response(&body)
    }
}

struct HighlightlyStandingsSource {
    client: reqwest::blocking::Client,
    api_key: Result<String, StandingsFetchError>,
}

impl HighlightlyStandingsSource {
    fn new() -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(STANDINGS_HTTP_TIMEOUT)
            .build()
            .expect("reqwest client must build");
        let env_var = "HIGHLIGHTLY_API_KEY";
        let api_key = required_api_key(env_var, std::env::var(env_var).ok());
        Self { client, api_key }
    }
}

impl HighlightlySeasonSource for HighlightlyStandingsSource {
    fn resolve_current_season(&mut self, league_id: &str) -> Result<String, StandingsFetchError> {
        let api_key = self.api_key.clone()?;
        let url = format!(
            "https://soccer.highlightly.net/leagues/{}",
            percent_encode_path_segment(league_id)
        );
        let response = self
            .client
            .get(&url)
            .header("x-rapidapi-key", api_key)
            .send()
            .map_err(|error| StandingsFetchError::MissingData(error.to_string()))?
            .error_for_status()
            .map_err(|error| StandingsFetchError::MissingData(error.to_string()))?;
        let body = read_bounded_text(response, MAX_API_RESPONSE_BYTES)
            .map_err(StandingsFetchError::MissingData)?;
        parse_highlightly_current_season_response(&body)
    }

    fn fetch_standings_for_season(
        &mut self,
        league_id: &str,
        season: &str,
    ) -> Result<Vec<StandingsRow>, StandingsFetchError> {
        let api_key = self.api_key.clone()?;
        let url = format!(
            "https://soccer.highlightly.net/standings?leagueId={}&season={}",
            percent_encode_path_segment(league_id),
            percent_encode_path_segment(season)
        );
        let response = self
            .client
            .get(&url)
            .header("x-rapidapi-key", api_key)
            .send()
            .map_err(|error| StandingsFetchError::MissingData(error.to_string()))?
            .error_for_status()
            .map_err(|error| StandingsFetchError::MissingData(error.to_string()))?;
        let body = read_bounded_text(response, MAX_API_RESPONSE_BYTES)
            .map_err(StandingsFetchError::MissingData)?;
        parse_highlightly_standings_response(&body)
    }
}

impl StandingsSource for HighlightlyStandingsSource {
    fn fetch_standings(
        &mut self,
        league_id: &str,
    ) -> Result<Vec<StandingsRow>, StandingsFetchError> {
        fetch_highlightly_standings(self, league_id)
    }
}

fn spawn_standings_refresh_threads(
    board_config: &BoardConfig,
    board: Arc<Mutex<StandingsBoard>>,
    wake_signals: &HashMap<String, WakeSignal>,
    cache_persister: CachePersister,
) {
    for competition in &board_config.competitions {
        let board = Arc::clone(&board);
        let competition_id = competition.id.clone();
        let provider = competition.provider;
        let wake_signal = wake_signals
            .get(&competition_id)
            .cloned()
            .unwrap_or_else(WakeSignal::new);
        let persister = cache_persister.clone();
        let provider_request_id = match provider {
            FootballProvider::FootballDataOrg => competition.competition_code.clone(),
            FootballProvider::Highlightly => competition
                .highlightly_league_id
                .expect("board_config.rs guarantees highlightly_league_id for highlightly")
                .to_string(),
        };
        std::thread::spawn(move || {
            let mut source: Box<dyn StandingsSource> = match provider {
                FootballProvider::FootballDataOrg => Box::new(FootballDataStandingsSource::new()),
                FootballProvider::Highlightly => Box::new(HighlightlyStandingsSource::new()),
            };
            loop {
                match observe_poll("standings", Some(&competition_id), || {
                    source.fetch_standings(&provider_request_id)
                }) {
                    Ok(rows) => {
                        {
                            let mut guard = board.lock().expect("standings board mutex poisoned");
                            guard.record_success(&competition_id, rows, OffsetDateTime::now_utc());
                        }
                        persister.save();
                    }
                    Err(error) => {
                        dashboard_pi::log_warn!(
                            "standings fetch failed for competition {competition_id}: {error}"
                        )
                    }
                }
                wake_signal.wait_timeout(STANDINGS_REFRESH_INTERVAL);
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_display_power_reconciliation_thread(
    board_config: &BoardConfig,
    override_path: Arc<PathBuf>,
    override_cache: Arc<Mutex<Option<OverrideState>>>,
    touch_state: Arc<Mutex<TouchState>>,
    power_wake: WakeSignal,
    departures_wakes: HashMap<u32, WakeSignal>,
    mut power_control: Box<dyn DisplayPowerControl + Send>,
) {
    let time_zone = board_config.time_zone.clone();
    let display_windows = board_config.display_windows.clone();
    std::thread::spawn(move || {
        let mut last_power: Option<bool> = None;
        loop {
            let now_utc = OffsetDateTime::now_utc();
            let override_state = remote_control::read_override_state(&override_path);
            *override_cache
                .lock()
                .expect("override cache mutex poisoned") = override_state;
            let override_active = active_override_power(override_state, now_utc);
            let touch_snapshot = touch_state
                .lock()
                .expect("touch state mutex poisoned")
                .clone();

            match is_within_display_window(&display_windows, &time_zone, now_utc) {
                Ok(schedule_says_awake) => {
                    let state = reconcile(schedule_says_awake, override_active);
                    let power_on = effective_display_power(state, &touch_snapshot, now_utc);
                    if last_power != Some(power_on) {
                        if let Err(error) = power_control.set_power(power_on) {
                            dashboard_pi::log_error!("display power control failed: {error}");
                        } else {
                            if should_refresh_departures_on_wake(
                                last_power == Some(false),
                                power_on,
                                touch_wake_active(&touch_snapshot, now_utc),
                            ) {
                                notify_all_departures(&departures_wakes);
                            }
                            last_power = Some(power_on);
                            telemetry::record_display_power(power_on);
                        }
                    }
                }
                Err(error) => dashboard_pi::log_error!("display-window evaluation failed: {error}"),
            }

            power_wake.wait_timeout(DISPLAY_POWER_RECONCILE_INTERVAL);
        }
    });
}

/// Lets a deployment bind somewhere other than every interface on 8080
/// (e.g. a loopback-only address behind a reverse proxy) without a
/// rebuild; an unset or blank override keeps today's default.
fn remote_control_bind_address(raw: Option<String>) -> String {
    raw.filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| REMOTE_CONTROL_BIND_ADDRESS_DEFAULT.to_string())
}

fn spawn_remote_control_server(state: remote_control::RemoteControlState) {
    let bind_address =
        remote_control_bind_address(std::env::var(REMOTE_CONTROL_BIND_ADDRESS_ENV_VAR).ok());
    std::thread::spawn(move || {
        let runtime = match remote_control::server_runtime() {
            Ok(runtime) => runtime,
            Err(error) => {
                dashboard_pi::log_error!("remote-control server runtime failed to start: {error}");
                return;
            }
        };
        runtime.block_on(async move {
            let router = remote_control::remote_control_router(state);
            match tokio::net::TcpListener::bind(&bind_address).await {
                Ok(listener) => {
                    if let Err(error) = axum::serve(listener, router).await {
                        dashboard_pi::log_error!("remote-control server failed: {error}");
                    }
                }
                Err(error) => {
                    dashboard_pi::log_error!("remote-control server failed to bind: {error}");
                }
            }
        });
    });
}

/// How long to wait before presenting the frame just drawn. Presenting is what
/// the wait delays, so a frame that answers a tap goes out at once.
fn frame_pause(blanked: bool, tapped: bool, awaits_multi_tap: bool) -> StdDuration {
    if blanked {
        BLANKED_FRAME_PAUSE
    } else if tapped {
        StdDuration::ZERO
    } else if awaits_multi_tap {
        MULTI_TAP_FRAME_PAUSE
    } else {
        FRAME_PAUSE
    }
}

fn collect_frame_taps() -> Vec<(f32, f32)> {
    let touch_points: Vec<(f32, f32)> = macroquad::input::touches()
        .into_iter()
        .filter(|touch| touch.phase == macroquad::input::TouchPhase::Started)
        .map(|touch| (touch.position.x, touch.position.y))
        .collect();
    if !touch_points.is_empty() {
        return touch_points;
    }
    if macroquad::input::is_mouse_button_pressed(macroquad::input::MouseButton::Left) {
        return vec![macroquad::input::mouse_position()];
    }
    Vec::new()
}

fn window_conf() -> macroquad::window::Conf {
    macroquad::window::Conf {
        window_title: "pi-dashboard".to_string(),
        window_width: 1200,
        window_height: 1920,
        fullscreen: std::env::var("PI_DASHBOARD_WINDOWED").is_err(),
        ..Default::default()
    }
}

#[macroquad::main(window_conf)]
async fn main() {
    dashboard_pi::http::install_ring_crypto_provider();
    // Kept for the process lifetime: the dashboard runs until it's killed,
    // and its last minute of telemetry is not worth delaying a restart for.
    let _telemetry = telemetry::init("pi-dashboard");
    telemetry::register_pi_sensors();

    let board_config_path = power::env_path(BOARD_CONFIG_PATH_ENV_VAR, DEFAULT_BOARD_CONFIG_PATH);
    let override_path = Arc::new(power::env_path(
        OVERRIDE_FILE_PATH_ENV_VAR,
        DEFAULT_OVERRIDE_FILE_PATH,
    ));
    let touch_wake_path =
        power::env_path(TOUCH_WAKE_FILE_PATH_ENV_VAR, DEFAULT_TOUCH_WAKE_FILE_PATH);
    let _ = power::clear_touch_wake_file(&touch_wake_path);

    let mut board_config = match load_board_config(&board_config_path) {
        Ok(board_config) => board_config,
        Err(error) => {
            dashboard_pi::log_error!("{error}");
            std::process::exit(1);
        }
    };

    board_config.ideas = ideas_config(
        std::env::var(IDEAS_SHEET_ID_ENV_VAR).ok(),
        board_config.ideas.take(),
    );

    let touch_config = board_config.touch.unwrap_or(TouchConfig {
        enabled: false,
        wake_seconds: TouchConfig::DEFAULT_WAKE_SECONDS,
        idle_timeout_seconds: TouchConfig::DEFAULT_IDLE_TIMEOUT_SECONDS,
    });
    let touch_state = Arc::new(Mutex::new(TouchState::new()));
    let override_cache = Arc::new(Mutex::new(remote_control::read_override_state(
        &override_path,
    )));

    let weather_store = Arc::new(Mutex::new(WeatherSnapshotStore::new()));
    let departures_board = Arc::new(Mutex::new(DeparturesBoard::new()));
    let standings_board = Arc::new(Mutex::new(StandingsBoard::new()));
    let calendar_store = Arc::new(Mutex::new(CalendarStore::new()));
    let ideas_store = Arc::new(Mutex::new(IdeasStore::new()));

    let cache_path = power::env_path(DASHBOARD_CACHE_PATH_ENV_VAR, DEFAULT_DASHBOARD_CACHE_PATH);
    if let Some(cached) = cache::load_cache(&cache_path) {
        if let Some(weather_snapshot) = cached.weather {
            weather_store
                .lock()
                .expect("weather store mutex poisoned")
                .restore_snapshot(weather_snapshot);
        }
        departures_board
            .lock()
            .expect("departures board mutex poisoned")
            .restore_snapshot(cached.departures);
        standings_board
            .lock()
            .expect("standings board mutex poisoned")
            .restore_snapshot(cached.standings);
        calendar_store
            .lock()
            .expect("calendar store mutex poisoned")
            .restore_snapshot(cached.calendar);
        ideas_store
            .lock()
            .expect("ideas store mutex poisoned")
            .restore_snapshot(cached.ideas);
    }

    let cache_persister = CachePersister {
        path: Arc::new(cache_path),
        save_lock: Arc::new(Mutex::new(())),
        weather_store: Arc::clone(&weather_store),
        departures_board: Arc::clone(&departures_board),
        standings_board: Arc::clone(&standings_board),
        calendar_store: Arc::clone(&calendar_store),
        ideas_store: Arc::clone(&ideas_store),
    };

    let power_wake = WakeSignal::new();
    let weather_wake = WakeSignal::new();
    let departures_wakes: HashMap<u32, WakeSignal> = board_config
        .stations
        .iter()
        .map(|station| (station.site_id, WakeSignal::new()))
        .collect();
    let standings_wakes: HashMap<String, WakeSignal> = board_config
        .competitions
        .iter()
        .map(|competition| (competition.id.clone(), WakeSignal::new()))
        .collect();
    let calendar_wake = WakeSignal::new();
    let ideas_wake = WakeSignal::new();

    if let Some(ideas) = board_config.ideas.clone() {
        spawn_ideas_poll_thread(
            ideas,
            Arc::clone(&ideas_store),
            cache_persister.clone(),
            ideas_wake.clone(),
        );
    }

    if let Some(calendar) = board_config.calendar.clone() {
        // Validated as an IANA zone when board.toml was parsed.
        let time_zone = jiff::tz::TimeZone::get(&board_config.time_zone)
            .expect("board time zone was validated at startup");
        spawn_calendar_poll_thread(
            calendar,
            time_zone,
            Arc::clone(&calendar_store),
            cache_persister.clone(),
            calendar_wake.clone(),
        );
    }

    spawn_display_power_reconciliation_thread(
        &board_config,
        Arc::clone(&override_path),
        Arc::clone(&override_cache),
        Arc::clone(&touch_state),
        power_wake.clone(),
        departures_wakes.clone(),
        power::select_display_power_control(),
    );

    let weather_source = OpenMeteoWeatherSource::new(board_config.latitude, board_config.longitude);
    spawn_weather_refresh_thread(
        weather_source,
        Arc::clone(&weather_store),
        weather_wake.clone(),
        cache_persister.clone(),
    );

    spawn_departures_refresh_threads(
        &board_config,
        Arc::clone(&departures_board),
        &departures_wakes,
        cache_persister.clone(),
    );

    spawn_standings_refresh_threads(
        &board_config,
        Arc::clone(&standings_board),
        &standings_wakes,
        cache_persister.clone(),
    );

    match parse_remote_control_token(std::env::var(REMOTE_CONTROL_TOKEN_ENV_VAR).ok()) {
        Some(expected_token) => {
            spawn_remote_control_server(remote_control::RemoteControlState {
                expected_token: Arc::new(expected_token),
                language: board_config.language,
                override_path: Arc::clone(&override_path),
                override_cache: Arc::clone(&override_cache),
                override_write_lock: Arc::new(Mutex::new(())),
                touch_state: Arc::clone(&touch_state),
                power_wake: power_wake.clone(),
                now: Arc::new(OffsetDateTime::now_utc),
                time_zone: Arc::new(board_config.time_zone.clone()),
                display_windows: Arc::new(board_config.display_windows.clone()),
                stations: Arc::new(board_config.stations.clone()),
                competition_ids: Arc::new(
                    board_config
                        .competitions
                        .iter()
                        .map(|competition| competition.id.clone())
                        .collect(),
                ),
                weather_store: Arc::clone(&weather_store),
                departures_board: Arc::clone(&departures_board),
                standings_board: Arc::clone(&standings_board),
                calendar_store: board_config
                    .calendar
                    .is_some()
                    .then(|| Arc::clone(&calendar_store)),
                ideas_store: board_config
                    .ideas
                    .is_some()
                    .then(|| Arc::clone(&ideas_store)),
                started_at: std::time::Instant::now(),
            });
        }
        None => {
            dashboard_pi::log_warn!(
                "{REMOTE_CONTROL_TOKEN_ENV_VAR} is not set: remote-control server disabled"
            )
        }
    }

    let sans_font = load_sans_font().expect("vendored sans font must load");
    let display_font = load_display_font().expect("vendored display font must load");
    let theme = Theme {
        sans: &sans_font,
        display: &display_font,
        lang: board_config.language,
    };

    let mut daylight_date: Option<Date> = None;
    let mut daylight = None;

    let health_path = power::env_path(HEALTH_FILE_PATH_ENV_VAR, DEFAULT_HEALTH_FILE_PATH);
    let rollback_notice = read_persisted_state(&power::env_path(
        UPDATE_STATE_PATH_ENV_VAR,
        DEFAULT_UPDATE_STATE_PATH,
    ))
    .and_then(|state| state.rollback_notice(board_config.language));
    let version_text = match &rollback_notice {
        Some(notice) => format!("{VERSION} · {notice}"),
        None => VERSION.to_string(),
    };
    let mut presented_frames: u64 = 0;
    let mut health_reported = false;

    loop {
        // The update agent's health check: written once the first frame
        // has been presented (the previous iteration's next_frame returned).
        if presented_frames == 1 && !health_reported {
            report_healthy(&health_path);
            health_reported = true;
        }
        presented_frames = presented_frames.saturating_add(1);
        let now_utc = OffsetDateTime::now_utc();
        let mut frame_taps = collect_frame_taps();
        let tapped = !frame_taps.is_empty();

        let (mut current_touch, previous_mode) = {
            let mut guard = touch_state.lock().expect("touch state mutex poisoned");
            let previous_mode = guard.mode;
            let reverted = revert_idle(&guard, now_utc, &touch_config);
            *guard = reverted.clone();
            (reverted, previous_mode)
        };
        if previous_mode == TouchMode::Wake && current_touch.mode != TouchMode::Wake {
            sync_touch_wake_file(previous_mode, &current_touch, &touch_wake_path);
            power_wake.notify();
        }

        let schedule_says_awake = is_within_display_window(
            &board_config.display_windows,
            &board_config.time_zone,
            now_utc,
        )
        .inspect_err(|error| dashboard_pi::log_error!("display-window evaluation failed: {error}"))
        .unwrap_or(true);
        let override_state = *override_cache
            .lock()
            .expect("override cache mutex poisoned");
        let override_active = active_override_power(override_state, now_utc);
        let display_state = reconcile(schedule_says_awake, override_active);

        let mut power_on = effective_display_power(display_state, &current_touch, now_utc);
        if !power_on {
            if !frame_taps.is_empty() {
                frame_taps.clear();
                let previous_mode = current_touch.mode;
                let (next_touch, effects) = apply_touch(
                    &current_touch,
                    DisplayContext::Blanked,
                    TouchTarget::Header,
                    now_utc,
                    &touch_config,
                );
                *touch_state.lock().expect("touch state mutex poisoned") = next_touch.clone();
                current_touch = next_touch;
                sync_touch_wake_file(previous_mode, &current_touch, &touch_wake_path);
                dispatch_touch_effects(
                    &effects,
                    &power_wake,
                    &weather_wake,
                    &departures_wakes,
                    &standings_wakes,
                    &calendar_wake,
                    &ideas_wake,
                );
                power_on = effective_display_power(display_state, &current_touch, now_utc);
            }
            if !power_on {
                // A switched-off output may never present a frame, and a
                // release activated meanwhile must not be rolled back for
                // that; reaching this loop is as far as it can be checked.
                if !health_reported {
                    report_healthy(&health_path);
                    health_reported = true;
                }
                macroquad::window::clear_background(macroquad::color::BLACK);
                std::thread::sleep(frame_pause(true, tapped, false));
                macroquad::window::next_frame().await;
                continue;
            }
        }

        match local_clock(&board_config.time_zone, now_utc) {
            Ok(clock) => {
                let weather_state = weather_store
                    .lock()
                    .expect("weather store mutex poisoned")
                    .state(now_utc);

                let local_date = Date::new(clock.year, clock.month as i8, clock.day as i8);
                match &local_date {
                    Ok(today) => {
                        let today = *today;
                        if daylight_date != Some(today) {
                            daylight = daylight_window(
                                &board_config.time_zone,
                                board_config.latitude,
                                board_config.longitude,
                                today,
                            )
                            .inspect_err(|error| {
                                dashboard_pi::log_error!("daylight computation failed: {error}")
                            })
                            .ok();
                            daylight_date = Some(today);
                        }
                    }
                    Err(error) => {
                        dashboard_pi::log_error!("local date computation failed: {error}")
                    }
                }
                let local_date = local_date.ok();

                let station_states: Vec<DeparturesPanelState> = {
                    let board = departures_board
                        .lock()
                        .expect("departures board mutex poisoned");
                    board_config
                        .stations
                        .iter()
                        .map(|station| board.station_state(station, now_utc))
                        .collect()
                };

                let active_competitions =
                    active_competition_indices(&board_config.competitions, local_date);
                let active_ids = bottom_panel_ids(
                    board_config.calendar.is_some(),
                    active_competitions
                        .iter()
                        .map(|&index| board_config.competitions[index].id.as_str()),
                    board_config.ideas.is_some(),
                );
                let mut active_index =
                    selected_panel_index(current_touch.football_index, active_ids.len());
                let mut active_competition_id = active_ids.get(active_index).copied().unwrap_or("");
                let mut standings_state = standings_board
                    .lock()
                    .expect("standings board mutex poisoned")
                    .competition_state(active_competition_id, now_utc);

                let calendar_state = calendar_store
                    .lock()
                    .expect("calendar store mutex poisoned")
                    .state(now_utc);

                let ideas_state = if board_config.ideas.is_some() {
                    ideas_store
                        .lock()
                        .expect("ideas store mutex poisoned")
                        .state(now_utc)
                } else {
                    IdeasPanelState::Unavailable
                };
                let (ideas_bank, ideas_stale_age) = match &ideas_state {
                    IdeasPanelState::Fresh(bank) => (Some(bank), None),
                    IdeasPanelState::Stale { bank, age } => (Some(bank), Some(*age)),
                    IdeasPanelState::Unavailable => (None, None),
                };
                let ideas_weather = day_weather(&weather_state, &clock);
                let current_picks = || {
                    let (bank, date) = ideas_bank.zip(local_date)?;
                    let store = ideas_store.lock().expect("ideas store mutex poisoned");
                    let replaced = store.replaced_on(date);
                    Some(picks_with_replacements(
                        bank,
                        date,
                        &ideas_weather,
                        replaced,
                    ))
                };
                let mut ideas_picks = current_picks();
                let mut idea_titles = pick_titles(ideas_picks.as_deref());
                let bottom_panel_is_stale = |id: &str, standings: &StandingsPanelState| {
                    if id == IDEAS_PANEL_ID {
                        ideas_stale_age.is_some()
                    } else {
                        matches!(standings, StandingsPanelState::Stale { .. })
                    }
                };

                let station_inputs: Vec<StationLayoutInput<'_>> = board_config
                    .stations
                    .iter()
                    .zip(station_states.iter())
                    .map(|(station, state)| StationLayoutInput {
                        site_id: station.site_id,
                        state,
                    })
                    .collect();

                let viewport = Viewport::from_screen();
                let mut layout = compute_dashboard_layout(
                    DESIGN_WIDTH,
                    matches!(weather_state, WeatherPanelState::Stale { .. }),
                    &station_inputs,
                    current_touch.expanded_departure.as_deref(),
                    bottom_panel_is_stale(active_competition_id, &standings_state),
                    active_ids.len(),
                    active_index,
                    active_competition_id,
                );
                if active_competition_id == IDEAS_PANEL_ID {
                    add_idea_hit_regions(
                        &mut layout,
                        DESIGN_WIDTH,
                        &idea_titles,
                        current_touch.expanded_idea.as_deref(),
                        active_ids.len(),
                        active_index,
                    );
                }

                if !frame_taps.is_empty() {
                    let mut touched = false;
                    for (tap_x, tap_y) in frame_taps {
                        let (tap_x, tap_y) = viewport.to_logical(tap_x, tap_y);
                        let (next_touch, effects) = apply_tap(
                            &current_touch,
                            hit_test(&layout, tap_x, tap_y),
                            (tap_x, tap_y),
                            now_utc,
                            &touch_config,
                        );
                        touched |= next_touch != current_touch;
                        current_touch = next_touch;
                        dispatch_touch_effects(
                            &effects,
                            &power_wake,
                            &weather_wake,
                            &departures_wakes,
                            &standings_wakes,
                            &calendar_wake,
                            &ideas_wake,
                        );
                        for effect in effects {
                            if let (TouchEffect::ReplaceIdea { title }, Some(date)) =
                                (effect, local_date)
                            {
                                ideas_store
                                    .lock()
                                    .expect("ideas store mutex poisoned")
                                    .replace_pick(title, date);
                                ideas_picks = current_picks();
                                idea_titles = pick_titles(ideas_picks.as_deref());
                                // Off the render thread: the write syncs to disk.
                                let persister = cache_persister.clone();
                                std::thread::spawn(move || persister.save());
                            }
                        }
                    }
                    if touched {
                        *touch_state.lock().expect("touch state mutex poisoned") =
                            current_touch.clone();
                        active_index =
                            selected_panel_index(current_touch.football_index, active_ids.len());
                        active_competition_id = active_ids.get(active_index).copied().unwrap_or("");
                        standings_state = standings_board
                            .lock()
                            .expect("standings board mutex poisoned")
                            .competition_state(active_competition_id, now_utc);
                        layout = compute_dashboard_layout(
                            DESIGN_WIDTH,
                            matches!(weather_state, WeatherPanelState::Stale { .. }),
                            &station_inputs,
                            current_touch.expanded_departure.as_deref(),
                            bottom_panel_is_stale(active_competition_id, &standings_state),
                            active_ids.len(),
                            active_index,
                            active_competition_id,
                        );
                        if active_competition_id == IDEAS_PANEL_ID {
                            add_idea_hit_regions(
                                &mut layout,
                                DESIGN_WIDTH,
                                &idea_titles,
                                current_touch.expanded_idea.as_deref(),
                                active_ids.len(),
                                active_index,
                            );
                        }
                    }
                }

                let station_meta: Vec<StationHeaderMeta<'_>> = board_config
                    .stations
                    .iter()
                    .map(|station| StationHeaderMeta {
                        name: &station.name,
                        site_id: station.site_id,
                        mode: station.mode,
                        walk_time_min: station.walk_time_min,
                    })
                    .collect();
                render_flat_dashboard(
                    &FlatDashboardFrame {
                        clock: &clock,
                        weather: &weather_state,
                        stations: &station_meta,
                        layout: &layout,
                        daylight: daylight.as_ref(),
                        palette: glance_palette(use_night_palette(
                            daylight.as_ref(),
                            local_civil_now(&clock),
                        )),
                        standings: (!active_ids.is_empty()).then(|| StandingsRenderContext {
                            competition_label: active_competition_id,
                            panel_count: active_ids.len(),
                            active_index,
                            followed_team: board_config
                                .competitions
                                .iter()
                                .find(|competition| competition.id == active_competition_id)
                                .and_then(|competition| competition.followed_team.as_deref()),
                        }),
                        standings_state: &standings_state,
                        calendar: (active_competition_id == CALENDAR_PANEL_ID).then_some(
                            CalendarPanelView {
                                state: &calendar_state,
                                now: now_utc,
                                time_zone: &board_config.time_zone,
                            },
                        ),
                        ideas: (active_competition_id == IDEAS_PANEL_ID).then_some(
                            IdeasPanelView {
                                picks: ideas_picks.as_deref(),
                                expanded: current_touch.expanded_idea.as_deref(),
                                stale_age: ideas_stale_age,
                                skipped_rows: ideas_bank.map_or(0, |bank| bank.skipped_rows),
                            },
                        ),
                        version: Some(VersionLabel {
                            text: &version_text,
                            warn: rollback_notice.is_some(),
                        }),
                        viewport,
                    },
                    &theme,
                );
            }
            Err(error) => dashboard_pi::log_error!("clock computation failed: {error}"),
        }

        // miniquad swaps buffers after every frame and only vsync limits it,
        // so an idle dashboard has to wait here rather than skip drawing.
        std::thread::sleep(frame_pause(
            false,
            tapped,
            current_touch.awaits_multi_tap(now_utc),
        ));
        macroquad::window::next_frame().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dashboard_core::schedule::OverridePower;
    use dashboard_core::touch::{TouchEffect, TouchMode, TouchState};

    #[test]
    fn an_idle_dashboard_draws_at_most_ten_frames_a_second() {
        assert!(frame_pause(false, false, false) >= StdDuration::from_millis(100));
        assert!(frame_pause(true, false, false) >= StdDuration::from_millis(100));
    }

    #[test]
    fn a_frame_that_answers_a_tap_is_presented_at_once() {
        assert_eq!(frame_pause(false, true, false), StdDuration::ZERO);
        assert_eq!(frame_pause(false, true, true), StdDuration::ZERO);
    }

    #[test]
    fn input_is_polled_fast_enough_to_tell_quick_taps_apart() {
        assert!(frame_pause(false, false, true) <= StdDuration::from_millis(20));
    }

    #[test]
    fn the_devices_ideas_sheet_replaces_the_boards_unless_it_is_unusable() {
        let board = || Some(IdeasConfig::parse("test", "board-sheet").unwrap());
        let sheet = |device: Option<&str>, board| {
            ideas_config(device.map(str::to_string), board).map(|ideas| ideas.spreadsheet_id)
        };
        assert_eq!(sheet(Some(" my_sheet "), board()).unwrap(), "my_sheet");
        assert_eq!(sheet(Some("my_sheet"), None).unwrap(), "my_sheet");
        for device in [None, Some(" "), Some("https://docs.google.com/x")] {
            assert_eq!(sheet(device, board()).unwrap(), "board-sheet");
        }
        assert_eq!(sheet(None, None), None);
    }

    #[test]
    fn parse_remote_control_token_treats_empty_and_whitespace_as_unset() {
        assert_eq!(parse_remote_control_token(None), None);
        assert_eq!(parse_remote_control_token(Some(String::new())), None);
        assert_eq!(
            parse_remote_control_token(Some("   \t\r\n  ".to_string())),
            None
        );
        assert_eq!(
            parse_remote_control_token(Some("secret-token".to_string())),
            Some("secret-token".to_string())
        );
    }

    #[test]
    fn parse_remote_control_token_trims_surrounding_whitespace_like_the_browser_client_does() {
        // control.html trims the token before sending it
        // (`tokenInput.value.trim()`); an env var with incidental
        // surrounding whitespace must resolve to the same value or the
        // browser client could never successfully authenticate.
        assert_eq!(
            parse_remote_control_token(Some("  secret-token\t\n".to_string())),
            Some("secret-token".to_string())
        );
    }

    #[test]
    fn required_api_key_rejects_a_blank_value_the_same_as_an_unset_one() {
        assert!(required_api_key("SOME_API_KEY", None).is_err());
        assert!(required_api_key("SOME_API_KEY", Some("   ".to_string())).is_err());
        assert_eq!(
            required_api_key("SOME_API_KEY", Some("  real-key  ".to_string())).unwrap(),
            "real-key"
        );
    }

    #[test]
    fn remote_control_bind_address_falls_back_to_the_default_when_unset_or_blank() {
        assert_eq!(
            remote_control_bind_address(None),
            REMOTE_CONTROL_BIND_ADDRESS_DEFAULT
        );
        assert_eq!(
            remote_control_bind_address(Some("   ".to_string())),
            REMOTE_CONTROL_BIND_ADDRESS_DEFAULT
        );
        assert_eq!(
            remote_control_bind_address(Some("127.0.0.1:9000".to_string())),
            "127.0.0.1:9000"
        );
    }

    #[test]
    fn effective_display_power_honors_touch_wake_until_expiry() {
        let now = OffsetDateTime::from_unix_timestamp(1_795_600_800).expect("valid timestamp");
        let idle = TouchState::new();
        assert!(!effective_display_power(
            DisplayState::ScheduledStandby,
            &idle,
            now
        ));
        assert!(!effective_display_power(
            DisplayState::ManualOverride(OverridePower::Off),
            &idle,
            now
        ));
        assert!(effective_display_power(DisplayState::Normal, &idle, now));

        let mut awake = TouchState::new();
        awake.mode = TouchMode::Wake;
        awake.wake_until = Some(now + time::Duration::seconds(60));
        assert!(effective_display_power(
            DisplayState::ScheduledStandby,
            &awake,
            now
        ));
        assert!(effective_display_power(
            DisplayState::ManualOverride(OverridePower::Off),
            &awake,
            now
        ));
        assert!(!effective_display_power(
            DisplayState::ScheduledStandby,
            &awake,
            now + time::Duration::seconds(60)
        ));
    }

    #[test]
    fn should_refresh_departures_on_wake_skips_the_duplicate_touch_triggered_refresh() {
        // Schedule/override-driven wake: refresh, as before.
        assert!(should_refresh_departures_on_wake(true, true, false));
        // Touch-driven wake: skip, since touch::wake() already requested
        // its own refresh when the tap was handled.
        assert!(!should_refresh_departures_on_wake(true, true, true));
        // No transition, or turning off: never refresh.
        assert!(!should_refresh_departures_on_wake(false, true, false));
        assert!(!should_refresh_departures_on_wake(true, false, false));
    }

    #[test]
    fn dispatch_touch_effects_notifies_matching_provider_wake_signals() {
        let power_wake = WakeSignal::new();
        let weather_wake = WakeSignal::new();
        let dep_9324 = WakeSignal::new();
        let dep_9325 = WakeSignal::new();
        let standings_sa = WakeSignal::new();
        let calendar_wake = WakeSignal::new();

        let mut departures_wakes = HashMap::new();
        departures_wakes.insert(9324, dep_9324.clone());
        departures_wakes.insert(9325, dep_9325.clone());

        let mut standings_wakes = HashMap::new();
        standings_wakes.insert("serie-a".to_string(), standings_sa.clone());

        let pw = power_wake.clone();
        let ww = weather_wake.clone();
        let d1 = dep_9324.clone();
        let d2 = dep_9325.clone();
        let sw = standings_sa.clone();
        let cw = calendar_wake.clone();

        let h_power = std::thread::spawn(move || pw.wait_timeout(StdDuration::from_secs(2)));
        let h_weather = std::thread::spawn(move || ww.wait_timeout(StdDuration::from_secs(2)));
        let h_dep1 = std::thread::spawn(move || d1.wait_timeout(StdDuration::from_secs(2)));
        let h_dep2 = std::thread::spawn(move || d2.wait_timeout(StdDuration::from_millis(80)));
        let h_standings = std::thread::spawn(move || sw.wait_timeout(StdDuration::from_secs(2)));
        let h_calendar = std::thread::spawn(move || cw.wait_timeout(StdDuration::from_secs(2)));
        let ideas_wake = WakeSignal::new();
        let iw = ideas_wake.clone();
        let h_ideas = std::thread::spawn(move || iw.wait_timeout(StdDuration::from_secs(2)));

        std::thread::sleep(StdDuration::from_millis(20));

        dispatch_touch_effects(
            &[
                TouchEffect::WakeDisplay,
                TouchEffect::RequestPanelRefetch {
                    provider: "weather".to_string(),
                },
                TouchEffect::RequestPanelRefetch {
                    provider: "departures:9324".to_string(),
                },
                TouchEffect::RequestPanelRefetch {
                    provider: "standings:serie-a".to_string(),
                },
                TouchEffect::RequestPanelRefetch {
                    provider: CALENDAR_PANEL_ID.to_string(),
                },
                TouchEffect::RequestPanelRefetch {
                    provider: IDEAS_PANEL_ID.to_string(),
                },
            ],
            &power_wake,
            &weather_wake,
            &departures_wakes,
            &standings_wakes,
            &calendar_wake,
            &ideas_wake,
        );

        assert!(h_power.join().expect("thread must not panic"));
        assert!(h_weather.join().expect("thread must not panic"));
        assert!(h_dep1.join().expect("thread must not panic"));
        assert!(h_calendar.join().expect("thread must not panic"));
        assert!(h_ideas.join().expect("thread must not panic"));
        assert!(!h_dep2.join().expect("thread must not panic"));
        assert!(h_standings.join().expect("thread must not panic"));
    }

    #[test]
    fn dispatch_touch_effects_refresh_departures_wakes_all_sites() {
        let power_wake = WakeSignal::new();
        let weather_wake = WakeSignal::new();
        let dep_9324 = WakeSignal::new();
        let dep_9325 = WakeSignal::new();

        let mut departures_wakes = HashMap::new();
        departures_wakes.insert(9324, dep_9324.clone());
        departures_wakes.insert(9325, dep_9325.clone());
        let standings_wakes = HashMap::new();

        let d1 = dep_9324.clone();
        let d2 = dep_9325.clone();
        let h1 = std::thread::spawn(move || d1.wait_timeout(StdDuration::from_secs(2)));
        let h2 = std::thread::spawn(move || d2.wait_timeout(StdDuration::from_secs(2)));

        std::thread::sleep(StdDuration::from_millis(20));

        dispatch_touch_effects(
            &[TouchEffect::RefreshDeparturesRequested],
            &power_wake,
            &weather_wake,
            &departures_wakes,
            &standings_wakes,
            &WakeSignal::new(),
            &WakeSignal::new(),
        );

        assert!(h1.join().expect("thread must not panic"));
        assert!(h2.join().expect("thread must not panic"));
    }

    #[test]
    fn sync_touch_wake_file_writes_on_wake_entry_and_clears_on_expiry() {
        let path = std::env::temp_dir().join(format!(
            "pi-dashboard-main-touch-wake-{}.txt",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let until = OffsetDateTime::from_unix_timestamp(1_795_600_920).expect("valid timestamp");

        let mut wake_state = TouchState::new();
        wake_state.mode = TouchMode::Wake;
        wake_state.wake_until = Some(until);

        sync_touch_wake_file(TouchMode::Default, &wake_state, &path);
        assert_eq!(power::read_touch_wake_until(&path), Some(until));

        sync_touch_wake_file(TouchMode::Wake, &TouchState::new(), &path);
        assert_eq!(power::read_touch_wake_until(&path), None);

        sync_touch_wake_file(TouchMode::Default, &wake_state, &path);
        assert_eq!(power::read_touch_wake_until(&path), Some(until));
    }
}
