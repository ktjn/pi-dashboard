use crate::atomic_fs;
use crate::power::DisplayEvent;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use dashboard_core::calendar::CalendarPanelState;
use dashboard_core::departures::DeparturesPanelState;
use dashboard_core::ideas::IdeasPanelState;
use dashboard_core::lang::Language;
use dashboard_core::schedule::{
    DisplayState, OverridePower, OverrideState, active_override_power, is_within_display_window,
    next_window_boundary, reconcile, resolved_power,
};
use dashboard_core::standings::StandingsPanelState;
use dashboard_core::touch::{TouchMode, TouchState, clear_wake};
use dashboard_core::weather::WeatherPanelState;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration as StdDuration;
use std::time::Instant;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tower_http::timeout::TimeoutLayer;

/// `override-request`'s `action` vocabulary. `spec.yaml` only specifies the
/// field is a `string`; `pi-dashboard-spec.md`'s PI-08 section describes an
/// "off" request whose override "holds until the next schedule boundary",
/// so `Off`/`On` are the two power directions `reconcile` already knows
/// (`OverridePower`), and `Clear` is the minimal third action needed to let
/// an operator cancel an override early instead of waiting out its expiry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverrideAction {
    On,
    Off,
    Clear,
}

impl OverrideAction {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "on" => Some(Self::On),
            "off" => Some(Self::Off),
            "clear" => Some(Self::Clear),
            _ => None,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct OverrideRequest {
    pub action: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct StatusReport {
    pub state: String,
    pub panel_freshness: String,
    pub uptime_s: u64,
    pub version: String,
}

/// The override file's on-disk shape - `power-schedule-state`'s fields,
/// specialised to what an override actually needs to record (the file's
/// mere presence already implies `current_state = manual-override`).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct OverrideFile {
    power: String,
    override_until: String,
}

#[derive(Debug)]
pub enum OverrideFileError {
    Io(String),
    Malformed(String),
}

impl fmt::Display for OverrideFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(message) => write!(f, "override file I/O failed: {message}"),
            Self::Malformed(message) => write!(f, "override file is malformed: {message}"),
        }
    }
}

impl std::error::Error for OverrideFileError {}

fn write_override_atomic(
    path: &Path,
    power: OverridePower,
    expires_at: OffsetDateTime,
) -> Result<(), OverrideFileError> {
    let file = OverrideFile {
        power: match power {
            OverridePower::On => "on".to_string(),
            OverridePower::Off => "off".to_string(),
        },
        override_until: expires_at
            .format(&Rfc3339)
            .map_err(|error| OverrideFileError::Malformed(error.to_string()))?,
    };
    let contents = serde_json::to_vec(&file)
        .map_err(|error| OverrideFileError::Malformed(error.to_string()))?;

    atomic_fs::write_bytes_atomic(path, &contents)
        .map_err(|error| OverrideFileError::Io(error.to_string()))
}

/// Removes the override file for a `"clear"` action. A missing file is not
/// an error - "no override" is the already-cleared state.
fn clear_override_file(path: &Path) -> Result<(), OverrideFileError> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(OverrideFileError::Io(error.to_string())),
    }
}

/// Reads the override file, if any. A missing file, unreadable file, or
/// malformed contents are all treated as "no override" rather than a
/// propagated error - same resilience posture as the other panels' feeds
/// (`req-resilience-offline`): a corrupt override file must never crash or
/// block the reconciler, it should simply fall back to normal scheduling.
pub fn read_override_state(path: &Path) -> Option<OverrideState> {
    let contents = std::fs::read(path).ok()?;
    let file: OverrideFile = serde_json::from_slice(&contents).ok()?;
    let power = match file.power.as_str() {
        "on" => OverridePower::On,
        "off" => OverridePower::Off,
        _ => return None,
    };
    let expires_at = OffsetDateTime::parse(&file.override_until, &Rfc3339).ok()?;
    Some(OverrideState { power, expires_at })
}

#[derive(Clone)]
pub struct RemoteControlState {
    pub language: Language,
    pub expected_token: Arc<String>,
    pub override_path: Arc<PathBuf>,
    pub override_cache: Arc<Mutex<Option<OverrideState>>>,
    /// Serializes an override file write with the matching `override_cache`
    /// update into one atomic step, so two concurrent `/control` calls can
    /// never interleave as `A:write -> B:write -> A:update_cache (stale) ->
    /// B:update_cache`, leaving the cache holding A's overwritten value
    /// while the file holds B's.
    pub override_write_lock: Arc<Mutex<()>>,
    pub touch_state: Arc<Mutex<TouchState>>,
    /// Notified after a successful override write/clear so the display
    /// power reconciliation thread (`dashboard-pi/src/main.rs`) picks up
    /// the change immediately instead of waiting out its own poll
    /// interval.
    pub power_wake: std::sync::mpsc::Sender<(DisplayEvent, OffsetDateTime)>,
    pub now: Arc<dyn Fn() -> OffsetDateTime + Send + Sync>,
    pub time_zone: Arc<String>,
    pub display_windows: Arc<Vec<dashboard_core::board_config::DisplayWindow>>,
    pub stations: Arc<Vec<dashboard_core::board_config::Station>>,
    pub competition_ids: Arc<Vec<String>>,
    pub weather_store: Arc<Mutex<dashboard_core::weather::WeatherSnapshotStore>>,
    pub departures_board: Arc<Mutex<dashboard_core::departures::DeparturesBoard>>,
    pub standings_board: Arc<Mutex<dashboard_core::standings::StandingsBoard>>,
    /// `None` when no calendar is configured.
    pub calendar_store: Option<Arc<Mutex<dashboard_core::calendar::CalendarStore>>>,
    /// `None` when no ideas sheet is configured.
    pub ideas_store: Option<Arc<Mutex<dashboard_core::ideas::IdeasStore>>>,
    pub started_at: Instant,
}

/// The only valid `/control` body is `{"action":"on"|"off"|"clear"}`, a few
/// dozen bytes; axum's 2 MiB default body limit would let an unauthenticated
/// caller force that much buffering before `authorize` ever runs.
const CONTROL_BODY_LIMIT_BYTES: usize = 4 * 1024;
const REQUEST_TIMEOUT: StdDuration = StdDuration::from_secs(if cfg!(test) { 60 } else { 5 });
/// Generic 500 body: the real cause is logged server-side via `log_error!`
/// instead, so a client never sees internal details like a filesystem path
/// or an I/O error message.
const INTERNAL_ERROR_BODY: &str = "internal error";

