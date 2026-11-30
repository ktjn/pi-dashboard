use crate::board_config::{DayType, DisplayWindow};
use jiff::Timestamp;
use std::fmt;
use time::{OffsetDateTime, Time};

#[derive(Debug)]
pub enum ScheduleError {
    UnknownTimeZone(String),
    InvalidTimestamp(String),
    NoUpcomingBoundary,
}

impl fmt::Display for ScheduleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownTimeZone(zone) => {
                write!(f, "'{zone}' is not a recognized IANA time zone")
            }
            Self::InvalidTimestamp(message) => write!(f, "system time is invalid: {message}"),
            Self::NoUpcomingBoundary => {
                write!(f, "no display-window boundary follows the given instant")
            }
        }
    }
}

impl std::error::Error for ScheduleError {}

fn day_type_for(weekday: jiff::civil::Weekday) -> DayType {
    match weekday {
        jiff::civil::Weekday::Saturday | jiff::civil::Weekday::Sunday => DayType::Weekend,
        _ => DayType::Weekday,
    }
}

/// Evaluates whether `now_utc` falls inside one of the configured
/// `display_windows`, in `time_zone`'s local civil time. Derives the
/// weekday/weekend split and the local time-of-day via the bundled IANA tz
/// database for this exact instant (the same `jiff`-based pattern
/// `clock.rs`/`daylight.rs` use), so the result is correct across a DST
/// transition rather than relying on a fixed UTC offset. A window's `start`
/// is inclusive, `end` is exclusive (`board_config.rs` already rejects
/// `end <= start`, so no window wraps past midnight).
pub fn is_within_display_window(
    windows: &[DisplayWindow],
    time_zone: &str,
    now_utc: OffsetDateTime,
) -> Result<bool, ScheduleError> {
    let nanosecond = i32::try_from(now_utc.nanosecond())
        .map_err(|error| ScheduleError::InvalidTimestamp(error.to_string()))?;
    let timestamp = Timestamp::new(now_utc.unix_timestamp(), nanosecond)
        .map_err(|error| ScheduleError::InvalidTimestamp(error.to_string()))?;
    let zoned = timestamp
        .in_tz(time_zone)
        .map_err(|_| ScheduleError::UnknownTimeZone(time_zone.to_string()))?;
    let civil = zoned.datetime();

    let day_type = day_type_for(civil.weekday());
    let now_time = Time::from_hms(
        civil.hour() as u8,
        civil.minute() as u8,
        civil.second() as u8,
    )
    .map_err(|error| ScheduleError::InvalidTimestamp(error.to_string()))?;

    Ok(windows
        .iter()
        .filter(|window| window.day_type == day_type)
        .any(|window| now_time >= window.start && now_time < window.end))
}

/// Days ahead to search for the next window boundary. A single configured
/// window always recurs within 7 days (the weekday/weekend split repeats
/// weekly), so this is enough to always find a boundary when at least one
/// window is configured, while staying a small, bounded scan rather than an
/// unbounded search.
const BOUNDARY_SEARCH_HORIZON_DAYS: i32 = 8;

