//! Calendar client for the secret iCal address of one calendar (Google
//! Calendar: Settings -> Integrate calendar -> "Secret address in iCal
//! format"). No account or key: the address itself is the credential, so it
//! is read from an environment variable and never logged.
//!
//! The feed holds the calendar's whole history, so this parses RFC 5545
//! itself and expands recurring events (RRULE/RDATE/EXDATE, with the `rrule`
//! crate) into the same window the panel shows.
use crate::http::read_bounded_text;
use chrono::Datelike;
use dashboard_core::calendar::{
    CALENDAR_LOOKAHEAD_DAYS, CalendarEvent, CalendarFetchError, CalendarSource, EventWhen,
};
use jiff::civil::{Date, DateTime as CivilDateTime, Time};
use jiff::tz::TimeZone;
use std::collections::HashSet;
use std::time::Duration as StdDuration;
use time::OffsetDateTime;

pub const CALENDAR_POLL_INTERVAL: StdDuration = StdDuration::from_secs(15 * 60);
const CALENDAR_HTTP_TIMEOUT: StdDuration = StdDuration::from_secs(30);
/// The feed carries every event the calendar ever had; a busy family
/// calendar is a few hundred KB, so this leaves ample room.
pub const MAX_ICAL_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;
/// Events that started up to this long ago are still listed, so one that is
/// in progress shows.
pub const CALENDAR_LOOKBACK: time::Duration = time::Duration::hours(12);
const MAX_INSTANCES_PER_EVENT: usize = 200;
pub const MAX_CALENDAR_EVENTS: usize = 100;

fn missing(error: impl std::fmt::Display) -> CalendarFetchError {
    CalendarFetchError::MissingData(error.to_string())
}

pub struct IcalCalendarSource {
    client: reqwest::blocking::Client,
    time_zone: TimeZone,
}

impl IcalCalendarSource {
    /// `time_zone` resolves floating times (no `TZID`, no `Z`).
    pub fn new(time_zone: TimeZone) -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(CALENDAR_HTTP_TIMEOUT)
            .build()
            .expect("reqwest client must build");
        Self { client, time_zone }
    }
}

/// Reads the address from `url_ref` and refuses anything but https, so the
/// secret never travels in clear text.
pub fn ical_url_from_env(url_ref: &str) -> Result<String, String> {
    let url = std::env::var(url_ref).map_err(|_| format!("{url_ref} is not set"))?;
    let url = url.trim();
    if !url.starts_with("https://") {
        return Err(format!("{url_ref} must hold an https:// address"));
    }
    Ok(url.to_string())
}

impl CalendarSource for IcalCalendarSource {
    fn fetch_events(&mut self, url_ref: &str) -> Result<Vec<CalendarEvent>, CalendarFetchError> {
        let url = ical_url_from_env(url_ref).map_err(missing)?;
        // `without_url`: reqwest errors print the URL, which is the secret.
        let response = self
            .client
            .get(url)
            .send()
            .map_err(|error| missing(error.without_url()))?
            .error_for_status()
            .map_err(|error| missing(error.without_url()))?;
        let body = read_bounded_text(response, MAX_ICAL_RESPONSE_BYTES).map_err(missing)?;
        let parsed = parse_ical(&body, &self.time_zone, OffsetDateTime::now_utc())?;
        if parsed.skipped > 0 {
            crate::log_warn!(
                "calendar: {} events could not be read and were left out",
                parsed.skipped
            );
        }
        Ok(parsed.events)
    }
}

// --- RFC 5545 ------------------------------------------------------------

#[derive(Debug)]
struct Property {
    name: String,
    params: Vec<(String, String)>,
    value: String,
}

