//! Calendar events, shown as one panel of the football/calendar rotation.
//! Read-only: the Pi lists upcoming events of one calendar, read from its
//! secret iCal address (see `dashboard-pi/src/ical.rs`).
use jiff::civil::{Date, Weekday};
use serde::{Deserialize, Serialize};
use std::fmt;
use time::{Duration, OffsetDateTime};

/// A fetch older than this is shown as stale (the poll runs every 15
/// minutes, so this absorbs two failed polls before the note appears).
pub const CALENDAR_STALE_AFTER: Duration = Duration::minutes(45);
/// How far ahead events are fetched.
pub const CALENDAR_LOOKAHEAD_DAYS: i64 = 14;
pub const MAX_CALENDAR_ROWS: usize = 12;
/// Id of the calendar panel in the football/calendar rotation.
pub const CALENDAR_PANEL_ID: &str = "calendar";

#[derive(Debug, Clone, PartialEq)]
pub enum EventWhen {
    Timed {
        start: OffsetDateTime,
        end: OffsetDateTime,
    },
    /// Whole days, `last` inclusive.
    AllDay { first: Date, last: Date },
}

/// `title` is private calendar content: callers must not log it.
#[derive(Debug, Clone, PartialEq)]
pub struct CalendarEvent {
    pub event_id: String,
    pub title: String,
    pub when: EventWhen,
}

#[derive(Debug, Clone, PartialEq)]
pub enum CalendarFetchError {
    Malformed(String),
    MissingData(String),
}

impl fmt::Display for CalendarFetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(message) => {
                write!(f, "calendar feed is not valid iCalendar: {message}")
            }
            Self::MissingData(message) => {
                write!(f, "calendar response is missing usable data: {message}")
            }
        }
    }
}

impl std::error::Error for CalendarFetchError {}

pub trait CalendarSource {
    /// `calendar_ref` names the calendar: for the iCal source, the
    /// environment variable holding its secret address.
    fn fetch_events(
        &mut self,
        calendar_ref: &str,
    ) -> Result<Vec<CalendarEvent>, CalendarFetchError>;
}

#[cfg(feature = "fixtures")]
pub struct FixtureCalendarSource {
    responses: std::collections::HashMap<String, Result<Vec<CalendarEvent>, CalendarFetchError>>,
}

#[cfg(feature = "fixtures")]
impl FixtureCalendarSource {
    pub fn new(
        responses: std::collections::HashMap<
            String,
            Result<Vec<CalendarEvent>, CalendarFetchError>,
        >,
    ) -> Self {
        Self { responses }
    }
}

#[cfg(feature = "fixtures")]
impl CalendarSource for FixtureCalendarSource {
    fn fetch_events(
        &mut self,
        calendar_id: &str,
    ) -> Result<Vec<CalendarEvent>, CalendarFetchError> {
        self.responses.get(calendar_id).cloned().ok_or_else(|| {
            CalendarFetchError::MissingData(format!(
                "no fixture response for calendar '{calendar_id}'"
            ))
        })?
    }
}

// --- State and cache --------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum CalendarPanelState {
    Fresh(Vec<CalendarEvent>),
    Stale {
        events: Vec<CalendarEvent>,
        age: Duration,
    },
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedCalendarEvent {
    pub event_id: String,
    pub title: String,
    pub start_unix: Option<i64>,
    pub end_unix: Option<i64>,
    pub first_date: Option<String>,
    pub last_date: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CalendarCacheSnapshot {
    pub events: Vec<CachedCalendarEvent>,
    pub fetched_at_unix: Option<i64>,
}

#[derive(Debug, Default)]
pub struct CalendarStore {
    events: Vec<CalendarEvent>,
    fetched_at: Option<OffsetDateTime>,
}

impl CalendarStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_success(&mut self, events: Vec<CalendarEvent>, now: OffsetDateTime) {
        self.events = events;
        self.fetched_at = Some(now);
    }

    pub fn state(&self, now: OffsetDateTime) -> CalendarPanelState {
        match self.fetched_at {
            None => CalendarPanelState::Unavailable,
            Some(fetched_at) => {
                // A backward clock step (e.g. an NTP correction) must not
                // surface as a negative age in the UI.
                let age = (now - fetched_at).max(Duration::ZERO);
                if age <= CALENDAR_STALE_AFTER {
                    CalendarPanelState::Fresh(self.events.clone())
                } else {
                    CalendarPanelState::Stale {
                        events: self.events.clone(),
                        age,
                    }
                }
            }
        }
    }

    pub fn export_snapshot(&self) -> CalendarCacheSnapshot {
        CalendarCacheSnapshot {
            events: self
                .events
                .iter()
                .map(|event| match &event.when {
                    EventWhen::Timed { start, end } => CachedCalendarEvent {
                        event_id: event.event_id.clone(),
                        title: event.title.clone(),
                        start_unix: Some(start.unix_timestamp()),
                        end_unix: Some(end.unix_timestamp()),
                        first_date: None,
                        last_date: None,
                    },
                    EventWhen::AllDay { first, last } => CachedCalendarEvent {
                        event_id: event.event_id.clone(),
                        title: event.title.clone(),
                        start_unix: None,
                        end_unix: None,
                        first_date: Some(first.to_string()),
                        last_date: Some(last.to_string()),
                    },
                })
                .collect(),
            fetched_at_unix: self.fetched_at.map(OffsetDateTime::unix_timestamp),
        }
    }

    /// Entries that no longer parse are dropped; an unreadable fetch time
    /// leaves the store empty (unavailable).
    pub fn restore_snapshot(&mut self, snapshot: CalendarCacheSnapshot) {
        let Some(fetched_at) = snapshot
            .fetched_at_unix
            .and_then(|unix| OffsetDateTime::from_unix_timestamp(unix).ok())
        else {
            return;
        };
        self.events = snapshot
            .events
            .into_iter()
            .filter_map(|cached| {
                let when = match (cached.start_unix, cached.end_unix) {
                    (Some(start), Some(end)) => EventWhen::Timed {
                        start: OffsetDateTime::from_unix_timestamp(start).ok()?,
                        end: OffsetDateTime::from_unix_timestamp(end).ok()?,
                    },
                    _ => EventWhen::AllDay {
                        first: cached.first_date?.parse().ok()?,
                        last: cached.last_date?.parse().ok()?,
                    },
                };
                Some(CalendarEvent {
                    event_id: cached.event_id,
                    title: cached.title,
                    when,
                })
            })
            .collect();
        self.fetched_at = Some(fetched_at);
    }
}

