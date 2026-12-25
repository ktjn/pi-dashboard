//! One update-agent tick, run by `pi-dashboard-update.timer`. See
//! `dashboard_pi::update_agent` for the install layout and the steps.

use dashboard_core::board_config::load_board_config;
use dashboard_core::schedule::is_within_display_window;
use dashboard_core::update_agent::parse_github_latest_release;
use dashboard_pi::github_token::{describe_github_status, read_github_token};
use dashboard_pi::http::{MAX_API_RESPONSE_BYTES, read_bounded_text};
use dashboard_pi::power::env_path;
use dashboard_pi::telemetry::in_span;
use dashboard_pi::update_agent::{
    InstallLayout, LatestRelease, OutcomeSeverity, RunOutcome, UpdateHost, health_reports,
    read_bounded_bytes, run_once,
};
use dashboard_pi::version::VERSION;
use dashboard_pi::{log_error, log_info, log_warn};
use opentelemetry::KeyValue;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use time::OffsetDateTime;

const LATEST_RELEASE_URL: &str = "https://api.github.com/repos/ktjn/pi-dashboard/releases/latest";
const HTTP_TIMEOUT: Duration = Duration::from_secs(60);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(90);
const HEALTH_POLL_INTERVAL: Duration = Duration::from_secs(1);
const DASHBOARD_UNIT: &str = "pi-dashboard.service";
const COLLECTOR_UNIT: &str = "pi-dashboard-otelcol.service";

struct SystemHost {
    client: reqwest::blocking::Client,
    board_config_path: PathBuf,
    token_path: PathBuf,
}

impl SystemHost {
    /// The token is read for every request, so replacing the file takes
    /// effect without a restart. reqwest drops the `Authorization` header
    /// when GitHub redirects a download to its storage host.
    fn get(&self, url: &str, accept: &str) -> Result<reqwest::blocking::RequestBuilder, String> {
        let token = read_github_token(&self.token_path)?;
        Ok(self
            .client
            .get(url)
            .header("User-Agent", format!("pi-dashboard-update-agent/{VERSION}"))
            .header("Accept", accept)
            .header("X-GitHub-Api-Version", "2022-11-28")
            .bearer_auth(token))
    }
}

fn require_success(
    response: reqwest::blocking::Response,
) -> Result<reqwest::blocking::Response, String> {
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(describe_github_status(response.status().as_u16()))
    }
}

impl UpdateHost for SystemHost {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    fn latest_release(&mut self, etag: Option<&str>) -> Result<LatestRelease, String> {
        let mut request = self.get(LATEST_RELEASE_URL, "application/vnd.github+json")?;
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let response = request.send().map_err(|error| error.to_string())?;
        if response.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(LatestRelease::NotModified);
        }
        let response = require_success(response)?;
        let etag = response
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let body = read_bounded_text(response, MAX_API_RESPONSE_BYTES)?;
        let assets = parse_github_latest_release(&body).map_err(|error| error.to_string())?;
        Ok(LatestRelease::Release { assets, etag })
    }

    fn download(&mut self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        let response = self
            .get(url, "application/octet-stream")?
            .send()
            .map_err(|error| error.to_string())?;
        read_bounded_bytes(require_success(response)?, max_bytes).map_err(|error| error.to_string())
    }

    fn schedule_awake(&self) -> bool {
        // An unreadable config can't say the screen is off, and the
        // dashboard itself would refuse to start on it anyway; treat it as
        // awake so a release that fixes it can still be activated.
        match load_board_config(&self.board_config_path) {
            Ok(config) => is_within_display_window(
                &config.display_windows,
                &config.time_zone,
                OffsetDateTime::now_utc(),
            )
            .unwrap_or(true),
            Err(error) => {
                log_warn!("update agent: {error}; treating the schedule as awake");
                true
            }
        }
    }

    fn restart_dashboard(&mut self) -> Result<(), String> {
        let status = Command::new("systemctl")
            .args(["--user", "restart", DASHBOARD_UNIT])
            .status()
            .map_err(|error| error.to_string())?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("systemctl exited with {status}"))
        }
    }

    fn wait_for_health(&mut self, health_path: &Path, version: &str) -> bool {
        let deadline = Instant::now() + HEALTH_TIMEOUT;
        while Instant::now() < deadline {
            if health_reports(health_path, version) {
                return true;
            }
            std::thread::sleep(HEALTH_POLL_INTERVAL);
        }
        health_reports(health_path, version)
    }
}

fn main() {
    dashboard_pi::http::install_ring_crypto_provider();

    let root = std::env::var_os("PI_DASHBOARD_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let layout = InstallLayout::new(root);
    let client = reqwest::blocking::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .https_only(true)
        .build()
        .expect("reqwest client must build");
    let mut host = SystemHost {
        client,
        board_config_path: env_path("BOARD_CONFIG_PATH", "current/board.toml"),
        token_path: env_path("GITHUB_TOKEN_PATH", "github-token"),
    };

    let telemetry = dashboard_pi::telemetry::init("pi-dashboard-update-agent");
    let result = in_span(
        "update_agent.run",
        || run_once(&layout, &mut host),
        describe_run,
    );
    let failed = match &result {
        Ok(outcome) => {
            let message = format!("update agent {VERSION}: {}", outcome.describe(VERSION));
            match outcome.severity() {
                OutcomeSeverity::Info => log_info!("{message}"),
                OutcomeSeverity::Warning => log_warn!("{message}"),
                OutcomeSeverity::Error => log_error!("{message}"),
            }
            if matches!(
                outcome,
                RunOutcome::Activated { .. } | RunOutcome::RolledBack { .. }
            ) {
                restart_collector();
            }
            false
        }
        Err(error) => {
            log_error!("update agent {VERSION}: {error}");
            true
        }
    };
    if let Some(telemetry) = telemetry {
        telemetry.shutdown();
    }
    if failed {
        std::process::exit(1);
    }
}

/// The collector's config ships in the release, so a release change
/// reloads it; `try-restart` leaves a stopped collector stopped.
fn restart_collector() {
    match Command::new("systemctl")
        .args(["--user", "try-restart", COLLECTOR_UNIT])
        .status()
    {
        Ok(status) if status.success() => {}
        Ok(status) => log_warn!("update agent: restarting {COLLECTOR_UNIT} exited with {status}"),
        Err(error) => log_warn!("update agent: restarting {COLLECTOR_UNIT} failed: {error}"),
    }
}

fn describe_run<E: std::fmt::Display>(
    result: &Result<RunOutcome, E>,
) -> (Vec<KeyValue>, Option<String>) {
    match result {
        Ok(outcome) => {
            let mut attributes = vec![KeyValue::new("update.outcome", outcome.kind())];
            match outcome {
                RunOutcome::Activated { version } | RunOutcome::StagedDeferred { version } => {
                    attributes.push(KeyValue::new("update.version", version.clone()));
                }
                RunOutcome::RolledBack { failed, kept } => {
                    attributes.push(KeyValue::new("update.failed_version", failed.clone()));
                    attributes.push(KeyValue::new("update.kept_version", kept.clone()));
                }
                _ => {}
            }
            let error = matches!(outcome.severity(), OutcomeSeverity::Error)
                .then(|| outcome.describe(VERSION));
            (attributes, error)
        }
        Err(error) => (
            vec![KeyValue::new("update.outcome", "error")],
            Some(error.to_string()),
        ),
    }
}