/// The runtime `remote_control_router` is served on. Single-threaded: this
/// is a small LAN control server on its own OS thread already. The router's
/// request timeout needs the timer: without it every request panics and the
/// client gets an empty reply.
pub fn server_runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_io()
        .enable_time()
        .build()
}

pub fn remote_control_router(state: RemoteControlState) -> Router {
    Router::new()
        .route("/", get(index_handler))
        .route(
            "/control",
            post(control_handler).layer(DefaultBodyLimit::max(CONTROL_BODY_LIMIT_BYTES)),
        )
        .route("/status", get(status_handler))
        .layer(TimeoutLayer::with_status_code(
            StatusCode::SERVICE_UNAVAILABLE,
            REQUEST_TIMEOUT,
        ))
        .with_state(state)
}

/// Serves the small static control client at `/` - PI-08's "static client
/// ... served as static files by the same embedded server at `/`". Built
/// into the binary via `include_str!` rather than read from disk at
/// startup, so there is no separate static-assets directory to deploy or
/// path to get wrong. The page itself requires no token to load; it only
/// sends one with each `/status`/`/control` call it makes from the
/// browser, same as a user hitting those endpoints directly.
///
/// The page carries both languages and shows the one named by its `lang`
/// attribute, which is Swedish in the file.
async fn index_handler(State(state): State<RemoteControlState>) -> Html<String> {
    Html(localized_control_page(state.language))
}

fn localized_control_page(language: Language) -> String {
    include_str!("../web/control.html").replacen(
        CONTROL_PAGE_LANG,
        &format!("<html lang=\"{}\">", language.code()),
        1,
    )
}

const CONTROL_PAGE_LANG: &str = "<html lang=\"sv\">";

/// Delegates to `subtle` rather than a hand-rolled accumulator: a
/// branchless XOR-and-OR loop is the right shape for constant-time
/// comparison, but nothing stops LLVM from "optimizing" it back into a
/// short-circuiting comparison since the compiler has no way to know the
/// timing side-channel matters. `subtle::ConstantTimeEq` uses
/// `black_box`-style barriers specifically to prevent that.
fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    use subtle::ConstantTimeEq;
    left.len() == right.len() && bool::from(left.ct_eq(right))
}

fn authorize(headers: &HeaderMap, expected_token: &str) -> bool {
    if expected_token.is_empty() {
        return false;
    }
    let Some(header_value) = headers.get(header::AUTHORIZATION) else {
        return false;
    };
    let Ok(header_str) = header_value.to_str() else {
        return false;
    };
    let Some(presented) = header_str.strip_prefix("Bearer ") else {
        return false;
    };
    constant_time_eq(presented.as_bytes(), expected_token.as_bytes())
}

