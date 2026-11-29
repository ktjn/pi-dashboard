//! Google Calendar client: service-account JWT bearer flow, then
//! `events.list` for the configured shared calendar.
use dashboard_core::calendar::{
    CALENDAR_LOOKAHEAD_DAYS, CalendarEvent, CalendarFetchError, CalendarSource,
    parse_google_calendar_events_response,
};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde::{Deserialize, Serialize};
use std::time::Duration as StdDuration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

pub const CALENDAR_POLL_INTERVAL: StdDuration = StdDuration::from_secs(5 * 60);
const CALENDAR_HTTP_TIMEOUT: StdDuration = StdDuration::from_secs(10);
const CALENDAR_TOKEN_SCOPE: &str = "https://www.googleapis.com/auth/calendar.readonly";
const CALENDAR_TOKEN_LIFETIME_SECONDS: i64 = 3600;
const CALENDAR_TOKEN_REFRESH_SKEW_SECONDS: i64 = 30;
/// Events that started up to this long ago are still fetched, so one that is
/// in progress is listed.
const CALENDAR_LOOKBACK: time::Duration = time::Duration::hours(12);
const CALENDAR_MAX_RESULTS: &str = "50";

#[derive(Debug, Deserialize)]
struct ServiceAccountKey {
    client_email: String,
    private_key: String,
    #[serde(default = "default_token_uri")]
    token_uri: String,
}

fn default_token_uri() -> String {
    "https://oauth2.googleapis.com/token".to_string()
}

#[derive(Debug, Serialize)]
struct ServiceAccountClaims<'a> {
    iss: &'a str,
    scope: &'a str,
    aud: &'a str,
    exp: i64,
    iat: i64,
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    expires_in: Option<i64>,
}

fn load_service_account_key(credential_ref: &str) -> Result<ServiceAccountKey, CalendarFetchError> {
    let path = std::env::var(credential_ref)
        .map_err(|_| CalendarFetchError::MissingData(format!("{credential_ref} is not set")))?;
    let contents = std::fs::read_to_string(&path)
        .map_err(|error| CalendarFetchError::MissingData(format!("{path}: {error}")))?;
    serde_json::from_str(&contents)
        .map_err(|error| CalendarFetchError::InvalidJson(error.to_string()))
}

pub fn percent_encode_path_segment(segment: &str) -> String {
    let mut encoded = String::with_capacity(segment.len());
    for byte in segment.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(*byte as char);
            }
            other => {
                use std::fmt::Write;
                let _ = write!(&mut encoded, "%{other:02X}");
            }
        }
    }
    encoded
}

fn missing(error: impl std::fmt::Display) -> CalendarFetchError {
    CalendarFetchError::MissingData(error.to_string())
}

pub struct GoogleCalendarSource {
    client: reqwest::blocking::Client,
    credential_ref: String,
    cached_token: Option<(String, OffsetDateTime)>,
}

impl GoogleCalendarSource {
    pub fn new(credential_ref: String) -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(CALENDAR_HTTP_TIMEOUT)
            .build()
            .expect("reqwest client must build");
        Self {
            client,
            credential_ref,
            cached_token: None,
        }
    }

    fn access_token(&mut self) -> Result<String, CalendarFetchError> {
        let now = OffsetDateTime::now_utc();
        if let Some((token, expires_at)) = &self.cached_token
            && now < *expires_at
        {
            return Ok(token.clone());
        }

        let key = load_service_account_key(&self.credential_ref)?;
        let iat = now.unix_timestamp();
        let claims = ServiceAccountClaims {
            iss: &key.client_email,
            scope: CALENDAR_TOKEN_SCOPE,
            aud: &key.token_uri,
            exp: iat + CALENDAR_TOKEN_LIFETIME_SECONDS,
            iat,
        };
        let encoding_key = EncodingKey::from_rsa_pem(key.private_key.as_bytes())
            .map_err(|error| missing(format!("service account private key: {error}")))?;
        let assertion = encode(&Header::new(Algorithm::RS256), &claims, &encoding_key)
            .map_err(|error| missing(format!("JWT signing failed: {error}")))?;

        let body = self
            .client
            .post(&key.token_uri)
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                ("assertion", assertion.as_str()),
            ])
            .send()
            .map_err(missing)?
            .error_for_status()
            .map_err(missing)?
            .text()
            .map_err(missing)?;
        let token_response: TokenResponse = serde_json::from_str(&body)
            .map_err(|error| CalendarFetchError::InvalidJson(error.to_string()))?;

        let expires_in = token_response
            .expires_in
            .unwrap_or(CALENDAR_TOKEN_LIFETIME_SECONDS);
        let expires_at = now + time::Duration::seconds(expires_in)
            - time::Duration::seconds(CALENDAR_TOKEN_REFRESH_SKEW_SECONDS);
        self.cached_token = Some((token_response.access_token.clone(), expires_at));
        Ok(token_response.access_token)
    }
}

impl CalendarSource for GoogleCalendarSource {
    fn fetch_events(
        &mut self,
        calendar_id: &str,
    ) -> Result<Vec<CalendarEvent>, CalendarFetchError> {
        let token = self.access_token()?;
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
        let body = self
            .client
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
            .map_err(missing)?
            .error_for_status()
            .map_err(missing)?
            .text()
            .map_err(missing)?;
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
