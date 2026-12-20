//! Ideas panel source: the Idébank sheet shared as "Anyone with the link:
//! Viewer", read without credentials through its CSV export, one request
//! per tab (`Idéer`, `Förhållanden`).
use crate::http::{MAX_API_RESPONSE_BYTES, percent_encode_path_segment, read_bounded_text};
use dashboard_core::ideas::{
    CONDITIONS_TAB, IDEAS_TAB, IdeaBank, IdeasFetchError, IdeasSource, parse_idea_sheets,
};
use std::time::Duration as StdDuration;

pub const IDEAS_POLL_INTERVAL: StdDuration = StdDuration::from_secs(30 * 60);
const SHEETS_HTTP_TIMEOUT: StdDuration = StdDuration::from_secs(30);

fn missing(error: impl std::fmt::Display) -> IdeasFetchError {
    IdeasFetchError::MissingData(error.to_string())
}

pub fn csv_export_url(spreadsheet_id: &str) -> String {
    format!(
        "https://docs.google.com/spreadsheets/d/{}/gviz/tq",
        percent_encode_path_segment(spreadsheet_id)
    )
}

/// `headers=1`: the first row is the header, so it is never folded into
/// the column labels.
pub fn csv_export_query(tab: &str) -> [(&'static str, &str); 3] {
    [("tqx", "out:csv"), ("headers", "1"), ("sheet", tab)]
}

pub struct GoogleSheetsIdeasSource {
    client: reqwest::blocking::Client,
}

impl GoogleSheetsIdeasSource {
    pub fn new() -> Self {
        let client = reqwest::blocking::Client::builder()
            .timeout(SHEETS_HTTP_TIMEOUT)
            .build()
            .expect("reqwest client must build");
        Self { client }
    }

    fn fetch_tab(&self, spreadsheet_id: &str, tab: &str) -> Result<String, IdeasFetchError> {
        let response = self
            .client
            .get(csv_export_url(spreadsheet_id))
            .query(&csv_export_query(tab))
            .send()
            .map_err(missing)?
            .error_for_status()
            .map_err(missing)?;
        // A sheet that isn't link-shared answers with Google's sign-in page
        // (HTML, status 200) instead of an error.
        // Only HTML is refused: the CSV's own content type is not documented.
        let is_html = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.to_ascii_lowercase().contains("text/html"));
        if is_html {
            return Err(missing(
                "the sheet did not answer with CSV; is it shared as \"Anyone with the link: Viewer\"?",
            ));
        }
        read_bounded_text(response, MAX_API_RESPONSE_BYTES).map_err(missing)
    }
}

impl Default for GoogleSheetsIdeasSource {
    fn default() -> Self {
        Self::new()
    }
}

impl IdeasSource for GoogleSheetsIdeasSource {
    fn fetch_ideas(&mut self, spreadsheet_id: &str) -> Result<IdeaBank, IdeasFetchError> {
        let ideas = self.fetch_tab(spreadsheet_id, IDEAS_TAB)?;
        let conditions = self.fetch_tab(spreadsheet_id, CONDITIONS_TAB)?;
        parse_idea_sheets(&ideas, Some(&conditions))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_each_tab_as_csv_by_name_without_credentials() {
        assert_eq!(
            csv_export_url("1R1ZOcCDhs3A3b2urQHbD0O3JLjYmGRG4aQVfSZYEb0w"),
            "https://docs.google.com/spreadsheets/d/1R1ZOcCDhs3A3b2urQHbD0O3JLjYmGRG4aQVfSZYEb0w/gviz/tq"
        );
        let query = csv_export_query(IDEAS_TAB);
        assert!(query.contains(&("tqx", "out:csv")));
        assert!(query.contains(&("headers", "1")));
        assert!(query.contains(&("sheet", "Idéer")));
        assert!(csv_export_query(CONDITIONS_TAB).contains(&("sheet", "Förhållanden")));
    }
}