impl Property {
    fn param(&self, name: &str) -> Option<&str> {
        self.params
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// Splits `NAME;PARAM=a;PARAM="b:c":value` at the first `:` and `;` outside
/// double quotes.
fn parse_property(line: &str) -> Option<Property> {
    let mut in_quotes = false;
    let mut cuts = Vec::new();
    let mut colon = None;
    for (index, c) in line.char_indices() {
        match c {
            '"' => in_quotes = !in_quotes,
            ';' if !in_quotes => cuts.push(index),
            ':' if !in_quotes => {
                colon = Some(index);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let head = &line[..colon];
    let name_end = cuts.first().copied().unwrap_or(colon);
    let mut params = Vec::new();
    let mut bounds = cuts.clone();
    bounds.push(colon);
    for pair in bounds.windows(2) {
        let raw = &line[pair[0] + 1..pair[1]];
        if let Some((key, value)) = raw.split_once('=') {
            params.push((key.to_string(), value.trim_matches('"').to_string()));
        }
    }
    Some(Property {
        name: head[..name_end].to_ascii_uppercase(),
        params,
        value: line[colon + 1..].to_string(),
    })
}

fn unescape_text(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n' | 'N') => out.push('\n'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

#[derive(Debug, Default)]
struct RawEvent {
    uid: Option<String>,
    summary: String,
    cancelled: bool,
    start: Option<Property>,
    start_line: String,
    end: Option<Property>,
    duration: Option<String>,
    recurrence_id: Option<Property>,
    /// RRULE, RDATE and EXDATE lines, unfolded, for the `rrule` crate.
    recurrence: Vec<String>,
}

fn parse_components(text: &str) -> Result<Vec<RawEvent>, CalendarFetchError> {
    let unfolded = text
        .replace("\r\n", "\n")
        .replace("\n ", "")
        .replace("\n\t", "");
    let mut saw_calendar = false;
    let mut events = Vec::new();
    let mut current: Option<RawEvent> = None;
    // Components nested in a VEVENT (VALARM) whose properties must not
    // overwrite the event's own.
    let mut nested = 0usize;
    for line in unfolded.lines() {
        let Some(property) = parse_property(line) else {
            continue;
        };
        let value = property.value.trim();
        match property.name.as_str() {
            "BEGIN" if value.eq_ignore_ascii_case("VCALENDAR") => saw_calendar = true,
            "BEGIN" if current.is_some() => nested += 1,
            "BEGIN" if value.eq_ignore_ascii_case("VEVENT") => current = Some(RawEvent::default()),
            "END" if nested > 0 => nested -= 1,
            "END" if value.eq_ignore_ascii_case("VEVENT") => events.extend(current.take()),
            _ => {
                let Some(event) = current.as_mut().filter(|_| nested == 0) else {
                    continue;
                };
                match property.name.as_str() {
                    "UID" => event.uid = Some(value.to_string()),
                    "SUMMARY" => event.summary = unescape_text(&property.value),
                    "STATUS" => event.cancelled = value.eq_ignore_ascii_case("CANCELLED"),
                    "DTSTART" => {
                        event.start_line = line.to_string();
                        event.start = Some(property);
                    }
                    "DTEND" => event.end = Some(property),
                    "DURATION" => event.duration = Some(value.to_string()),
                    "RECURRENCE-ID" => event.recurrence_id = Some(property),
                    "RRULE" | "RDATE" | "EXDATE" => event.recurrence.push(line.to_string()),
                    _ => {}
                }
            }
        }
    }
    if !saw_calendar {
        return Err(CalendarFetchError::Malformed(
            "no BEGIN:VCALENDAR (is the address the secret iCal address?)".to_string(),
        ));
    }
    Ok(events)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Moment {
    Day(Date),
    At(i64),
}

fn digits(text: &str, range: std::ops::Range<usize>) -> Result<i16, String> {
    text.get(range)
        .filter(|part| part.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|part| part.parse().ok())
        .ok_or_else(|| format!("'{text}' is not an iCalendar date"))
}

fn basic_date(text: &str) -> Result<Date, String> {
    Date::new(
        digits(text, 0..4)?,
        digits(text, 4..6)? as i8,
        digits(text, 6..8)? as i8,
    )
    .map_err(|error| error.to_string())
}

fn resolve(property: &Property, time_zone: &TimeZone) -> Result<Moment, String> {
    let value = property.value.trim();
    let is_date = property
        .param("VALUE")
        .is_some_and(|kind| kind.eq_ignore_ascii_case("DATE"))
        || value.len() == 8;
    if is_date {
        return basic_date(value).map(Moment::Day);
    }
    if value.as_bytes().get(8) != Some(&b'T') {
        return Err(format!("'{value}' is not an iCalendar date-time"));
    }
    let time = Time::new(
        digits(value, 9..11)? as i8,
        digits(value, 11..13)? as i8,
        digits(value, 13..15)? as i8,
        0,
    )
    .map_err(|error| error.to_string())?;
    let civil = CivilDateTime::from_parts(basic_date(value)?, time);
    let zone = if value.ends_with('Z') {
        TimeZone::UTC
    } else if let Some(tzid) = property.param("TZID") {
        TimeZone::get(tzid.trim_start_matches('/'))
            .map_err(|_| format!("'{tzid}' is not an IANA time zone"))?
    } else {
        time_zone.clone()
    };
    let zoned = civil
        .to_zoned_datetime(zone)
        .map_err(|error| error.to_string())?;
    Ok(Moment::At(zoned.timestamp().as_second()))
}

/// `P1D`, `PT1H30M`, `P2W`, `-PT15M` as seconds.
fn parse_duration(value: &str) -> Result<i64, String> {
    let invalid = || format!("'{value}' is not an iCalendar duration");
    let (sign, rest) = match value.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, value.strip_prefix('+').unwrap_or(value)),
    };
    let rest = rest.strip_prefix('P').ok_or_else(invalid)?;
    let mut seconds = 0i64;
    let mut number = String::new();
    for c in rest.chars() {
        if c.is_ascii_digit() {
            number.push(c);
            continue;
        }
        if c == 'T' {
            continue;
        }
        let amount: i64 = number.parse().map_err(|_| invalid())?;
        number.clear();
        seconds += amount
            * match c {
                'W' => 7 * 86_400,
                'D' => 86_400,
                'H' => 3_600,
                'M' => 60,
                'S' => 1,
                _ => return Err(invalid()),
            };
    }
    if !number.is_empty() {
        return Err(invalid());
    }
    Ok(sign * seconds)
}

fn instant(seconds: i64) -> Result<OffsetDateTime, String> {
    OffsetDateTime::from_unix_timestamp(seconds).map_err(|error| error.to_string())
}

fn add_days(date: Date, days: i64) -> Result<Date, String> {
    date.checked_add(jiff::Span::new().days(days))
        .map_err(|error| error.to_string())
}

/// The event's own (first) occurrence.
fn event_when(event: &RawEvent, time_zone: &TimeZone) -> Result<EventWhen, String> {
    let start = event.start.as_ref().ok_or("no DTSTART")?;
    let end = event
        .end
        .as_ref()
        .map(|end| resolve(end, time_zone))
        .transpose()?;
    let duration = event.duration.as_deref().map(parse_duration).transpose()?;
    match resolve(start, time_zone)? {
        Moment::Day(first) => {
            let last = match (end, duration) {
                (Some(Moment::Day(end_exclusive)), _) => add_days(end_exclusive, -1)?,
                (None, Some(seconds)) => add_days(first, seconds / 86_400 - 1)?,
                _ => first,
            };
            Ok(EventWhen::AllDay {
                first,
                last: last.max(first),
            })
        }
        Moment::At(start) => {
            let end = match (end, duration) {
                (Some(Moment::At(end)), _) => end,
                (None, Some(seconds)) => start + seconds,
                _ => start,
            };
            Ok(EventWhen::Timed {
                start: instant(start)?,
                end: instant(end.max(start))?,
            })
        }
    }
}

struct Window {
    start: OffsetDateTime,
    end: OffsetDateTime,
    first_day: Date,
    last_day: Date,
}

impl Window {
    fn new(now: OffsetDateTime, time_zone: &TimeZone) -> Result<Self, String> {
        let start = now - CALENDAR_LOOKBACK;
        let end = now + time::Duration::days(CALENDAR_LOOKAHEAD_DAYS);
        let local_day = |at: OffsetDateTime| -> Result<Date, String> {
            let timestamp = jiff::Timestamp::from_second(at.unix_timestamp())
                .map_err(|error| error.to_string())?;
            Ok(timestamp.to_zoned_datetime(time_zone.clone()).date())
        };
        Ok(Self {
            start,
            end,
            first_day: local_day(start)?,
            last_day: local_day(end)?,
        })
    }

    fn overlaps(&self, when: &EventWhen) -> bool {
        match when {
            EventWhen::Timed { start, end } => *end >= self.start && *start < self.end,
            EventWhen::AllDay { first, last } => *last >= self.first_day && *first <= self.last_day,
        }
    }

    /// The occurrence starts after the window: later ones do too.
    fn is_past_end(&self, when: &EventWhen) -> bool {
        match when {
            EventWhen::Timed { start, .. } => *start >= self.end,
            EventWhen::AllDay { first, .. } => *first > self.last_day,
        }
    }
}

fn moment_of(when: &EventWhen) -> Moment {
    match when {
        EventWhen::Timed { start, .. } => Moment::At(start.unix_timestamp()),
        EventWhen::AllDay { first, .. } => Moment::Day(*first),
    }
}

/// Occurrences of a recurring event inside the window, minus those that a
/// separate `RECURRENCE-ID` component replaces or cancels.
fn expand(
    event: &RawEvent,
    template: &EventWhen,
    window: &Window,
    replaced: &HashSet<(String, Moment)>,
) -> Result<Vec<EventWhen>, String> {
    let mut text = event.start_line.clone();
    for line in &event.recurrence {
        text.push('\n');
        text.push_str(line);
    }
    let set: rrule::RRuleSet = text
        .parse()
        .map_err(|error: rrule::RRuleError| error.to_string())?;
    let set = set.limit();
    let uid = event.uid.clone().unwrap_or_default();
    let mut occurrences = Vec::new();
    for occurrence in &set {
        let when = match template {
            EventWhen::Timed { start, end } => {
                let start_at = instant(occurrence.timestamp())?;
                EventWhen::Timed {
                    start: start_at,
                    end: start_at + (*end - *start),
                }
            }
            EventWhen::AllDay { first, last } => {
                let day = occurrence.date_naive();
                let first_at = Date::new(day.year() as i16, day.month() as i8, day.day() as i8)
                    .map_err(|error| error.to_string())?;
                EventWhen::AllDay {
                    first: first_at,
                    last: add_days(first_at, (*last - *first).get_days() as i64)?,
                }
            }
        };
        if window.is_past_end(&when) || occurrences.len() >= MAX_INSTANCES_PER_EVENT {
            break;
        }
        if window.overlaps(&when) && !replaced.contains(&(uid.clone(), moment_of(&when))) {
            occurrences.push(when);
        }
    }
    Ok(occurrences)
}

#[derive(Debug)]
pub struct ParsedCalendar {
    pub events: Vec<CalendarEvent>,
    /// Events left out because their times or rules could not be read.
    pub skipped: usize,
}

/// Events (and occurrences of recurring ones) that overlap `now - 12 h` to
/// `now + 14 days`, soonest first. Cancelled events are left out. An event
/// whose time or rule can't be read is skipped and counted, not fatal: the
/// feed holds years of history, and one odd old event must not blank the
/// panel.
pub fn parse_ical(
    text: &str,
    time_zone: &TimeZone,
    now: OffsetDateTime,
) -> Result<ParsedCalendar, CalendarFetchError> {
    let raw_events = parse_components(text)?;
    let window = Window::new(now, time_zone).map_err(missing)?;
    let mut skipped = 0;
    let mut replaced = HashSet::new();
    for event in &raw_events {
        if let (Some(uid), Some(recurrence_id)) = (&event.uid, &event.recurrence_id) {
            match resolve(recurrence_id, time_zone) {
                Ok(moment) => {
                    replaced.insert((uid.clone(), moment));
                }
                Err(_) => skipped += 1,
            }
        }
    }
    let mut events = Vec::new();
    for (index, event) in raw_events.iter().enumerate() {
        if event.cancelled {
            continue;
        }
        let uid = event
            .uid
            .clone()
            .unwrap_or_else(|| format!("event-{index}"));
        let template = match event_when(event, time_zone) {
            Ok(when) => when,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        let is_master = !event.recurrence.is_empty() && event.recurrence_id.is_none();
        if !is_master {
            if window.overlaps(&template) {
                events.push(CalendarEvent {
                    event_id: uid,
                    title: event.summary.clone(),
                    when: template,
                });
            }
            continue;
        }
        match expand(event, &template, &window, &replaced) {
            Ok(occurrences) => events.extend(occurrences.into_iter().map(|when| CalendarEvent {
                event_id: match moment_of(&when) {
                    Moment::At(seconds) => format!("{uid}/{seconds}"),
                    Moment::Day(day) => format!("{uid}/{day}"),
                },
                title: event.summary.clone(),
                when,
            })),
            Err(_) => skipped += 1,
        }
    }
    events.sort_by_key(|event| match &event.when {
        EventWhen::Timed { start, .. } => start.unix_timestamp(),
        EventWhen::AllDay { first, .. } => first
            .to_zoned_datetime(time_zone.clone())
            .map(|zoned| zoned.timestamp().as_second())
            .unwrap_or(i64::MAX),
    });
    events.truncate(MAX_CALENDAR_EVENTS);
    Ok(ParsedCalendar { events, skipped })
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    fn stockholm() -> TimeZone {
        TimeZone::get("Europe/Stockholm").unwrap()
    }

    fn feed(events: &str) -> String {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Google Inc//Google Calendar 70.9054//EN\r\nX-WR-TIMEZONE:Europe/Stockholm\r\n{events}END:VCALENDAR\r\n"
        )
        .replace('\n', "\r\n")
        .replace("\r\r\n", "\r\n")
    }

    fn titles(parsed: &ParsedCalendar) -> Vec<&str> {
        parsed.events.iter().map(|e| e.title.as_str()).collect()
    }

    const NOW: OffsetDateTime = datetime!(2026-12-20 10:00 UTC);

    #[test]
    fn parses_timed_all_day_floating_and_folded_events_and_skips_cancelled_and_old_ones() {
        let text = feed(
            "BEGIN:VEVENT
DTSTART;TZID=Europe/Stockholm:20261221T140000
DTEND;TZID=Europe/Stockholm:20261221T150000
UID:a@google.com
SUMMARY:Tandläkare\\, Odenplan
BEGIN:VALARM
ACTION:DISPLAY
DESCRIPTION:This is an event reminder
TRIGGER:-P0DT0H30M0S
END:VALARM
END:VEVENT
BEGIN:VEVENT
DTSTART;VALUE=DATE:20261224
DTEND;VALUE=DATE:20261227
UID:b@google.com
SUMMARY:Jul hos
  mormor
END:VEVENT
BEGIN:VEVENT
DTSTART:20261222T080000Z
DURATION:PT90M
UID:c@google.com
SUMMARY:UTC med längd
END:VEVENT
BEGIN:VEVENT
DTSTART:20261223T090000
DTEND:20261223T100000
UID:d@google.com
SUMMARY:Flytande tid
END:VEVENT
BEGIN:VEVENT
DTSTART:20261222T090000Z
DTEND:20261222T100000Z
UID:e@google.com
STATUS:CANCELLED
SUMMARY:Inställt
END:VEVENT
BEGIN:VEVENT
DTSTART:20250101T090000Z
DTEND:20250101T100000Z
UID:f@google.com
SUMMARY:Gammalt
END:VEVENT
BEGIN:VEVENT
DTSTART:20261221T090000Z
DTEND:20261221T100000Z
UID:g@google.com
END:VEVENT
",
        );
        let parsed = parse_ical(&text, &stockholm(), NOW).unwrap();
        assert_eq!(parsed.skipped, 0);
        assert_eq!(
            titles(&parsed),
            [
                "",
                "Tandläkare, Odenplan",
                "UTC med längd",
                "Flytande tid",
                "Jul hos mormor"
            ]
        );
        assert_eq!(
            parsed.events[1].when,
            EventWhen::Timed {
                start: datetime!(2026-12-21 13:00 UTC),
                end: datetime!(2026-12-21 14:00 UTC),
            }
        );
        assert_eq!(
            parsed.events[2].when,
            EventWhen::Timed {
                start: datetime!(2026-12-22 08:00 UTC),
                end: datetime!(2026-12-22 09:30 UTC),
            }
        );
        assert_eq!(
            parsed.events[3].when,
            EventWhen::Timed {
                start: datetime!(2026-12-23 08:00 UTC),
                end: datetime!(2026-12-23 09:00 UTC),
            }
        );
        assert_eq!(
            parsed.events[4].when,
            EventWhen::AllDay {
                first: jiff::civil::date(2026, 12, 24),
                last: jiff::civil::date(2026, 12, 26),
            }
        );
    }

    #[test]
    fn expands_recurring_events_with_exdates_and_moved_or_cancelled_occurrences() {
        let text = feed(
            "BEGIN:VEVENT
DTSTART;TZID=Europe/Stockholm:20240102T180000
DTEND;TZID=Europe/Stockholm:20240102T190000
RRULE:FREQ=WEEKLY;BYDAY=TU,TH
EXDATE;TZID=Europe/Stockholm:20261224T180000
UID:gym@google.com
SUMMARY:Gym
END:VEVENT
BEGIN:VEVENT
DTSTART;TZID=Europe/Stockholm:20261229T200000
DTEND;TZID=Europe/Stockholm:20261229T210000
RECURRENCE-ID;TZID=Europe/Stockholm:20261229T180000
UID:gym@google.com
SUMMARY:Gym (sent)
END:VEVENT
BEGIN:VEVENT
DTSTART;TZID=Europe/Stockholm:20261231T180000
DTEND;TZID=Europe/Stockholm:20261231T190000
RECURRENCE-ID;TZID=Europe/Stockholm:20261231T180000
UID:gym@google.com
STATUS:CANCELLED
SUMMARY:Gym
END:VEVENT
BEGIN:VEVENT
DTSTART;VALUE=DATE:19801227
DTEND;VALUE=DATE:19801228
RRULE:FREQ=YEARLY
UID:bday@google.com
SUMMARY:Födelsedag
END:VEVENT
BEGIN:VEVENT
DTSTART:20100101T070000Z
DTEND:20100101T071500Z
RRULE:FREQ=DAILY;UNTIL=20261222T235959Z
UID:daily@google.com
SUMMARY:Daglig
END:VEVENT
",
        );
        let parsed = parse_ical(&text, &stockholm(), NOW).unwrap();
        assert_eq!(parsed.skipped, 0);
        let gym: Vec<_> = parsed
            .events
            .iter()
            .filter(|e| e.title.starts_with("Gym"))
            .map(|e| match e.when {
                EventWhen::Timed { start, .. } => (e.title.as_str(), start),
                EventWhen::AllDay { .. } => panic!("gym is timed"),
            })
            .collect();
        // Tue 22, (Thu 24 excluded), Tue 29 moved to 20:00, (Thu 31
        // cancelled), Sat 2 Jan is not a gym day; window ends 3 Jan 10:00 UTC.
        assert_eq!(
            gym,
            [
                ("Gym", datetime!(2026-12-22 17:00 UTC)),
                ("Gym (sent)", datetime!(2026-12-29 19:00 UTC)),
            ]
        );
        let birthdays: Vec<_> = parsed
            .events
            .iter()
            .filter(|e| e.title == "Födelsedag")
            .map(|e| e.when.clone())
            .collect();
        assert_eq!(
            birthdays,
            [EventWhen::AllDay {
                first: jiff::civil::date(2026, 12, 27),
                last: jiff::civil::date(2026, 12, 27),
            }]
        );
        let daily = parsed.events.iter().filter(|e| e.title == "Daglig").count();
        // 20 Dec 07:00 UTC is within the 12 h lookback; 21 and 22 follow.
        assert_eq!(daily, 3);
        let ids: HashSet<_> = parsed.events.iter().map(|e| e.event_id.as_str()).collect();
        assert_eq!(ids.len(), parsed.events.len(), "occurrence ids are unique");
    }

    #[test]
    fn an_unreadable_event_is_skipped_and_counted_and_a_non_calendar_body_is_an_error() {
        let text = feed(
            "BEGIN:VEVENT
DTSTART;TZID=Mars/Olympus:20261221T140000
UID:a@google.com
SUMMARY:Okänd zon
END:VEVENT
BEGIN:VEVENT
DTSTART:20261221T140000Z
RRULE:FREQ=SOMETIMES
UID:b@google.com
SUMMARY:Trasig regel
END:VEVENT
BEGIN:VEVENT
DTSTART:20261221T150000Z
UID:c@google.com
SUMMARY:Fungerar
END:VEVENT
",
        );
        let parsed = parse_ical(&text, &stockholm(), NOW).unwrap();
        assert_eq!(titles(&parsed), ["Fungerar"]);
        assert_eq!(parsed.skipped, 2);

        assert!(matches!(
            parse_ical("<!DOCTYPE html><html>Sign in</html>", &stockholm(), NOW),
            Err(CalendarFetchError::Malformed(_))
        ));
    }

    #[test]
    fn the_address_must_be_set_and_use_https() {
        // SAFETY: tests in this module are the only users of these names.
        unsafe {
            std::env::set_var("TEST_ICAL_URL_HTTP", "http://calendar.google.com/x.ics");
            std::env::set_var(
                "TEST_ICAL_URL_HTTPS",
                " https://calendar.google.com/x.ics\n",
            );
        }
        assert!(
            ical_url_from_env("TEST_ICAL_URL_UNSET")
                .unwrap_err()
                .contains("is not set")
        );
        assert!(
            ical_url_from_env("TEST_ICAL_URL_HTTP")
                .unwrap_err()
                .contains("https://")
        );
        assert_eq!(
            ical_url_from_env("TEST_ICAL_URL_HTTPS").unwrap(),
            "https://calendar.google.com/x.ics"
        );
    }

    #[test]
    fn parses_durations_and_property_parameters() {
        assert_eq!(parse_duration("PT1H30M"), Ok(5_400));
        assert_eq!(parse_duration("P1W2D"), Ok(9 * 86_400));
        assert_eq!(parse_duration("-PT15M"), Ok(-900));
        assert!(parse_duration("1H").is_err());
        let property =
            parse_property(r#"ATTENDEE;CN="Doe; Jane";ROLE=REQ:mailto:jane@example.com"#).unwrap();
        assert_eq!(property.name, "ATTENDEE");
        assert_eq!(property.param("cn"), Some("Doe; Jane"));
        assert_eq!(property.value, "mailto:jane@example.com");
    }
}