// --- Display rows -----------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarRow {
    pub day: String,
    pub time: String,
    pub title: String,
    pub happening_now: bool,
}

fn weekday_name(weekday: Weekday) -> &'static str {
    match weekday {
        Weekday::Monday => "Måndag",
        Weekday::Tuesday => "Tisdag",
        Weekday::Wednesday => "Onsdag",
        Weekday::Thursday => "Torsdag",
        Weekday::Friday => "Fredag",
        Weekday::Saturday => "Lördag",
        Weekday::Sunday => "Söndag",
    }
}

fn month_abbreviation(month: i8) -> &'static str {
    [
        "jan", "feb", "mar", "apr", "maj", "jun", "jul", "aug", "sep", "okt", "nov", "dec",
    ][(month.clamp(1, 12) - 1) as usize]
}

fn day_label(date: Date, today: Date) -> String {
    let days = (date - today).get_days();
    match days {
        0 => "Idag".to_string(),
        1 => "Imorgon".to_string(),
        2..=6 => weekday_name(date.weekday()).to_string(),
        _ => format!("{} {}", date.day(), month_abbreviation(date.month())),
    }
}

fn local_civil(instant: OffsetDateTime, time_zone: &str) -> Option<jiff::civil::DateTime> {
    let timestamp = jiff::Timestamp::from_second(instant.unix_timestamp()).ok()?;
    Some(timestamp.in_tz(time_zone).ok()?.datetime())
}

fn hhmm(value: jiff::civil::DateTime) -> String {
    format!("{:02}:{:02}", value.hour(), value.minute())
}

