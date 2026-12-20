//! Google service-account JWT bearer flow (RFC 7523), shared by the
//! read-only Google clients (calendar, ideas sheet). One instance per scope.
use crate::http::{MAX_API_RESPONSE_BYTES, read_bounded_text};
use jsonwebtoken::{Algorithm, EncodingKey, Header, encode};
use serde::{Deserialize, Serialize};
use std::time::Duration as StdDuration;
use time::OffsetDateTime;

pub const CALENDAR_READONLY_SCOPE: &str = "https://www.googleapis.com/auth/calendar.readonly";
pub const SHEETS_READONLY_SCOPE: &str = "https://www.googleapis.com/auth/spreadsheets.readonly";
const GOOGLE_HTTP_TIMEOUT: StdDuration = StdDuration::from_secs(10);
const TOKEN_LIFETIME_SECONDS: i64 = 3600;
const TOKEN_REFRESH_SKEW_SECONDS: i64 = 30;

/// No `Debug`: this holds the service-account private key, and an
/// accidental `{:?}` (e.g. in a future error message) must not be able to
/// print it.
#[derive(Deserialize)]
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

/// No `Debug`: this holds the bearer access token, which must not be able
/// to leak via an accidental `{:?}`.
#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    expires_in: Option<i64>,
}

fn load_service_account_key(credential_ref: &str) -> Result<ServiceAccountKey, String> {
    let path = std::env::var(credential_ref).map_err(|_| format!("{credential_ref} is not set"))?;
    let contents = std::fs::read_to_string(&path).map_err(|error| format!("{path}: {error}"))?;
    serde_json::from_str(&contents)
        .map_err(|error| format!("service account key is not valid JSON: {error}"))
}

