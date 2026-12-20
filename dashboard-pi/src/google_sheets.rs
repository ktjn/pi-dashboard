//! Google Sheets client for the ideas panel: service-account JWT bearer flow
//! (see `google_auth`, read-only scope), then one `values:batchGet` for the
//! Idébank's `Idéer` and `Förhållanden` tabs.
use crate::google_auth::{SHEETS_READONLY_SCOPE, ServiceAccountAuth};
use crate::http::{MAX_API_RESPONSE_BYTES, percent_encode_path_segment, read_bounded_text};
use dashboard_core::ideas::{
    CONDITIONS_TAB, IDEAS_TAB, IdeaBank, IdeasFetchError, IdeasSource, parse_sheets_batch_get,
};
use std::time::Duration as StdDuration;

pub const IDEAS_POLL_INTERVAL: StdDuration = StdDuration::from_secs(30 * 60);

fn missing(error: impl std::fmt::Display) -> IdeasFetchError {
    IdeasFetchError::MissingData(error.to_string())
}

pub fn batch_get_url(spreadsheet_id: &str) -> String {
    format!(
        "https://sheets.googleapis.com/v4/spreadsheets/{}/values:batchGet",
        percent_encode_path_segment(spreadsheet_id)
    )
}

/// Numbers as JSON numbers (a Swedish-locale sheet formats `-15` as
/// `−15`), dates as the sheet shows them (`2026-12-20`).
pub const BATCH_GET_QUERY: [(&str, &str); 4] = [
    ("ranges", IDEAS_TAB),
    ("ranges", CONDITIONS_TAB),
    ("valueRenderOption", "UNFORMATTED_VALUE"),
    ("dateTimeRenderOption", "FORMATTED_STRING"),
];

pub struct GoogleSheetsIdeasSource {
    auth: ServiceAccountAuth,
}

impl GoogleSheetsIdeasSource {
    pub fn new(credential_ref: String) -> Self {
        Self {
            auth: ServiceAccountAuth::new(credential_ref, SHEETS_READONLY_SCOPE),
        }
    }
}

impl IdeasSource for GoogleSheetsIdeasSource {
    fn fetch_ideas(&mut self, spreadsheet_id: &str) -> Result<IdeaBank, IdeasFetchError> {
        let token = self.auth.access_token().map_err(missing)?;
        let response = self
            .auth
            .client()
            .get(batch_get_url(spreadsheet_id))
            .bearer_auth(token)
            .query(&BATCH_GET_QUERY)
            .send()
            .map_err(missing)?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            self.auth.invalidate();
        }
        let response = response.error_for_status().map_err(missing)?;
        let body = read_bounded_text(response, MAX_API_RESPONSE_BYTES).map_err(missing)?;
        parse_sheets_batch_get(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_both_tabs_read_only_with_unformatted_numbers() {
        assert_eq!(
            batch_get_url("1R1ZOcCDhs3A3b2urQHbD0O3JLjYmGRG4aQVfSZYEb0w"),
            "https://sheets.googleapis.com/v4/spreadsheets/1R1ZOcCDhs3A3b2urQHbD0O3JLjYmGRG4aQVfSZYEb0w/values:batchGet"
        );
        assert!(BATCH_GET_QUERY.contains(&("ranges", "Idéer")));
        assert!(BATCH_GET_QUERY.contains(&("ranges", "Förhållanden")));
        assert!(BATCH_GET_QUERY.contains(&("valueRenderOption", "UNFORMATTED_VALUE")));
        assert!(SHEETS_READONLY_SCOPE.ends_with("spreadsheets.readonly"));
    }
}