/// Events that have not ended yet, soonest first, at most `max`.
/// `time_zone` is the display zone (IANA name).
pub fn upcoming_calendar_rows(
    events: &[CalendarEvent],
    now: OffsetDateTime,
    time_zone: &str,
    max: usize,
) -> Vec<CalendarRow> {
    let Some(now_local) = local_civil(now, time_zone) else {
        return Vec::new();
    };
    let today = now_local.date();

    let mut rows: Vec<(jiff::civil::DateTime, CalendarRow)> = events
        .iter()
        .filter_map(|event| {
            let title = if event.title.trim().is_empty() {
                "(utan titel)".to_string()
            } else {
                event.title.trim().to_string()
            };
            match &event.when {
                EventWhen::Timed { start, end } => {
                    let start_local = local_civil(*start, time_zone)?;
                    let end_local = local_civil(*end, time_zone)?;
                    // Compared as UTC instants, not local civil time: during
                    // a DST fall-back, the same wall-clock time occurs twice,
                    // so comparing `now_local` against civil times directly
                    // could misjudge whether an event has ended or started.
                    if *end <= now {
                        return None;
                    }
                    let happening_now = *start <= now;
                    let (day_date, time) = if happening_now {
                        (today, format!("till {}", hhmm(end_local)))
                    } else if end_local.date() == start_local.date() {
                        (
                            start_local.date(),
                            format!("{}–{}", hhmm(start_local), hhmm(end_local)),
                        )
                    } else {
                        (start_local.date(), format!("{} →", hhmm(start_local)))
                    };
                    Some((
                        start_local,
                        CalendarRow {
                            day: day_label(day_date, today),
                            time,
                            title,
                            happening_now,
                        },
                    ))
                }
                EventWhen::AllDay { first, last } => {
                    if *last < today {
                        return None;
                    }
                    let shown = (*first).max(today);
                    Some((
                        shown.at(0, 0, 0, 0),
                        CalendarRow {
                            day: day_label(shown, today),
                            time: "Heldag".to_string(),
                            title,
                            happening_now: *first <= today,
                        },
                    ))
                }
            }
        })
        .collect();
    rows.sort_by_key(|(start, _)| *start);
    rows.into_iter().take(max).map(|(_, row)| row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    const TZ: &str = "Europe/Stockholm";

    fn timed(id: &str, title: &str, start: OffsetDateTime, end: OffsetDateTime) -> CalendarEvent {
        CalendarEvent {
            event_id: id.to_string(),
            title: title.to_string(),
            when: EventWhen::Timed { start, end },
        }
    }

    #[test]
    fn store_is_unavailable_fresh_then_stale_and_round_trips_its_snapshot() {
        let now = datetime!(2026-11-29 12:00 UTC);
        let events = vec![
            timed(
                "a",
                "Möte",
                now + Duration::hours(2),
                now + Duration::hours(3),
            ),
            CalendarEvent {
                event_id: "b".into(),
                title: "Semester".into(),
                when: EventWhen::AllDay {
                    first: jiff::civil::date(2026, 12, 24),
                    last: jiff::civil::date(2026, 12, 26),
                },
            },
        ];
        let mut store = CalendarStore::new();
        assert_eq!(store.state(now), CalendarPanelState::Unavailable);
        store.record_success(events.clone(), now);
        assert_eq!(store.state(now), CalendarPanelState::Fresh(events.clone()));
        assert!(matches!(
            store.state(now + CALENDAR_STALE_AFTER + Duration::minutes(1)),
            CalendarPanelState::Stale { .. }
        ));

        let mut restored = CalendarStore::new();
        restored.restore_snapshot(store.export_snapshot());
        assert_eq!(restored.state(now), CalendarPanelState::Fresh(events));
    }

    #[test]
    fn rows_list_upcoming_events_in_order_with_swedish_day_labels() {
        // Sunday 2026-11-29 20:00 local (19:00 UTC).
        let now = datetime!(2026-11-29 19:00 UTC);
        let events = vec![
            timed(
                "past",
                "Klar",
                datetime!(2026-11-29 15:00 UTC),
                datetime!(2026-11-29 16:00 UTC),
            ),
            timed(
                "far",
                "Julbord",
                datetime!(2026-12-12 17:00 UTC),
                datetime!(2026-12-12 21:00 UTC),
            ),
            timed(
                "later",
                "Middag",
                datetime!(2026-11-29 20:00 UTC),
                datetime!(2026-11-29 21:00 UTC),
            ),
            timed(
                "now",
                "Film",
                datetime!(2026-11-29 18:00 UTC),
                datetime!(2026-11-29 20:30 UTC),
            ),
            timed(
                "tomorrow",
                "Tandläkare",
                datetime!(2026-11-30 13:00 UTC),
                datetime!(2026-11-30 14:00 UTC),
            ),
            timed(
                "week",
                "Padel",
                datetime!(2026-12-02 17:00 UTC),
                datetime!(2026-12-02 18:00 UTC),
            ),
            CalendarEvent {
                event_id: "allday".into(),
                title: "Semester".into(),
                when: EventWhen::AllDay {
                    first: jiff::civil::date(2026, 11, 28),
                    last: jiff::civil::date(2026, 11, 30),
                },
            },
        ];
        let rows = upcoming_calendar_rows(&events, now, TZ, 10);
        let shown: Vec<(&str, &str, &str)> = rows
            .iter()
            .map(|r| (r.day.as_str(), r.time.as_str(), r.title.as_str()))
            .collect();
        assert_eq!(
            shown,
            vec![
                ("Idag", "Heldag", "Semester"),
                ("Idag", "till 21:30", "Film"),
                ("Idag", "21:00–22:00", "Middag"),
                ("Imorgon", "14:00–15:00", "Tandläkare"),
                ("Onsdag", "18:00–19:00", "Padel"),
                ("12 dec", "18:00–22:00", "Julbord"),
            ]
        );
        assert!(rows[1].happening_now && !rows[2].happening_now);
        assert_eq!(upcoming_calendar_rows(&events, now, TZ, 2).len(), 2);
        assert!(upcoming_calendar_rows(&events, now, "Not/AZone", 5).is_empty());
    }

    #[test]
    fn upcoming_rows_compare_utc_instants_across_a_dst_fall_back() {
        // Europe/Stockholm falls back from CEST (+2) to CET (+1) at
        // 2026-10-25 01:00 UTC. The event ends at 00:30 UTC, i.e. local
        // civil 02:30 (still CEST, before the fold). `now` is 01:00 UTC —
        // 30 minutes *after* the event really ended — but its local civil
        // time is 02:00 (CET, after the fold), which is earlier than the
        // event's civil end time. A comparison on civil time alone would
        // wrongly conclude the event hasn't ended yet.
        let event = timed(
            "a",
            "Ambiguous hour",
            datetime!(2026-10-24 22:00 UTC),
            datetime!(2026-10-25 00:30 UTC),
        );
        let now = datetime!(2026-10-25 01:00 UTC);

        assert!(
            upcoming_calendar_rows(&[event], now, TZ, 10).is_empty(),
            "event already ended 30 real minutes ago"
        );
    }
}