fn missing(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// Refuses to send the signed JWT assertion to anything but an `https://`
/// endpoint: `token_uri` comes from the service-account key file, and a
/// misconfigured or tampered-with key could otherwise redirect it to a
/// plaintext or attacker-controlled endpoint.
fn require_https_token_uri(token_uri: &str) -> Result<(), String> {
    if token_uri.starts_with("https://") {
        Ok(())
    } else {
        Err(missing(format!(
            "service account token_uri '{token_uri}' does not use https://"
        )))
    }
}

/// Clamped rather than trusted outright: the token server granted at most
/// `TOKEN_LIFETIME_SECONDS` (that's what the JWT's `exp` claim
/// requested), and a floor above the refresh skew keeps the computed
/// `expires_at` from landing at or before the current time on a
/// buggy/hostile near-zero value.
fn clamp_expires_in(expires_in: Option<i64>) -> i64 {
    expires_in
        .unwrap_or(TOKEN_LIFETIME_SECONDS)
        .clamp(TOKEN_REFRESH_SKEW_SECONDS + 1, TOKEN_LIFETIME_SECONDS)
}

/// No `Debug`: this caches the bearer access token.
pub struct ServiceAccountAuth {
    client: reqwest::blocking::Client,
    credential_ref: String,
    scope: &'static str,
    cached_token: Option<(String, OffsetDateTime)>,
}

impl ServiceAccountAuth {
    pub fn new(credential_ref: String, scope: &'static str) -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(GOOGLE_HTTP_TIMEOUT)
            .build()
            .expect("reqwest client must build");
        Self {
            client,
            credential_ref,
            scope,
            cached_token: None,
        }
    }

    /// The HTTP client for API calls made with this token.
    pub fn client(&self) -> &reqwest::blocking::Client {
        &self.client
    }

    /// Drops the cached token after the API rejected it (revoked, clock
    /// skew, ...), so the *next* poll re-authenticates immediately instead
    /// of retrying with the same bad token until its own cached expiry (up
    /// to an hour) arrives.
    pub fn invalidate(&mut self) {
        self.cached_token = None;
    }

    pub fn access_token(&mut self) -> Result<String, String> {
        let now = OffsetDateTime::now_utc();
        if let Some((token, expires_at)) = &self.cached_token
            && now < *expires_at
        {
            return Ok(token.clone());
        }

        let key = load_service_account_key(&self.credential_ref)?;
        require_https_token_uri(&key.token_uri)?;
        let iat = now.unix_timestamp();
        let claims = ServiceAccountClaims {
            iss: &key.client_email,
            scope: self.scope,
            aud: &key.token_uri,
            exp: iat + TOKEN_LIFETIME_SECONDS,
            iat,
        };
        let encoding_key = EncodingKey::from_rsa_pem(key.private_key.as_bytes())
            .map_err(|error| missing(format!("service account private key: {error}")))?;
        let assertion = encode(&Header::new(Algorithm::RS256), &claims, &encoding_key)
            .map_err(|error| missing(format!("JWT signing failed: {error}")))?;

        let response = self
            .client
            .post(&key.token_uri)
            .form(&[
                ("grant_type", "urn:ietf:params:oauth:grant-type:jwt-bearer"),
                ("assertion", assertion.as_str()),
            ])
            .send()
            .map_err(missing)?
            .error_for_status()
            .map_err(missing)?;
        let body = read_bounded_text(response, MAX_API_RESPONSE_BYTES).map_err(missing)?;
        let token_response: TokenResponse = serde_json::from_str(&body)
            .map_err(|error| format!("token response is not valid JSON: {error}"))?;

        let expires_in = clamp_expires_in(token_response.expires_in);
        let expires_at = now + time::Duration::seconds(expires_in)
            - time::Duration::seconds(TOKEN_REFRESH_SKEW_SECONDS);
        self.cached_token = Some((token_response.access_token.clone(), expires_at));
        Ok(token_response.access_token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn require_https_token_uri_accepts_https_and_rejects_everything_else() {
        assert!(require_https_token_uri("https://oauth2.googleapis.com/token").is_ok());
        assert!(require_https_token_uri("http://oauth2.googleapis.com/token").is_err());
        assert!(require_https_token_uri("javascript://alert(1)").is_err());
        assert!(require_https_token_uri("").is_err());
    }

    #[test]
    fn clamp_expires_in_falls_back_to_the_requested_lifetime_when_absent() {
        assert_eq!(clamp_expires_in(None), TOKEN_LIFETIME_SECONDS);
    }

    #[test]
    fn clamp_expires_in_rejects_a_value_too_small_to_clear_the_refresh_skew() {
        assert_eq!(clamp_expires_in(Some(0)), TOKEN_REFRESH_SKEW_SECONDS + 1);
        assert_eq!(
            clamp_expires_in(Some(-1000)),
            TOKEN_REFRESH_SKEW_SECONDS + 1
        );
    }

    #[test]
    fn clamp_expires_in_at_the_exact_lower_boundary() {
        // Exactly at the skew: too small to clear it, must still clamp up.
        assert_eq!(
            clamp_expires_in(Some(TOKEN_REFRESH_SKEW_SECONDS)),
            TOKEN_REFRESH_SKEW_SECONDS + 1
        );
        // One second above: the lowest value that's actually valid, passes
        // through unchanged.
        assert_eq!(
            clamp_expires_in(Some(TOKEN_REFRESH_SKEW_SECONDS + 1)),
            TOKEN_REFRESH_SKEW_SECONDS + 1
        );
    }

    #[test]
    fn clamp_expires_in_never_exceeds_what_was_actually_requested() {
        assert_eq!(
            clamp_expires_in(Some(TOKEN_LIFETIME_SECONDS * 100)),
            TOKEN_LIFETIME_SECONDS
        );
    }

    #[test]
    fn clamp_expires_in_passes_through_an_in_range_value_unchanged() {
        let in_range = TOKEN_LIFETIME_SECONDS / 2;
        assert_eq!(clamp_expires_in(Some(in_range)), in_range);
    }
}
