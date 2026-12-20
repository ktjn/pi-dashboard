//! Google Calendar client: service-account JWT bearer flow (see
//! `google_auth`), then `events.list` for the configured shared calendar.
use crate::google_auth::{CALENDAR_READONLY_SCOPE, ServiceAccountAuth};
use crate::http::{MAX_API_RESPONSE_BYTES, percent_encode_path_segment, read_bounded_text};
use dashboard_core::calendar::{
    CALENDAR_LOOKAHEAD_DAYS, CalendarEvent, CalendarFetchError, CalendarSource,
    parse_google_calendar_events_response,
};
use std::time::Duration as StdDuration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

pub const CALENDAR_POLL_INTERVAL: StdDuration = StdDuration::from_secs(5 * 60);
/// Events that started up to this long ago are still fetched, so one that is
/// in progress is listed.
const CALENDAR_LOOKBACK: time::Duration = time::Duration::hours(12);
const CALENDAR_MAX_RESULTS: &str = "50";

fn missing(error: impl std::fmt::Display) -> CalendarFetchError {
    CalendarFetchError::MissingData(error.to_string())
}

pub struct GoogleCalendarSource {
    auth: ServiceAccountAuth,
}

impl GoogleCalendarSource {
    pub fn new(credential_ref: String) -> Self {
        Self {
            auth: ServiceAccountAuth::new(credential_ref, CALENDAR_READONLY_SCOPE),
        }
    }
}

impl CalendarSource for GoogleCalendarSource {
    fn fetch_events(
        &mut self,
        calendar_id: &str,
    ) -> Result<Vec<CalendarEvent>, CalendarFetchError> {
        let token = self.auth.access_token().map_err(missing)?;
        let now = OffsetDateTime::now_utc();
        let time_min = (now - CALENDAR_LOOKBACK)
            .format(&Rfc3339)
            .map_err(missing)?;
        let time_max = (now + time::Duration::days(CALENDAR_LOOKAHEAD_DAYS))
            .format(&Rfc3339)
            .map_err(missing)?;
        let url = format!(
            "https://www.googleapis.com/calendar/v3/calendars/{}/events",
            percent_encode_path_segment(calendar_id)
        );
        let response = self
            .auth
            .client()
            .get(&url)
            .bearer_auth(token)
            .query(&[
                ("singleEvents", "true"),
                ("orderBy", "startTime"),
                ("maxResults", CALENDAR_MAX_RESULTS),
                ("timeMin", time_min.as_str()),
                ("timeMax", time_max.as_str()),
            ])
            .send()
            .map_err(missing)?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            self.auth.invalidate();
        }
        let response = response.error_for_status().map_err(missing)?;
        let body = read_bounded_text(response, MAX_API_RESPONSE_BYTES).map_err(missing)?;
        parse_google_calendar_events_response(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encode_path_segment_preserves_unreserved_and_encodes_reserved_chars() {
        assert_eq!(percent_encode_path_segment("primary"), "primary");
        assert_eq!(
            percent_encode_path_segment("abc-123_456.789~"),
            "abc-123_456.789~"
        );
        assert_eq!(
            percent_encode_path_segment("en.swedish#holiday@group.v.calendar.google.com"),
            "en.swedish%23holiday%40group.v.calendar.google.com"
        );
        assert_eq!(
            percent_encode_path_segment("a/b c%20#?"),
            "a%2Fb%20c%2520%23%3F"
        );
    }
}