/// Computes the next instant, strictly after `now_utc`, at which `now_utc`
/// would cross into or out of one of the configured `display_windows` (a
/// window's `start` or `end`), evaluated in `time_zone`'s local civil time -
/// the same `jiff`-based IANA-zone resolution `is_within_display_window`
/// uses, so this stays DST-correct across a transition rather than assuming
/// a fixed UTC offset. `remote-screen-control`'s
/// `override_expires_at_next_schedule_boundary` invariant uses this to give
/// a manual override a real, bounded lifetime: it must clear itself at the
/// next boundary, not persist forever.
/// Resolves a window's `start`/`end` civil time on `date` to the real UTC
/// instant(s) it corresponds to, handling a fold the default (`Compatible`)
/// disambiguation `in_tz` uses gets wrong for this purpose: during a
/// **fold** (fall-back), the civil time occurs *twice*, and `Compatible`
/// silently keeps only the earlier occurrence, so the second real crossing
/// of this boundary is missed entirely. Returns both instants for a fold.
///
/// During a **gap** (spring-forward), the civil time never occurs at all,
/// so there is no boundary instant to report here; any resulting state
/// change happens at the gap's transition instant itself and is caught by
/// the separate time-zone-transition scan in `next_window_boundary`
/// instead (see there for why that scan exists independently of this
/// per-window-boundary resolution).
fn resolve_boundary_instants(
    tz: &jiff::tz::TimeZone,
    date: jiff::civil::Date,
    boundary_time: Time,
) -> Result<Vec<Timestamp>, ScheduleError> {
    let civil_time = jiff::civil::Time::new(
        boundary_time.hour() as i8,
        boundary_time.minute() as i8,
        boundary_time.second() as i8,
        0,
    )
    .map_err(|error| ScheduleError::InvalidTimestamp(error.to_string()))?;
    let civil_datetime = jiff::civil::DateTime::from_parts(date, civil_time);
    let ambiguous = tz.to_ambiguous_zoned_datetime(civil_datetime);

    match ambiguous.offset() {
        jiff::tz::AmbiguousOffset::Unambiguous { .. } => Ok(vec![
            ambiguous
                .compatible()
                .map_err(|error| ScheduleError::InvalidTimestamp(error.to_string()))?
                .timestamp(),
        ]),
        jiff::tz::AmbiguousOffset::Fold { .. } => {
            let earlier = ambiguous
                .clone()
                .earlier()
                .map_err(|error| ScheduleError::InvalidTimestamp(error.to_string()))?
                .timestamp();
            let later = ambiguous
                .later()
                .map_err(|error| ScheduleError::InvalidTimestamp(error.to_string()))?
                .timestamp();
            Ok(vec![earlier, later])
        }
        jiff::tz::AmbiguousOffset::Gap { .. } => Ok(Vec::new()),
    }
}

