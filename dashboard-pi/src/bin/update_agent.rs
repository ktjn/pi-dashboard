//! One update-agent tick, run by `pi-dashboard-update.timer`. See
//! `dashboard_pi::update_agent` for the install layout and the steps.

use dashboard_core::board_config::load_board_config;
use dashboard_core::schedule::is_within_display_window;
use dashboard_core::update_agent::parse_github_latest_release;
use dashboard_pi::http::{MAX_API_RESPONSE_BYTES, read_bounded_text};
use dashboard_pi::power::env_path;
use dashboard_pi::update_agent::{
    InstallLayout, LatestRelease, UpdateHost, health_reports, read_bounded_bytes, run_once,
};
use dashboard_pi::version::VERSION;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use time::OffsetDateTime;

const LATEST_RELEASE_URL: &str = "https://api.github.com/repos/ktjn/pi-dashboard/releases/latest";
const HTTP_TIMEOUT: Duration = Duration::from_secs(60);
const HEALTH_TIMEOUT: Duration = Duration::from_secs(90);
const HEALTH_POLL_INTERVAL: Duration = Duration::from_secs(1);
const DASHBOARD_UNIT: &str = "pi-dashboard.service";

struct SystemHost {
    client: reqwest::blocking::Client,
    board_config_path: PathBuf,
}

impl SystemHost {
    fn get(&self, url: &str) -> reqwest::blocking::RequestBuilder {
        self.client
            .get(url)
            .header("User-Agent", format!("pi-dashboard-update-agent/{VERSION}"))
    }
}

impl UpdateHost for SystemHost {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    fn latest_release(&mut self, etag: Option<&str>) -> Result<LatestRelease, String> {
        let mut request = self
            .get(LATEST_RELEASE_URL)
            .header("Accept", "application/vnd.github+json")
            .header("X-GitHub-Api-Version", "2022-11-28");
        if let Some(etag) = etag {
            request = request.header("If-None-Match", etag);
        }
        let response = request.send().map_err(|error| error.to_string())?;
        if response.status() == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(LatestRelease::NotModified);
        }
        let response = response
            .error_for_status()
            .map_err(|error| error.to_string())?;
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
            .get(url)
            .send()
            .map_err(|error| error.to_string())?
            .error_for_status()
            .map_err(|error| error.to_string())?;
        read_bounded_bytes(response, max_bytes).map_err(|error| error.to_string())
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
                eprintln!("update agent: {error}; treating the schedule as awake");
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
    };

    match run_once(&layout, &mut host) {
        Ok(outcome) => println!("update agent {VERSION}: {outcome:?}"),
        Err(error) => {
            eprintln!("update agent {VERSION}: {error}");
            std::process::exit(1);
        }
    }
}