async fn control_handler(
    State(state): State<RemoteControlState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if !authorize(&headers, &state.expected_token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let request: OverrideRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(error) => return (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
    };
    let Some(action) = OverrideAction::parse(&request.action) else {
        return (
            StatusCode::BAD_REQUEST,
            format!("'{}' is not a recognized action", request.action),
        )
            .into_response();
    };

    let now_utc = (state.now)();
    let override_path = Arc::clone(&state.override_path);
    let override_cache = Arc::clone(&state.override_cache);
    let write_lock = Arc::clone(&state.override_write_lock);
    let power_wake = state.power_wake.clone();
    let touch_state = Arc::clone(&state.touch_state);
    let updated_override = match action {
        OverrideAction::Clear => {
            let join_result = tokio::task::spawn_blocking(move || {
                let _guard = write_lock
                    .lock()
                    .expect("override write-lock mutex poisoned");
                clear_override_file(&override_path)?;
                *override_cache
                    .lock()
                    .expect("override cache mutex poisoned") = None;
                if power_wake.send((DisplayEvent::Clear, now_utc)).is_err() {
                    crate::log_error!("display event receiver disconnected");
                }
                Ok::<(), OverrideFileError>(())
            })
            .await;
            match join_result {
                Ok(Ok(())) => None,
                Ok(Err(error)) => {
                    crate::log_error!("override file clear failed: {error}");
                    return (StatusCode::INTERNAL_SERVER_ERROR, INTERNAL_ERROR_BODY)
                        .into_response();
                }
                Err(error) => {
                    crate::log_error!("override file clear task failed: {error}");
                    return (StatusCode::INTERNAL_SERVER_ERROR, INTERNAL_ERROR_BODY)
                        .into_response();
                }
            }
        }
        OverrideAction::On | OverrideAction::Off => {
            let power = if action == OverrideAction::On {
                OverridePower::On
            } else {
                OverridePower::Off
            };
            let expires_at =
                match next_window_boundary(&state.display_windows, &state.time_zone, now_utc) {
                    Ok(expires_at) => expires_at,
                    Err(error) => {
                        crate::log_error!("next window boundary computation failed: {error}");
                        return (StatusCode::INTERNAL_SERVER_ERROR, INTERNAL_ERROR_BODY)
                            .into_response();
                    }
                };
            let join_result = tokio::task::spawn_blocking(move || {
                let _guard = write_lock
                    .lock()
                    .expect("override write-lock mutex poisoned");
                write_override_atomic(&override_path, power, expires_at)?;
                let updated = OverrideState { power, expires_at };
                *override_cache
                    .lock()
                    .expect("override cache mutex poisoned") = Some(updated);
                let event = if action == OverrideAction::Off {
                    let mut touch = touch_state.lock().expect("touch state mutex poisoned");
                    *touch = clear_wake(&touch);
                    DisplayEvent::RemoteOff
                } else {
                    DisplayEvent::RemoteOn
                };
                if power_wake.send((event, now_utc)).is_err() {
                    crate::log_error!("display event receiver disconnected");
                }
                Ok::<OverrideState, OverrideFileError>(updated)
            })
            .await;
            match join_result {
                Ok(Ok(updated)) => Some(updated),
                Ok(Err(error)) => {
                    crate::log_error!("override file write failed: {error}");
                    return (StatusCode::INTERNAL_SERVER_ERROR, INTERNAL_ERROR_BODY)
                        .into_response();
                }
                Err(error) => {
                    crate::log_error!("override file write task failed: {error}");
                    return (StatusCode::INTERNAL_SERVER_ERROR, INTERNAL_ERROR_BODY)
                        .into_response();
                }
            }
        }
    };

    Json(build_status_report(&state, updated_override, now_utc)).into_response()
}

async fn status_handler(State(state): State<RemoteControlState>, headers: HeaderMap) -> Response {
    if !authorize(&headers, &state.expected_token) {
        return StatusCode::UNAUTHORIZED.into_response();
    }

    let override_path = Arc::clone(&state.override_path);
    let override_state =
        match tokio::task::spawn_blocking(move || read_override_state(&override_path)).await {
            Ok(override_state) => override_state,
            Err(error) => {
                crate::log_error!("override file read task failed: {error}");
                return (StatusCode::INTERNAL_SERVER_ERROR, INTERNAL_ERROR_BODY).into_response();
            }
        };
    *state
        .override_cache
        .lock()
        .expect("override cache mutex poisoned") = override_state;

    let now_utc = (state.now)();
    Json(build_status_report(&state, override_state, now_utc)).into_response()
}

fn panel_freshness_label(label: &str, fresh: bool, stale: bool) -> String {
    let status = if fresh {
        "fresh"
    } else if stale {
        "stale"
    } else {
        "unavailable"
    };
    format!("{label}={status}")
}

/// Worst-case aggregation across a multi-item panel (every configured
/// station, every configured competition): any single unavailable item
/// makes the whole label `unavailable`, and any stale item (with nothing
/// unavailable) makes it `stale`. The previous "fresh if *any* item is
/// fresh" rule hid a real partial outage -- e.g. one station down while
/// another was fresh reported the whole panel as `fresh`.
fn group_freshness_label(label: &str, items: &[(bool, bool)]) -> String {
    let any_unavailable = items.iter().any(|&(fresh, stale)| !fresh && !stale);
    let any_stale = items.iter().any(|&(_, stale)| stale);
    let status = if items.is_empty() || any_unavailable {
        "unavailable"
    } else if any_stale {
        "stale"
    } else {
        "fresh"
    };
    format!("{label}={status}")
}

fn build_status_report(
    state: &RemoteControlState,
    override_state: Option<OverrideState>,
    now_utc: OffsetDateTime,
) -> StatusReport {
    let override_active = active_override_power(override_state, now_utc);
    let schedule_says_awake =
        is_within_display_window(&state.display_windows, &state.time_zone, now_utc).unwrap_or(true);
    let display_state = reconcile(schedule_says_awake, override_active);

    let touch_wake_active = {
        let touch = state
            .touch_state
            .lock()
            .expect("touch state mutex poisoned");
        touch.mode == TouchMode::Wake && touch.wake_until.is_some_and(|until| until > now_utc)
    };

    let state_label = if touch_wake_active && !resolved_power(display_state) {
        "touch-wake"
    } else {
        match display_state {
            DisplayState::Normal => "normal",
            DisplayState::ScheduledStandby => "scheduled-standby",
            DisplayState::ManualOverride(_) => "manual-override",
        }
    };

    let weather = state
        .weather_store
        .lock()
        .expect("weather store mutex poisoned")
        .state(now_utc);
    let weather_label = panel_freshness_label(
        "weather",
        matches!(weather, WeatherPanelState::Fresh { .. }),
        matches!(weather, WeatherPanelState::Stale { .. }),
    );

    let departures_label = {
        let board = state
            .departures_board
            .lock()
            .expect("departures board mutex poisoned");
        let items: Vec<(bool, bool)> = state
            .stations
            .iter()
            .map(|station| match board.station_state(station, now_utc) {
                DeparturesPanelState::Fresh(_) => (true, false),
                DeparturesPanelState::Stale { .. } => (false, true),
                DeparturesPanelState::Unavailable => (false, false),
            })
            .collect();
        group_freshness_label("departures", &items)
    };

    let standings_label = {
        let board = state
            .standings_board
            .lock()
            .expect("standings board mutex poisoned");
        let items: Vec<(bool, bool)> = state
            .competition_ids
            .iter()
            .map(
                |competition_id| match board.competition_state(competition_id, now_utc) {
                    StandingsPanelState::Fresh(_) => (true, false),
                    StandingsPanelState::Stale { .. } => (false, true),
                    StandingsPanelState::Unavailable => (false, false),
                },
            )
            .collect();
        group_freshness_label("standings", &items)
    };

    let mut labels = vec![weather_label, departures_label, standings_label];
    if let Some(store) = &state.calendar_store {
        let calendar = store
            .lock()
            .expect("calendar store mutex poisoned")
            .state(now_utc);
        labels.push(panel_freshness_label(
            "calendar",
            matches!(calendar, CalendarPanelState::Fresh(_)),
            matches!(calendar, CalendarPanelState::Stale { .. }),
        ));
    }
    if let Some(store) = &state.ideas_store {
        let ideas = store
            .lock()
            .expect("ideas store mutex poisoned")
            .state(now_utc);
        labels.push(panel_freshness_label(
            "ideas",
            matches!(ideas, IdeasPanelState::Fresh(_)),
            matches!(ideas, IdeasPanelState::Stale { .. }),
        ));
    }
    let panel_freshness = labels.join(",");

    StatusReport {
        state: state_label.to_string(),
        panel_freshness,
        uptime_s: state.started_at.elapsed().as_secs(),
        version: crate::version::VERSION.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use dashboard_core::board_config::DayType;
    use dashboard_core::departures::DeparturesBoard;
    use dashboard_core::standings::StandingsBoard;
    use dashboard_core::weather::WeatherSnapshotStore;
    use http_body_util::BodyExt;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tower::ServiceExt;

    static UNIQUE_SUFFIX: AtomicU64 = AtomicU64::new(0);

    fn unique_override_path(label: &str) -> PathBuf {
        let suffix = UNIQUE_SUFFIX.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "pi-dashboard-remote-control-test-{label}-{suffix}.json"
        ))
    }

    #[test]
    fn the_control_page_is_served_on_the_runtime_the_app_uses() {
        let router = remote_control_router(test_state(unique_override_path("runtime"), "secret"));
        let response = server_runtime()
            .expect("runtime must build")
            .block_on(router.oneshot(Request::get("/").body(Body::empty()).unwrap()))
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
    }

    fn weekday_windows() -> Vec<dashboard_core::board_config::DisplayWindow> {
        vec![dashboard_core::board_config::DisplayWindow {
            day_type: DayType::Weekday,
            start: time::Time::from_hms(6, 0, 0).expect("valid time"),
            end: time::Time::from_hms(22, 0, 0).expect("valid time"),
        }]
    }

    fn test_state(override_path: PathBuf, expected_token: &str) -> RemoteControlState {
        test_state_with_windows(override_path, expected_token, weekday_windows())
    }

    fn test_state_with_windows(
        override_path: PathBuf,
        expected_token: &str,
        display_windows: Vec<dashboard_core::board_config::DisplayWindow>,
    ) -> RemoteControlState {
        test_state_with_clock(
            override_path,
            expected_token,
            display_windows,
            Arc::new(OffsetDateTime::now_utc),
        )
    }

    fn test_state_with_clock(
        override_path: PathBuf,
        expected_token: &str,
        display_windows: Vec<dashboard_core::board_config::DisplayWindow>,
        now: Arc<dyn Fn() -> OffsetDateTime + Send + Sync>,
    ) -> RemoteControlState {
        RemoteControlState {
            language: Language::Swedish,
            expected_token: Arc::new(expected_token.to_string()),
            override_path: Arc::new(override_path),
            override_cache: Arc::new(Mutex::new(None)),
            override_write_lock: Arc::new(Mutex::new(())),
            touch_state: Arc::new(Mutex::new(TouchState::new())),
            power_wake: std::sync::mpsc::channel().0,
            now,
            time_zone: Arc::new("Europe/Stockholm".to_string()),
            display_windows: Arc::new(display_windows),
            stations: Arc::new(Vec::new()),
            competition_ids: Arc::new(Vec::new()),
            weather_store: Arc::new(Mutex::new(WeatherSnapshotStore::new())),
            departures_board: Arc::new(Mutex::new(DeparturesBoard::new())),
            standings_board: Arc::new(Mutex::new(StandingsBoard::new())),
            calendar_store: None,
            ideas_store: None,
            started_at: Instant::now(),
        }
    }

    fn wednesday_midday_utc() -> OffsetDateTime {
        let date =
            time::Date::from_calendar_date(2026, time::Month::November, 25).expect("valid date");
        let time_of_day = time::Time::from_hms(10, 0, 0).expect("valid time");
        time::PrimitiveDateTime::new(date, time_of_day).assume_utc()
    }

    async fn body_bytes(response: Response) -> Vec<u8> {
        response
            .into_body()
            .collect()
            .await
            .expect("body must be readable")
            .to_bytes()
            .to_vec()
    }

    #[tokio::test]
    async fn the_control_client_is_served_at_root_without_a_token() {
        let override_path = unique_override_path("index-no-token");
        let router = remote_control_router(test_state(override_path, "secret-token"));
        let request = Request::builder()
            .method("GET")
            .uri("/")
            .body(Body::empty())
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(header::CONTENT_TYPE)
                .expect("content-type must be set"),
            "text/html; charset=utf-8",
        );
        let body = String::from_utf8(body_bytes(response).await).expect("body must be utf8");
        assert!(body.contains("pi-dashboard control"));
    }

    #[tokio::test]
    async fn control_rejects_a_request_with_no_authorization_header() {
        let override_path = unique_override_path("no-header");
        let router = remote_control_router(test_state(override_path, "secret-token"));
        let request = Request::builder()
            .method("POST")
            .uri("/control")
            .header("content-type", "application/json")
            .body(Body::from("{\"action\":\"off\"}"))
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn control_rejects_a_request_with_an_invalid_token() {
        let override_path = unique_override_path("bad-token");
        let router = remote_control_router(test_state(override_path, "secret-token"));
        let request = Request::builder()
            .method("POST")
            .uri("/control")
            .header("authorization", "Bearer wrong-token")
            .header("content-type", "application/json")
            .body(Body::from("{\"action\":\"off\"}"))
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn status_rejects_a_request_with_no_authorization_header() {
        let override_path = unique_override_path("status-no-header");
        let router = remote_control_router(test_state(override_path, "secret-token"));
        let request = Request::builder()
            .method("GET")
            .uri("/status")
            .body(Body::empty())
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn status_accepts_a_request_with_a_valid_token() {
        let override_path = unique_override_path("status-valid-token");
        let router = remote_control_router(test_state(override_path, "secret-token"));
        let request = Request::builder()
            .method("GET")
            .uri("/status")
            .header("authorization", "Bearer secret-token")
            .body(Body::empty())
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        assert_eq!(response.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn control_off_writes_an_override_file_the_reconciler_can_read_back() {
        let override_path = unique_override_path("round-trip-off");
        let state = test_state(override_path.clone(), "secret-token");
        let router = remote_control_router(state);
        let request = Request::builder()
            .method("POST")
            .uri("/control")
            .header("authorization", "Bearer secret-token")
            .header("content-type", "application/json")
            .body(Body::from("{\"action\":\"off\"}"))
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = body_bytes(response).await;
        let report: StatusReport =
            serde_json::from_slice(&bytes).expect("response body must be a valid status-report");
        assert_eq!(
            report.state, "manual-override",
            "response body must reflect the applied override state"
        );

        let override_state =
            read_override_state(&override_path).expect("override file must be readable back");
        assert_eq!(override_state.power, OverridePower::Off);
        assert!(override_state.expires_at > OffsetDateTime::now_utc());

        std::fs::remove_file(&override_path).ok();
    }

    #[tokio::test]
    async fn control_off_clears_an_active_touch_wake_and_notifies_power_wake() {
        let override_path = unique_override_path("off-clears-touch-wake");
        let state = test_state(override_path.clone(), "secret-token");
        {
            let mut touch = state.touch_state.lock().expect("touch mutex poisoned");
            touch.mode = TouchMode::Wake;
            touch.wake_until = Some(OffsetDateTime::now_utc() + time::Duration::seconds(120));
        }

        let (sender, events) = std::sync::mpsc::channel();
        let state = RemoteControlState {
            power_wake: sender,
            ..state
        };

        let router = remote_control_router(state.clone());
        let request = Request::builder()
            .method("POST")
            .uri("/control")
            .header("authorization", "Bearer secret-token")
            .header("content-type", "application/json")
            .body(Body::from("{\"action\":\"off\"}"))
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        assert_eq!(response.status(), StatusCode::OK);

        assert!(matches!(
            events.try_recv(),
            Ok((DisplayEvent::RemoteOff, _))
        ));

        let touch = state.touch_state.lock().expect("touch mutex poisoned");
        assert_eq!(touch.mode, TouchMode::Default);
        assert_eq!(touch.wake_until, None);

        std::fs::remove_file(&override_path).ok();
    }

    #[tokio::test]
    async fn control_on_then_clear_removes_the_override_file() {
        let override_path = unique_override_path("round-trip-clear");
        let state = test_state(override_path.clone(), "secret-token");
        let router = remote_control_router(state.clone());
        let on_request = Request::builder()
            .method("POST")
            .uri("/control")
            .header("authorization", "Bearer secret-token")
            .header("content-type", "application/json")
            .body(Body::from("{\"action\":\"on\"}"))
            .expect("request must build");
        router
            .clone()
            .oneshot(on_request)
            .await
            .expect("router must respond");
        assert!(read_override_state(&override_path).is_some());

        let clear_request = Request::builder()
            .method("POST")
            .uri("/control")
            .header("authorization", "Bearer secret-token")
            .header("content-type", "application/json")
            .body(Body::from("{\"action\":\"clear\"}"))
            .expect("request must build");
        let response = router
            .oneshot(clear_request)
            .await
            .expect("router must respond");
        assert_eq!(response.status(), StatusCode::OK);
        let bytes = body_bytes(response).await;
        let report: StatusReport =
            serde_json::from_slice(&bytes).expect("response body must be a valid status-report");
        assert_ne!(
            report.state, "manual-override",
            "response body must reflect that the override was cleared"
        );
        assert!(read_override_state(&override_path).is_none());
    }

    #[tokio::test]
    async fn control_rejects_an_unrecognized_action() {
        let override_path = unique_override_path("bad-action");
        let router = remote_control_router(test_state(override_path, "secret-token"));
        let request = Request::builder()
            .method("POST")
            .uri("/control")
            .header("authorization", "Bearer secret-token")
            .header("content-type", "application/json")
            .body(Body::from("{\"action\":\"explode\"}"))
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn control_rejects_an_oversized_body_before_it_is_fully_buffered() {
        let override_path = unique_override_path("oversized-body");
        let router = remote_control_router(test_state(override_path, "secret-token"));
        let oversized = format!(
            "{{\"action\":\"off\",\"padding\":\"{}\"}}",
            "x".repeat(CONTROL_BODY_LIMIT_BYTES)
        );
        let request = Request::builder()
            .method("POST")
            .uri("/control")
            .header("authorization", "Bearer secret-token")
            .header("content-type", "application/json")
            .body(Body::from(oversized))
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn control_returns_a_generic_500_body_not_the_underlying_io_error() {
        // A directory, not a file: write_override_atomic's rename onto it
        // fails, giving a real OverrideFileError to render into the
        // response -- which must not leak its message (e.g. a filesystem
        // path) to the client.
        let override_dir = unique_override_path("generic-500-body");
        std::fs::create_dir_all(&override_dir).expect("setup dir must be created");
        let router = remote_control_router(test_state(override_dir.clone(), "secret-token"));
        let request = Request::builder()
            .method("POST")
            .uri("/control")
            .header("authorization", "Bearer secret-token")
            .header("content-type", "application/json")
            .body(Body::from("{\"action\":\"off\"}"))
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let bytes = body_bytes(response).await;
        assert_eq!(bytes, INTERNAL_ERROR_BODY.as_bytes());

        std::fs::remove_dir_all(&override_dir).ok();
    }

    /// Any file in `path`'s parent directory whose name starts with `path`'s
    /// own file name and ends in `.tmp` - i.e. a leftover `tmp_path_for`
    /// staging file that was never cleaned up by a successful rename.
    fn leftover_tmp_files(path: &Path) -> Vec<PathBuf> {
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            return Vec::new();
        };
        let Some(parent) = path.parent() else {
            return Vec::new();
        };
        let Ok(entries) = std::fs::read_dir(parent) else {
            return Vec::new();
        };
        entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|candidate| {
                candidate
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with(file_name) && name.ends_with(".tmp"))
            })
            .collect()
    }

    #[test]
    fn write_override_atomic_leaves_no_temp_file_behind_under_concurrent_writers() {
        // Single-writer coverage alone can't discriminate here: a fixed
        // `<path>.tmp` name never collides, and a leftover temp file is
        // vacuously absent in a sequential test too. Spawning several
        // concurrent writer threads against the same path is what actually
        // exercises `tmp_path_for`'s per-call uniqueness and confirms no
        // staging file is ever left behind once every write has
        // completed - not just that a single write happens to clean up.
        let override_path = unique_override_path("atomic-write-concurrent");
        let writer_count = 8;
        let writes_per_writer = 50;

        let mut writers = Vec::new();
        for _ in 0..writer_count {
            let writer_path = override_path.clone();
            writers.push(std::thread::spawn(move || {
                for _ in 0..writes_per_writer {
                    write_override_atomic(
                        &writer_path,
                        OverridePower::On,
                        OffsetDateTime::now_utc() + time::Duration::hours(1),
                    )
                    .expect("write must succeed");
                }
            }));
        }
        for writer in writers {
            writer.join().expect("writer thread must not panic");
        }

        assert!(override_path.exists());
        let state = read_override_state(&override_path).expect("file must parse");
        assert_eq!(state.power, OverridePower::On);
        assert_eq!(
            leftover_tmp_files(&override_path),
            Vec::<PathBuf>::new(),
            "a staging temp file was left behind after all writers finished"
        );

        std::fs::remove_file(&override_path).ok();
    }

    #[test]
    fn concurrent_writers_to_the_same_override_path_never_hit_a_temp_file_rename_collision() {
        // `req-override-concurrency`'s companion failure mode to the
        // torn-read test below: this one is about writer-vs-writer
        // collision on the shared staging file, not writer-vs-reader
        // visibility. A fixed `<path>.tmp` name would let two concurrent
        // writers interleave as
        // `A:write(tmp) -> B:write(tmp) -> A:rename(tmp->path) ->
        // B:rename(tmp->path)`, so B's rename fails with ENOENT because
        // A's rename already consumed the shared tmp file. Every write
        // across every thread must succeed once each writer's temp file is
        // unique.
        let override_path = unique_override_path("writer-collision");
        let writer_count = 8;
        let writes_per_writer = 125;

        let mut writers = Vec::new();
        for i in 0..writer_count {
            let writer_path = override_path.clone();
            writers.push(std::thread::spawn(move || {
                let mut errors = Vec::new();
                for j in 0..writes_per_writer {
                    let power = if (i + j) % 2 == 0 {
                        OverridePower::On
                    } else {
                        OverridePower::Off
                    };
                    let expires_at = OffsetDateTime::now_utc() + time::Duration::hours(1);
                    if let Err(error) = write_override_atomic(&writer_path, power, expires_at) {
                        errors.push(error.to_string());
                    }
                }
                errors
            }));
        }

        let mut all_errors = Vec::new();
        for writer in writers {
            all_errors.extend(writer.join().expect("writer thread must not panic"));
        }

        assert!(
            all_errors.is_empty(),
            "expected zero I/O errors from concurrent writers, got: {all_errors:?}"
        );

        std::fs::remove_file(&override_path).ok();
    }

    #[test]
    fn read_override_state_treats_a_missing_file_as_no_override() {
        let override_path = unique_override_path("missing");
        assert!(read_override_state(&override_path).is_none());
    }

    #[test]
    fn read_override_state_treats_malformed_contents_as_no_override_without_panicking() {
        let override_path = unique_override_path("malformed");
        std::fs::write(&override_path, b"not json").expect("fixture write must succeed");
        assert!(read_override_state(&override_path).is_none());
        std::fs::remove_file(&override_path).ok();
    }

    #[tokio::test]
    async fn status_reports_normal_state_when_nothing_else_is_active() {
        let override_path = unique_override_path("status-normal");
        let fixed_now = wednesday_midday_utc();
        let state = test_state_with_clock(
            override_path,
            "secret-token",
            weekday_windows(),
            Arc::new(move || fixed_now),
        );
        let router = remote_control_router(state);
        let request = Request::builder()
            .method("GET")
            .uri("/status")
            .header("authorization", "Bearer secret-token")
            .body(Body::empty())
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        let bytes = body_bytes(response).await;
        let report: StatusReport =
            serde_json::from_slice(&bytes).expect("response must be a valid status-report");
        assert_eq!(report.state, "normal");
        assert!(report.panel_freshness.contains("weather="));
        assert!(report.panel_freshness.contains("departures="));
        assert!(report.panel_freshness.contains("standings="));
        assert!(!report.panel_freshness.contains("screensaver"));
        assert!(!report.version.is_empty());
        assert!(report.uptime_s < 60);
    }

    #[tokio::test]
    async fn status_reports_calendar_freshness_only_when_a_calendar_is_configured() {
        let override_path = unique_override_path("status-calendar");
        let mut state = test_state(override_path, "secret-token");
        state.calendar_store = Some(Arc::new(Mutex::new(
            dashboard_core::calendar::CalendarStore::new(),
        )));
        let router = remote_control_router(state);
        let request = Request::builder()
            .method("GET")
            .uri("/status")
            .header("authorization", "Bearer secret-token")
            .body(Body::empty())
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        let bytes = body_bytes(response).await;
        let report: StatusReport =
            serde_json::from_slice(&bytes).expect("response must be a valid status-report");
        assert!(report.panel_freshness.contains("calendar=unavailable"));
        assert!(!report.panel_freshness.contains("ideas="));
    }

    #[tokio::test]
    async fn status_reports_ideas_freshness_only_when_an_ideas_sheet_is_configured() {
        let override_path = unique_override_path("status-ideas");
        let mut state = test_state(override_path, "secret-token");
        state.ideas_store = Some(Arc::new(Mutex::new(
            dashboard_core::ideas::IdeasStore::new(),
        )));
        let router = remote_control_router(state);
        let request = Request::builder()
            .method("GET")
            .uri("/status")
            .header("authorization", "Bearer secret-token")
            .body(Body::empty())
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        let bytes = body_bytes(response).await;
        let report: StatusReport =
            serde_json::from_slice(&bytes).expect("response must be a valid status-report");
        assert!(report.panel_freshness.contains("ideas=unavailable"));
    }

    #[tokio::test]
    async fn status_reports_scheduled_standby_when_no_window_is_configured() {
        let override_path = unique_override_path("status-standby");
        let state = test_state_with_windows(override_path, "secret-token", Vec::new());
        let router = remote_control_router(state);
        let request = Request::builder()
            .method("GET")
            .uri("/status")
            .header("authorization", "Bearer secret-token")
            .body(Body::empty())
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        let bytes = body_bytes(response).await;
        let report: StatusReport =
            serde_json::from_slice(&bytes).expect("response must be a valid status-report");
        assert_eq!(report.state, "scheduled-standby");
    }

    #[test]
    fn authorize_rejects_empty_expected_token() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::AUTHORIZATION,
            "Bearer ".parse().expect("valid header"),
        );
        assert!(!authorize(&headers, ""));
    }

    #[test]
    fn constant_time_eq_compares_equal_and_unequal_slices() {
        assert!(constant_time_eq(b"secret-token", b"secret-token"));
        assert!(!constant_time_eq(b"secret-token", b"secret-tokeN"));
        assert!(!constant_time_eq(b"secret", b"secret-token"));
        assert!(!constant_time_eq(b"secret-token", b"secret"));
        assert!(!constant_time_eq(b"", b"a"));
        assert!(!constant_time_eq(b"a", b""));
        assert!(!constant_time_eq(b"abc", b"abc\0"));
        assert!(constant_time_eq(b"", b""));
    }

    #[test]
    fn group_freshness_label_reports_the_worst_item_not_the_best() {
        const FRESH: (bool, bool) = (true, false);
        const STALE: (bool, bool) = (false, true);
        const UNAVAILABLE: (bool, bool) = (false, false);

        // Worst-case, not best-case: one fresh station alongside one down
        // station must still surface the outage, not report "fresh".
        assert_eq!(
            group_freshness_label("departures", &[FRESH, UNAVAILABLE]),
            "departures=unavailable"
        );
        assert_eq!(
            group_freshness_label("departures", &[FRESH, STALE]),
            "departures=stale"
        );
        assert_eq!(
            group_freshness_label("departures", &[FRESH, FRESH]),
            "departures=fresh"
        );
        assert_eq!(
            group_freshness_label("departures", &[STALE, UNAVAILABLE]),
            "departures=unavailable"
        );
        assert_eq!(
            group_freshness_label("departures", &[]),
            "departures=unavailable"
        );
    }

    #[tokio::test]
    async fn status_version_reflects_running_binary_not_staged_candidate() {
        let override_path = unique_override_path("status-version-not-staged");
        let fixed_now = wednesday_midday_utc();
        let state = test_state_with_clock(
            override_path,
            "secret-token",
            weekday_windows(),
            Arc::new(move || fixed_now),
        );
        let router = remote_control_router(state);
        let request = Request::builder()
            .method("GET")
            .uri("/status")
            .header("authorization", "Bearer secret-token")
            .body(Body::empty())
            .expect("request must build");
        let response = router.oneshot(request).await.expect("router must respond");
        assert_eq!(response.status(), StatusCode::OK);
        let report: StatusReport = serde_json::from_slice(&body_bytes(response).await)
            .expect("response must be a valid status-report");

        // The version is compiled into the running binary; staged or
        // rolled-back candidates live only in the update agent's state file.
        assert_eq!(report.version, crate::version::VERSION);
        assert!(report.version.ends_with("-dev") || report.version.starts_with('v'));
    }

    #[tokio::test]
    async fn status_reports_touch_wake_during_standby_and_reverts_when_expired() {
        let override_path = unique_override_path("status-touch-wake");
        let current_time = Arc::new(Mutex::new(wednesday_midday_utc()));
        let clock_ref = Arc::clone(&current_time);
        let state = test_state_with_clock(
            override_path,
            "secret-token",
            Vec::new(),
            Arc::new(move || *clock_ref.lock().expect("clock mutex poisoned")),
        );
        {
            let mut touch = state.touch_state.lock().expect("touch mutex poisoned");
            touch.mode = TouchMode::Wake;
            touch.wake_until = Some(wednesday_midday_utc() + time::Duration::seconds(120));
        }

        let router = remote_control_router(state.clone());
        let request = Request::builder()
            .method("GET")
            .uri("/status")
            .header("authorization", "Bearer secret-token")
            .body(Body::empty())
            .expect("request must build");
        let response = router
            .clone()
            .oneshot(request)
            .await
            .expect("router must respond");
        let report: StatusReport = serde_json::from_slice(&body_bytes(response).await)
            .expect("response must be a valid status-report");
        assert_eq!(report.state, "touch-wake");

        *current_time.lock().expect("clock mutex poisoned") =
            wednesday_midday_utc() + time::Duration::seconds(121);
        let expired_request = Request::builder()
            .method("GET")
            .uri("/status")
            .header("authorization", "Bearer secret-token")
            .body(Body::empty())
            .expect("request must build");
        let expired_response = router
            .oneshot(expired_request)
            .await
            .expect("router must respond");
        let expired_report: StatusReport =
            serde_json::from_slice(&body_bytes(expired_response).await)
                .expect("response must be a valid status-report");
        assert_eq!(expired_report.state, "scheduled-standby");
    }

    #[tokio::test]
    async fn status_reports_touch_wake_during_manual_override_off_and_reverts_when_expired() {
        let override_path = unique_override_path("status-touch-wake-override-off");
        let base_now = wednesday_midday_utc();
        write_override_atomic(
            &override_path,
            OverridePower::Off,
            base_now + time::Duration::hours(2),
        )
        .expect("override write must succeed");
        let current_time = Arc::new(Mutex::new(base_now));
        let clock_ref = Arc::clone(&current_time);
        let state = test_state_with_clock(
            override_path.clone(),
            "secret-token",
            weekday_windows(),
            Arc::new(move || *clock_ref.lock().expect("clock mutex poisoned")),
        );
        {
            let mut touch = state.touch_state.lock().expect("touch mutex poisoned");
            touch.mode = TouchMode::Wake;
            touch.wake_until = Some(base_now + time::Duration::seconds(120));
        }

        let router = remote_control_router(state);
        let request = Request::builder()
            .method("GET")
            .uri("/status")
            .header("authorization", "Bearer secret-token")
            .body(Body::empty())
            .expect("request must build");
        let response = router
            .clone()
            .oneshot(request)
            .await
            .expect("router must respond");
        let report: StatusReport = serde_json::from_slice(&body_bytes(response).await)
            .expect("response must be a valid status-report");
        assert_eq!(report.state, "touch-wake");

        *current_time.lock().expect("clock mutex poisoned") =
            base_now + time::Duration::seconds(120);
        let expired_request = Request::builder()
            .method("GET")
            .uri("/status")
            .header("authorization", "Bearer secret-token")
            .body(Body::empty())
            .expect("request must build");
        let expired_response = router
            .oneshot(expired_request)
            .await
            .expect("router must respond");
        let expired_report: StatusReport =
            serde_json::from_slice(&body_bytes(expired_response).await)
                .expect("response must be a valid status-report");
        assert_eq!(expired_report.state, "manual-override");

        std::fs::remove_file(&override_path).ok();
    }

    #[tokio::test]
    async fn control_updates_override_cache_on_write_and_clear() {
        let override_path = unique_override_path("override-cache");
        let fixed_now = wednesday_midday_utc();
        let state = test_state_with_clock(
            override_path.clone(),
            "secret-token",
            weekday_windows(),
            Arc::new(move || fixed_now),
        );
        let router = remote_control_router(state.clone());

        let off_request = Request::builder()
            .method("POST")
            .uri("/control")
            .header("authorization", "Bearer secret-token")
            .header("content-type", "application/json")
            .body(Body::from("{\"action\":\"off\"}"))
            .expect("request must build");
        let off_response = router
            .clone()
            .oneshot(off_request)
            .await
            .expect("router must respond");
        assert_eq!(off_response.status(), StatusCode::OK);
        let cached = *state
            .override_cache
            .lock()
            .expect("override cache mutex poisoned");
        assert!(cached.is_some_and(|entry| entry.power == OverridePower::Off));

        let clear_request = Request::builder()
            .method("POST")
            .uri("/control")
            .header("authorization", "Bearer secret-token")
            .header("content-type", "application/json")
            .body(Body::from("{\"action\":\"clear\"}"))
            .expect("request must build");
        let clear_response = router
            .oneshot(clear_request)
            .await
            .expect("router must respond");
        assert_eq!(clear_response.status(), StatusCode::OK);
        assert!(
            state
                .override_cache
                .lock()
                .expect("override cache mutex poisoned")
                .is_none()
        );
        std::fs::remove_file(&override_path).ok();
    }

    #[tokio::test]
    async fn concurrent_control_requests_never_leave_the_cache_diverged_from_the_file() {
        // Without serializing a write with its matching override_cache
        // update, two concurrent /control requests could interleave as
        // A:write -> B:write -> A:update_cache -> B:update_cache, leaving
        // the cache holding A's (overwritten) value while the file holds
        // B's. Once every request below has completed, the cache must
        // match whatever ended up on disk -- regardless of completion
        // order, since each request's write+cache-update is now one
        // serialized unit.
        let override_path = unique_override_path("concurrent-control-cache");
        let state = test_state(override_path.clone(), "secret-token");
        let router = remote_control_router(state.clone());

        let mut handles = Vec::new();
        for i in 0..20 {
            let router = router.clone();
            let action = if i % 2 == 0 { "on" } else { "off" };
            let body = format!("{{\"action\":\"{action}\"}}");
            handles.push(tokio::spawn(async move {
                let request = Request::builder()
                    .method("POST")
                    .uri("/control")
                    .header("authorization", "Bearer secret-token")
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .expect("request must build");
                router.oneshot(request).await.expect("router must respond")
            }));
        }
        for handle in handles {
            let response = handle.await.expect("task must not panic");
            assert_eq!(response.status(), StatusCode::OK);
        }

        let cached = *state
            .override_cache
            .lock()
            .expect("override cache mutex poisoned");
        let from_file = read_override_state(&override_path);
        assert_eq!(
            cached, from_file,
            "override_cache must match the override file after concurrent writes settle"
        );

        std::fs::remove_file(&override_path).ok();
    }

    #[test]
    fn control_html_avoids_inner_html_and_clears_poll_interval() {
        let html = include_str!("../web/control.html");
        assert!(!html.contains("innerHTML"));
        assert!(html.contains("clearInterval"));
        assert!(html.contains("formatUptime"));
        assert!(html.contains("panel_freshness"));
        assert!(html.contains("Enter"));
        assert!(html.contains("Object.hasOwn"));
        assert!(html.contains("Number.isFinite"));
        assert!(html.contains("sessionGeneration"));
        assert!(html.contains("isRefreshing"));
        assert!(html.contains("lastFreshnessKey"));
        assert!(html.contains("renderStatusReport"));
        // The calendar card is optional: the server only ever emits
        // "calendar=..." when one is configured, so a board without one
        // must hide the card rather than show a permanent false outage.
        assert!(html.contains("optional: true"));
        assert!(html.contains("!optional || parsed.has(key)"));
        // A slow refreshStatus() poll resolving after a faster sendAction()
        // must not overwrite the UI with a stale status report.
        assert!(html.contains("requestSeq"));
        assert!(html.contains("latestAppliedSeq"));
    }

    #[tokio::test]
    async fn control_page_is_served_in_the_configured_language() {
        for (language, expected) in [
            (Language::Swedish, "<html lang=\"sv\">"),
            (Language::English, "<html lang=\"en\">"),
        ] {
            let state = RemoteControlState {
                language,
                ..test_state(unique_override_path("page-language"), "secret-token")
            };
            let request = Request::builder()
                .uri("/")
                .body(Body::empty())
                .expect("request must build");
            let response = remote_control_router(state)
                .oneshot(request)
                .await
                .expect("router must respond");
            let page = String::from_utf8(body_bytes(response).await.to_vec()).expect("utf-8 page");
            assert!(page.contains(expected), "{language:?}");
        }
    }

    #[tokio::test]
    async fn status_reports_manual_override_state_after_a_control_off_call() {
        let override_path = unique_override_path("status-override");
        let state = test_state(override_path.clone(), "secret-token");
        let router = remote_control_router(state.clone());
        let control_request = Request::builder()
            .method("POST")
            .uri("/control")
            .header("authorization", "Bearer secret-token")
            .header("content-type", "application/json")
            .body(Body::from("{\"action\":\"off\"}"))
            .expect("request must build");
        router
            .clone()
            .oneshot(control_request)
            .await
            .expect("router must respond");

        let status_request = Request::builder()
            .method("GET")
            .uri("/status")
            .header("authorization", "Bearer secret-token")
            .body(Body::empty())
            .expect("request must build");
        let response = router
            .oneshot(status_request)
            .await
            .expect("router must respond");
        let bytes = body_bytes(response).await;
        let report: StatusReport =
            serde_json::from_slice(&bytes).expect("response must be a valid status-report");
        assert_eq!(report.state, "manual-override");

        std::fs::remove_file(&override_path).ok();
    }

    // --- req-override-concurrency: a concurrent writer and reader never
    // observe a torn file ---

    #[test]
    fn concurrent_writes_and_reads_never_observe_a_torn_or_mixed_override_file() {
        // A discriminating race test: one thread repeatedly overwrites the
        // override file alternating between two distinct, fully-valid
        // states (`On` expiring in 1h, `Off` expiring in 2h) while several
        // reader threads repeatedly read it back. If the write were not
        // atomic (e.g. truncate-then-write-in-place instead of
        // write-temp-then-rename), a reader could observe a partially
        // written file - either a parse failure, a truncated read, or
        // (worse) a file whose bytes mix the two states' fields.
        //
        // The file is seeded with a known-good value *before* any
        // reader/writer thread is spawned. That seed is what gives the
        // `None` branch teeth: `read_override_state` maps every failure (an
        // I/O error, a truncated file, garbage bytes) to `None`, so if the
        // test only inspected `Some` results, the dominant real failure
        // mode under a non-atomic write - the reader seeing "no override"
        // mid-write - would be silently treated as a non-event. Once the
        // file is known to exist before the race starts, a `None` read can
        // only mean the write path tore the file; it is asserted as a
        // failure here, not skipped.
        let override_path = unique_override_path("race");
        let on_expires_at = OffsetDateTime::now_utc() + time::Duration::hours(1);
        let off_expires_at = OffsetDateTime::now_utc() + time::Duration::hours(2);
        let iterations = 500;

        write_override_atomic(&override_path, OverridePower::On, on_expires_at)
            .expect("seed write must succeed");

        let writer_path = override_path.clone();
        let writer = std::thread::spawn(move || {
            for i in 0..iterations {
                let (power, expires_at) = if i % 2 == 0 {
                    (OverridePower::On, on_expires_at)
                } else {
                    (OverridePower::Off, off_expires_at)
                };
                write_override_atomic(&writer_path, power, expires_at).expect("write must succeed");
            }
        });

        let mut readers = Vec::new();
        for _ in 0..4 {
            let reader_path = override_path.clone();
            readers.push(std::thread::spawn(move || {
                let mut none_reads = 0usize;
                for _ in 0..iterations {
                    match read_override_state(&reader_path) {
                        Some(state) => {
                            let is_known_good = (state.power == OverridePower::On
                                && state.expires_at == on_expires_at)
                                || (state.power == OverridePower::Off
                                    && state.expires_at == off_expires_at);
                            assert!(
                                is_known_good,
                                "observed a torn/mixed override state: {state:?}"
                            );
                        }
                        None => none_reads += 1,
                    }
                }
                none_reads
            }));
        }

        writer.join().expect("writer thread must not panic");
        let mut total_none_reads = 0usize;
        for reader in readers {
            total_none_reads += reader.join().expect("reader thread must not panic");
        }

        assert_eq!(
            total_none_reads, 0,
            "a read observed no override at all after the file was seeded with a known-good \
             value before the race started - the write path tore the file"
        );

        std::fs::remove_file(&override_path).ok();
    }
}