pub fn next_window_boundary(
    windows: &[DisplayWindow],
    time_zone: &str,
    now_utc: OffsetDateTime,
) -> Result<OffsetDateTime, ScheduleError> {
    let nanosecond = i32::try_from(now_utc.nanosecond())
        .map_err(|error| ScheduleError::InvalidTimestamp(error.to_string()))?;
    let timestamp = Timestamp::new(now_utc.unix_timestamp(), nanosecond)
        .map_err(|error| ScheduleError::InvalidTimestamp(error.to_string()))?;
    let zoned_now = timestamp
        .in_tz(time_zone)
        .map_err(|_| ScheduleError::UnknownTimeZone(time_zone.to_string()))?;
    let today = zoned_now.date();
    let tz = jiff::tz::TimeZone::get(time_zone)
        .map_err(|_| ScheduleError::UnknownTimeZone(time_zone.to_string()))?;

    let horizon_end = today
        .checked_add(jiff::Span::new().days(BOUNDARY_SEARCH_HORIZON_DAYS))
        .map_err(|error| ScheduleError::InvalidTimestamp(error.to_string()))?
        .at(0, 0, 0, 0)
        .in_tz(time_zone)
        .map_err(|_| ScheduleError::UnknownTimeZone(time_zone.to_string()))?
        .timestamp();

    let mut earliest: Option<OffsetDateTime> = None;
    let mut consider = |instant: Timestamp| -> Result<(), ScheduleError> {
        let instant_utc = OffsetDateTime::from_unix_timestamp(instant.as_second())
            .map_err(|error| ScheduleError::InvalidTimestamp(error.to_string()))?;

        // Adjacent/overlapping windows can share an edge (e.g.
        // [06:00,09:00) and [09:00,12:00)) that is a candidate `start`/`end`
        // for one of them but not a real state change: membership across
        // the two is unbroken. Only accept instants where the schedule's
        // actual in/out state differs just before and at-or-after it.
        let before = instant_utc - time::Duration::seconds(1);
        let changes_state = is_within_display_window(windows, time_zone, before)?
            != is_within_display_window(windows, time_zone, instant_utc)?;

        if changes_state
            && instant_utc > now_utc
            && earliest.is_none_or(|current| instant_utc < current)
        {
            earliest = Some(instant_utc);
        }
        Ok(())
    };

    for day_offset in 0..BOUNDARY_SEARCH_HORIZON_DAYS {
        let date = today
            .checked_add(jiff::Span::new().days(day_offset))
            .map_err(|error| ScheduleError::InvalidTimestamp(error.to_string()))?;
        let day_type = day_type_for(date.weekday());

        for window in windows.iter().filter(|window| window.day_type == day_type) {
            for boundary_time in [window.start, window.end] {
                for boundary_instant in resolve_boundary_instants(&tz, date, boundary_time)? {
                    consider(boundary_instant)?;
                }
            }
        }
    }

    // A DST transition itself can flip is_within_display_window's result
    // even when it falls inside a window rather than exactly on a
    // configured start/end (e.g. a fall-back that jumps the civil clock
    // backward across a boundary, or a spring-forward gap that jumps it
    // forward past one) -- scanned independently of any window's
    // boundaries, which the loop above resolves assuming the civil time in
    // question is itself one of `window.start`/`window.end`.
    for transition in tz.following(timestamp) {
        if transition.timestamp() >= horizon_end {
            break;
        }
        consider(transition.timestamp())?;
    }

    earliest.ok_or(ScheduleError::NoUpcomingBoundary)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DisplayState {
    Normal,
    ScheduledStandby,
    ManualOverride(OverridePower),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverridePower {
    On,
    Off,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverrideState {
    pub power: OverridePower,
    pub expires_at: OffsetDateTime,
}

pub fn active_override_power(
    override_state: Option<OverrideState>,
    now_utc: OffsetDateTime,
) -> Option<OverridePower> {
    override_state
        .filter(|state| now_utc < state.expires_at)
        .map(|state| state.power)
}

pub fn reconcile(
    schedule_says_awake: bool,
    override_active: Option<OverridePower>,
) -> DisplayState {
    if let Some(override_power) = override_active {
        return DisplayState::ManualOverride(override_power);
    }
    if !schedule_says_awake {
        return DisplayState::ScheduledStandby;
    }
    DisplayState::Normal
}

pub fn resolved_power(state: DisplayState) -> bool {
    match state {
        DisplayState::ScheduledStandby => false,
        DisplayState::ManualOverride(override_power) => override_power == OverridePower::On,
        DisplayState::Normal => true,
    }
}

#[derive(Debug)]
pub enum DisplayPowerError {
    BacklightControlUnavailable(String),
}

impl fmt::Display for DisplayPowerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BacklightControlUnavailable(message) => {
                write!(f, "backlight control is unavailable: {message}")
            }
        }
    }
}

impl std::error::Error for DisplayPowerError {}

pub trait DisplayPowerControl {
    fn set_power(&mut self, on: bool) -> Result<(), DisplayPowerError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct LoggingDisplayPowerControl;

impl LoggingDisplayPowerControl {
    pub fn new() -> Self {
        Self
    }
}

impl DisplayPowerControl for LoggingDisplayPowerControl {
    fn set_power(&mut self, on: bool) -> Result<(), DisplayPowerError> {
        eprintln!("display power (logging backend): set_power({on})");
        Ok(())
    }
}

#[derive(Debug, Default)]
pub struct NullDisplayPowerControl {
    calls: Vec<bool>,
}

impl NullDisplayPowerControl {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn calls(&self) -> &[bool] {
        &self.calls
    }
}

impl DisplayPowerControl for NullDisplayPowerControl {
    fn set_power(&mut self, on: bool) -> Result<(), DisplayPowerError> {
        self.calls.push(on);
        eprintln!("display power (null backend): set_power({on})");
        Ok(())
    }
}
