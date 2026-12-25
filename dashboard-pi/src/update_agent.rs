//! The Pi-side update agent (`deploy-release`), run once per timer tick by
//! the `update_agent` binary, outside the dashboard process it replaces.
//!
//! Layout under the install root (the units' `WorkingDirectory`):
//!
//! ```text
//! releases/<tag>/        one unpacked release bundle per version
//! current -> releases/<tag>   what the systemd units start
//! previous -> releases/<tag>  the release `current` replaced
//! update-state.json      persisted `update-agent-state`
//! health.txt             written by the dashboard after its first frame
//! ```
//!
//! All decisions come from `dashboard_core::update_agent`; this module only
//! performs the file-system and process effects around them.

use crate::atomic_fs;
use dashboard_core::lang::Language;
use dashboard_core::update_agent::{
    ActivationDecision, DigestOutcome, HealthCheckEffect, PollEffect, ReleaseAssets,
    UpdateAgentState, UpdateAgentStatus, apply_health_check_result, begin_activation,
    decide_activation, evaluate_candidate, parse_sha256sum_digest, same_version,
    stage_if_digest_matches,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

pub const MAX_BUNDLE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_DIGEST_BYTES: u64 = 4 * 1024;

/// Every release asset must be one of this repository's; a release object
/// pointing anywhere else is refused before the token is sent to it.
pub const RELEASE_ASSET_PREFIX: &str =
    "https://api.github.com/repos/ktjn/pi-dashboard/releases/assets/";

/// Files a bundle must contain to be activated: a bundle without them could
/// never start, so it is rejected before the swap rather than after.
const REQUIRED_BUNDLE_FILES: [&str; 3] = ["dashboard-pi", "update_agent", "board.toml"];

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[derive(Debug)]
pub enum UpdateAgentIoError {
    Io(String),
    OversizedBundle { max_bytes: u64 },
    InvalidVersion(String),
    InvalidBundle(String),
}

impl fmt::Display for UpdateAgentIoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(message) => write!(f, "update agent I/O failed: {message}"),
            Self::OversizedBundle { max_bytes } => {
                write!(
                    f,
                    "release bundle exceeds maximum size of {max_bytes} bytes"
                )
            }
            Self::InvalidVersion(version) => {
                write!(f, "release version '{version}' is not a valid filename")
            }
            Self::InvalidBundle(message) => write!(f, "release bundle is invalid: {message}"),
        }
    }
}

impl std::error::Error for UpdateAgentIoError {}

fn io_error(error: impl fmt::Display) -> UpdateAgentIoError {
    UpdateAgentIoError::Io(error.to_string())
}

pub fn read_bounded_bytes<R: Read>(
    reader: R,
    max_bytes: u64,
) -> Result<Vec<u8>, UpdateAgentIoError> {
    let mut bytes = Vec::new();
    let limit = max_bytes.saturating_add(1);
    reader
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(io_error)?;
    if bytes.len() as u64 > max_bytes {
        return Err(UpdateAgentIoError::OversizedBundle { max_bytes });
    }
    Ok(bytes)
}

fn is_valid_version_segment(version: &str) -> bool {
    !version.is_empty()
        && version != "."
        && !version.starts_with('.')
        && !version.contains("..")
        && version
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

pub fn is_expected_asset_url(url: &str) -> bool {
    url.strip_prefix(RELEASE_ASSET_PREFIX)
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

/// Paths of the install root.
#[derive(Debug, Clone)]
pub struct InstallLayout {
    pub root: PathBuf,
}

impl InstallLayout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
    pub fn releases_dir(&self) -> PathBuf {
        self.root.join("releases")
    }
    pub fn release_dir(&self, version: &str) -> PathBuf {
        self.releases_dir().join(version)
    }
    pub fn current_link(&self) -> PathBuf {
        self.root.join("current")
    }
    pub fn previous_link(&self) -> PathBuf {
        self.root.join("previous")
    }
    pub fn state_path(&self) -> PathBuf {
        self.root.join("update-state.json")
    }
    pub fn health_path(&self) -> PathBuf {
        self.root.join("health.txt")
    }
}

/// Unpacks a digest-verified bundle into `releases/<version>`. The bundle is
/// extracted into a hidden partial directory first and renamed into place
/// only once it is complete, so a crash never leaves a half-extracted
/// release under a version name.
pub fn unpack_release(
    layout: &InstallLayout,
    version: &str,
    bundle_bytes: &[u8],
) -> Result<PathBuf, UpdateAgentIoError> {
    if !is_valid_version_segment(version) {
        return Err(UpdateAgentIoError::InvalidVersion(version.to_string()));
    }
    let releases = layout.releases_dir();
    std::fs::create_dir_all(&releases).map_err(io_error)?;
    let partial = releases.join(format!(".{version}.partial"));
    let archive = releases.join(format!(".{version}.tar.gz"));
    let _ = std::fs::remove_dir_all(&partial);
    std::fs::create_dir_all(&partial).map_err(io_error)?;
    atomic_fs::write_bytes_atomic(&archive, bundle_bytes).map_err(io_error)?;

    // GNU tar refuses absolute member names and `..` components by
    // default; the archive is also digest-verified before it gets here.
    let status = Command::new("tar")
        .arg("--no-same-owner")
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&partial)
        .status();
    let _ = std::fs::remove_file(&archive);
    let cleanup = |error: UpdateAgentIoError| {
        let _ = std::fs::remove_dir_all(&partial);
        error
    };
    match status {
        Ok(status) if status.success() => {}
        Ok(status) => {
            return Err(cleanup(UpdateAgentIoError::InvalidBundle(format!(
                "tar exited with {status}"
            ))));
        }
        Err(error) => return Err(cleanup(io_error(error))),
    }
    for required in REQUIRED_BUNDLE_FILES {
        if !partial.join(required).is_file() {
            return Err(cleanup(UpdateAgentIoError::InvalidBundle(format!(
                "missing {required}"
            ))));
        }
    }

    let target = layout.release_dir(version);
    let _ = std::fs::remove_dir_all(&target);
    std::fs::rename(&partial, &target).map_err(|error| cleanup(io_error(error)))?;
    Ok(target)
}

/// Atomically points `link` at `releases/<version>` (relative, so the
/// install root can move): a new link is created beside it and renamed
/// over the old one, so readers see either the old or the new target.
pub fn switch_link(link: &Path, version: &str) -> Result<(), UpdateAgentIoError> {
    if !is_valid_version_segment(version) {
        return Err(UpdateAgentIoError::InvalidVersion(version.to_string()));
    }
    let file_name = link
        .file_name()
        .ok_or_else(|| io_error("link has no file name"))?
        .to_string_lossy()
        .into_owned();
    let staging = link.with_file_name(format!(".{file_name}.new"));
    let _ = std::fs::remove_file(&staging);
    std::os::unix::fs::symlink(Path::new("releases").join(version), &staging).map_err(io_error)?;
    std::fs::rename(&staging, link).map_err(io_error)
}

/// The version a link points at, i.e. the last path component of its target.
pub fn linked_version(link: &Path) -> Option<String> {
    let target = std::fs::read_link(link).ok()?;
    target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
}

/// Removes every release directory (and leftover partial extraction) except
/// the ones `current` and `previous` point at.
pub fn prune_releases(layout: &InstallLayout) -> Result<(), UpdateAgentIoError> {
    let keep: Vec<String> = [layout.current_link(), layout.previous_link()]
        .iter()
        .filter_map(|link| linked_version(link))
        .collect();
    let entries = std::fs::read_dir(layout.releases_dir()).map_err(io_error)?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if keep.contains(&name) {
            continue;
        }
        let path = entry.path();
        let result = if path.is_dir() && !path.is_symlink() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        if let Err(error) = result {
            crate::log_warn!("update agent: could not prune {}: {error}", path.display());
        }
    }
    Ok(())
}

/// `update-agent-state` as persisted between timer runs, plus the ETag of
/// the last fully processed `releases/latest` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PersistedUpdateState {
    pub current_version: String,
    pub last_known_good_version: String,
    #[serde(default)]
    pub candidate_version: Option<String>,
    #[serde(default)]
    pub candidate_digest: Option<String>,
    pub status: String,
    #[serde(default)]
    pub last_checked_at: Option<String>,
    #[serde(default)]
    pub etag: Option<String>,
}

fn status_label(status: UpdateAgentStatus) -> &'static str {
    match status {
        UpdateAgentStatus::Idle => "idle",
        UpdateAgentStatus::Staged => "staged",
        UpdateAgentStatus::Activating => "activating",
        UpdateAgentStatus::RolledBack => "rolled_back",
    }
}

fn parse_status(label: &str) -> UpdateAgentStatus {
    match label {
        "staged" => UpdateAgentStatus::Staged,
        "activating" => UpdateAgentStatus::Activating,
        "rolled_back" => UpdateAgentStatus::RolledBack,
        _ => UpdateAgentStatus::Idle,
    }
}

impl PersistedUpdateState {
    pub fn from_core(state: &UpdateAgentState, etag: Option<String>) -> Self {
        Self {
            current_version: state.current_version.clone(),
            last_known_good_version: state.last_known_good_version.clone(),
            candidate_version: state.candidate_version.clone(),
            candidate_digest: state.candidate_digest.clone(),
            status: status_label(state.status).to_string(),
            last_checked_at: state
                .last_checked_at
                .and_then(|time| time.format(&Rfc3339).ok()),
            etag,
        }
    }

    pub fn to_core(&self) -> UpdateAgentState {
        UpdateAgentState {
            current_version: self.current_version.clone(),
            last_known_good_version: self.last_known_good_version.clone(),
            candidate_version: self.candidate_version.clone(),
            candidate_digest: self.candidate_digest.clone(),
            status: parse_status(&self.status),
            last_checked_at: self
                .last_checked_at
                .as_deref()
                .and_then(|text| OffsetDateTime::parse(text, &Rfc3339).ok()),
        }
    }

    /// What the dashboard shows after a rollback: the version that failed
    /// and the one it kept. `None` unless the last activation rolled back.
    pub fn rollback_notice(&self, lang: Language) -> Option<String> {
        if parse_status(&self.status) != UpdateAgentStatus::RolledBack {
            return None;
        }
        let failed = self.candidate_version.as_deref()?;
        Some(lang.update_rolled_back(failed, &self.current_version))
    }
}

pub fn read_persisted_state(path: &Path) -> Option<PersistedUpdateState> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_state(
    layout: &InstallLayout,
    state: &UpdateAgentState,
    etag: Option<String>,
) -> Result<(), UpdateAgentIoError> {
    let persisted = PersistedUpdateState::from_core(state, etag);
    let json = serde_json::to_vec_pretty(&persisted).map_err(io_error)?;
    atomic_fs::write_bytes_atomic(&layout.state_path(), &json).map_err(io_error)
}

/// The persisted state, or a fresh one for the release `current` points at
/// (the first run after `install.sh`). Errors only when nothing is
/// installed, since there would be nothing to roll back to.
fn load_state(
    layout: &InstallLayout,
) -> Result<(UpdateAgentState, Option<String>), UpdateAgentIoError> {
    if let Some(persisted) = read_persisted_state(&layout.state_path()) {
        return Ok((persisted.to_core(), persisted.etag));
    }
    let current = linked_version(&layout.current_link()).ok_or_else(|| {
        io_error(format!(
            "{} is not a release link; run install.sh first",
            layout.current_link().display()
        ))
    })?;
    Ok((UpdateAgentState::starting_at(current), None))
}

/// The result of asking GitHub for the latest release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LatestRelease {
    NotModified,
    Release {
        assets: ReleaseAssets,
        etag: Option<String>,
    },
}

/// The side effects the agent needs outside the file system, so the run
/// can be tested without network, systemd or a display.
pub trait UpdateHost {
    fn now(&self) -> OffsetDateTime;
    fn latest_release(&mut self, etag: Option<&str>) -> Result<LatestRelease, String>;
    fn download(&mut self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String>;
    fn schedule_awake(&self) -> bool;
    fn restart_dashboard(&mut self) -> Result<(), String>;
    /// Waits until the dashboard reports `version` healthy, or gives up.
    fn wait_for_health(&mut self, health_path: &Path, version: &str) -> bool;
}

/// What one run did, for logging and tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    UpToDate,
    PollFailed(String),
    DownloadFailed(String),
    DigestMismatch,
    StagedDeferred { version: String },
    Activated { version: String },
    RolledBack { failed: String, kept: String },
}

/// How loudly a run's outcome is logged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutcomeSeverity {
    Info,
    Warning,
    Error,
}

impl RunOutcome {
    /// Release changes and failures stand out in the journal: activating a
    /// release is a warning, rolling one back an error.
    pub fn severity(&self) -> OutcomeSeverity {
        match self {
            RunOutcome::UpToDate | RunOutcome::StagedDeferred { .. } => OutcomeSeverity::Info,
            RunOutcome::PollFailed(_)
            | RunOutcome::DownloadFailed(_)
            | RunOutcome::DigestMismatch
            | RunOutcome::Activated { .. } => OutcomeSeverity::Warning,
            RunOutcome::RolledBack { .. } => OutcomeSeverity::Error,
        }
    }

    /// A short machine-readable outcome name, for telemetry.
    pub fn kind(&self) -> &'static str {
        match self {
            RunOutcome::UpToDate => "up_to_date",
            RunOutcome::PollFailed(_) => "poll_failed",
            RunOutcome::DownloadFailed(_) => "download_failed",
            RunOutcome::DigestMismatch => "digest_mismatch",
            RunOutcome::StagedDeferred { .. } => "staged_deferred",
            RunOutcome::Activated { .. } => "activated",
            RunOutcome::RolledBack { .. } => "rolled_back",
        }
    }

    /// One log line naming the versions involved; `running` is the
    /// agent's own version, the one that was active when the run started.
    pub fn describe(&self, running: &str) -> String {
        match self {
            RunOutcome::UpToDate => format!("{running} is up to date"),
            RunOutcome::PollFailed(error) => format!("release check failed: {error}"),
            RunOutcome::DownloadFailed(error) => format!("download failed: {error}"),
            RunOutcome::DigestMismatch => "downloaded bundle failed its digest check".to_string(),
            RunOutcome::StagedDeferred { version } => {
                format!("{version} staged; activation waits for the next scheduled wake")
            }
            RunOutcome::Activated { version } => {
                format!("activated {version}, replacing {running}")
            }
            RunOutcome::RolledBack { failed, kept } => {
                format!("rolled back: {failed} failed its health check, kept {kept}")
            }
        }
    }
}

/// True when the health file names `version`.
pub fn health_reports(health_path: &Path, version: &str) -> bool {
    std::fs::read_to_string(health_path)
        .map(|text| same_version(text.trim(), version))
        .unwrap_or(false)
}

fn download_and_unpack(
    layout: &InstallLayout,
    host: &mut impl UpdateHost,
    state: &UpdateAgentState,
    version: &str,
    bundle_url: &str,
    digest_url: &str,
) -> Result<(UpdateAgentState, DigestOutcome), String> {
    for url in [bundle_url, digest_url] {
        if !is_expected_asset_url(url) {
            return Err(format!(
                "refusing asset outside {RELEASE_ASSET_PREFIX}: {url}"
            ));
        }
    }
    let digest_bytes = host.download(digest_url, MAX_DIGEST_BYTES)?;
    let digest_text = String::from_utf8(digest_bytes).map_err(|error| error.to_string())?;
    let published = parse_sha256sum_digest(&digest_text).map_err(|error| error.to_string())?;
    let bundle = host.download(bundle_url, MAX_BUNDLE_BYTES)?;
    let (staged, outcome) = stage_if_digest_matches(state, &published, &sha256_hex(&bundle));
    if outcome == DigestOutcome::Verified {
        unpack_release(layout, version, &bundle).map_err(|error| error.to_string())?;
    }
    Ok((staged, outcome))
}

/// Resolves an `Activating` state: waits for the candidate's health report,
/// then promotes it or switches `current` back and restarts the
/// last-known-good release.
fn finish_activation(
    layout: &InstallLayout,
    host: &mut impl UpdateHost,
    state: &UpdateAgentState,
) -> (UpdateAgentState, RunOutcome) {
    let candidate = state
        .candidate_version
        .clone()
        .unwrap_or_else(|| state.current_version.clone());
    let passed = host.wait_for_health(&layout.health_path(), &candidate);
    let (next, effect) = apply_health_check_result(state, passed);
    match effect {
        HealthCheckEffect::Activated { version } => {
            if let Err(error) = prune_releases(layout) {
                crate::log_warn!("update agent: pruning old releases failed: {error}");
            }
            (next, RunOutcome::Activated { version })
        }
        HealthCheckEffect::RolledBack { restore_version } => {
            if let Err(error) = switch_link(&layout.current_link(), &restore_version) {
                crate::log_error!(
                    "update agent: switching back to {restore_version} failed: {error}"
                );
            }
            if let Err(error) = host.restart_dashboard() {
                crate::log_error!("update agent: restarting {restore_version} failed: {error}");
            }
            (
                next,
                RunOutcome::RolledBack {
                    failed: candidate,
                    kept: restore_version,
                },
            )
        }
    }
}

fn activate(
    layout: &InstallLayout,
    host: &mut impl UpdateHost,
    state: &UpdateAgentState,
    etag: Option<String>,
) -> Result<(UpdateAgentState, RunOutcome), UpdateAgentIoError> {
    let candidate = state
        .candidate_version
        .clone()
        .ok_or_else(|| io_error("no staged candidate"))?;
    if let Some(running) = linked_version(&layout.current_link())
        && layout.release_dir(&running).is_dir()
    {
        switch_link(&layout.previous_link(), &running)?;
    }
    let _ = std::fs::remove_file(layout.health_path());
    let activating = begin_activation(state);
    // Persisted before the swap and restart so an interrupted run resumes
    // the health check on its next tick instead of trusting the candidate.
    save_state(layout, &activating, etag.clone())?;
    switch_link(&layout.current_link(), &candidate)?;
    if let Err(error) = host.restart_dashboard() {
        crate::log_error!("update agent: restarting into {candidate} failed: {error}");
    }
    Ok(finish_activation(layout, host, &activating))
}

/// One timer tick: resume an interrupted activation, poll GitHub, download
/// and verify a new candidate, and activate it while the screen is
/// scheduled on. Persists state after every step that changes it.
pub fn run_once(
    layout: &InstallLayout,
    host: &mut impl UpdateHost,
) -> Result<RunOutcome, UpdateAgentIoError> {
    let (mut state, mut etag) = load_state(layout)?;
    if state.status == UpdateAgentStatus::Activating {
        let (next, outcome) = finish_activation(layout, host, &state);
        save_state(layout, &next, etag)?;
        return Ok(outcome);
    }

    let mut outcome = RunOutcome::UpToDate;
    match host.latest_release(etag.as_deref()) {
        Err(error) => outcome = RunOutcome::PollFailed(error),
        Ok(LatestRelease::NotModified) => state.last_checked_at = Some(host.now()),
        Ok(LatestRelease::Release {
            assets,
            etag: new_etag,
        }) => {
            let (next, effect) = evaluate_candidate(&state, assets, host.now());
            match effect {
                PollEffect::NoAction => {
                    state = next;
                    etag = new_etag;
                }
                PollEffect::DownloadRequested {
                    version,
                    bundle_url,
                    digest_url,
                } => match download_and_unpack(
                    layout,
                    host,
                    &next,
                    &version,
                    &bundle_url,
                    &digest_url,
                ) {
                    // The ETag is only remembered once a release is fully
                    // processed, so a failed or mismatched download is
                    // fetched again on the next tick instead of being
                    // hidden behind a 304.
                    Ok((staged, DigestOutcome::Verified)) => {
                        state = staged;
                        etag = new_etag;
                    }
                    Ok((dropped, DigestOutcome::Mismatch)) => {
                        state = dropped;
                        outcome = RunOutcome::DigestMismatch;
                    }
                    Err(error) => {
                        state.last_checked_at = next.last_checked_at;
                        outcome = RunOutcome::DownloadFailed(error);
                    }
                },
            }
        }
    }
    save_state(layout, &state, etag.clone())?;

    match decide_activation(&state, host.schedule_awake()) {
        ActivationDecision::ActivateNow => {
            let (next, activation) = activate(layout, host, &state, etag.clone())?;
            save_state(layout, &next, etag)?;
            Ok(activation)
        }
        ActivationDecision::DeferUntilWake => Ok(RunOutcome::StagedDeferred {
            version: state.candidate_version.clone().unwrap_or_default(),
        }),
        ActivationDecision::NotReady => Ok(outcome),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use time::macros::datetime;

    static UNIQUE_SUFFIX: AtomicU64 = AtomicU64::new(0);

    fn temp_root(name: &str) -> PathBuf {
        let suffix = UNIQUE_SUFFIX.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "pi-dashboard-update-{name}-{}-{suffix}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    /// A real `.tar.gz` bundle with the files a release must contain.
    fn bundle(marker: &str) -> Vec<u8> {
        let src = temp_root("bundle-src");
        for name in REQUIRED_BUNDLE_FILES {
            std::fs::write(src.join(name), format!("{name} {marker}")).unwrap();
        }
        let archive = src.with_extension("tar.gz");
        let status = Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&src)
            .arg(".")
            .status()
            .unwrap();
        assert!(status.success());
        let bytes = std::fs::read(&archive).unwrap();
        let _ = std::fs::remove_dir_all(&src);
        let _ = std::fs::remove_file(&archive);
        bytes
    }

    fn install(layout: &InstallLayout, version: &str) {
        unpack_release(layout, version, &bundle(version)).unwrap();
        switch_link(&layout.current_link(), version).unwrap();
    }

    fn assets(version: &str) -> ReleaseAssets {
        ReleaseAssets {
            version: version.to_string(),
            bundle_url: format!("{RELEASE_ASSET_PREFIX}1"),
            digest_url: format!("{RELEASE_ASSET_PREFIX}2"),
        }
    }

    struct FakeHost {
        latest: Result<LatestRelease, String>,
        bundle: Vec<u8>,
        published_digest: String,
        awake: bool,
        healthy_versions: Vec<String>,
        restarts: Vec<Option<String>>,
        downloads: usize,
        root: PathBuf,
        seen_etag: Option<String>,
    }

    impl FakeHost {
        fn new(root: &Path, version: &str) -> Self {
            let bundle = bundle(version);
            Self {
                latest: Ok(LatestRelease::Release {
                    assets: assets(version),
                    etag: Some(format!("\"etag-{version}\"")),
                }),
                published_digest: sha256_hex(&bundle),
                bundle,
                awake: true,
                healthy_versions: Vec::new(),
                restarts: Vec::new(),
                downloads: 0,
                root: root.to_path_buf(),
                seen_etag: None,
            }
        }
    }

    impl UpdateHost for FakeHost {
        fn now(&self) -> OffsetDateTime {
            datetime!(2026-12-20 12:00:00 UTC)
        }
        fn latest_release(&mut self, etag: Option<&str>) -> Result<LatestRelease, String> {
            self.seen_etag = etag.map(str::to_string);
            self.latest.clone()
        }
        fn download(&mut self, url: &str, _max_bytes: u64) -> Result<Vec<u8>, String> {
            self.downloads += 1;
            if url.ends_with("/2") {
                Ok(format!("{}  bundle.tar.gz\n", self.published_digest).into_bytes())
            } else {
                Ok(self.bundle.clone())
            }
        }
        fn schedule_awake(&self) -> bool {
            self.awake
        }
        fn restart_dashboard(&mut self) -> Result<(), String> {
            let running = linked_version(&self.root.join("current"));
            // Simulates the dashboard writing its health file after its
            // first frame, for versions that start successfully.
            if let Some(version) = &running
                && self.healthy_versions.contains(version)
            {
                std::fs::write(self.root.join("health.txt"), version).unwrap();
            }
            self.restarts.push(running);
            Ok(())
        }
        fn wait_for_health(&mut self, health_path: &Path, version: &str) -> bool {
            health_reports(health_path, version)
        }
    }

    fn persisted(layout: &InstallLayout) -> PersistedUpdateState {
        read_persisted_state(&layout.state_path()).expect("state must be persisted")
    }

    #[test]
    fn sha256_hex_matches_a_known_test_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn read_bounded_bytes_accepts_input_up_to_limit() {
        let data = b"exact-size";
        let result = read_bounded_bytes(&data[..], data.len() as u64).expect("within limit");
        assert_eq!(result, data);
    }

    #[test]
    fn read_bounded_bytes_rejects_input_exceeding_limit() {
        let data = b"too-many-bytes";
        let err = read_bounded_bytes(&data[..], 4).expect_err("must reject oversized input");
        assert!(matches!(
            err,
            UpdateAgentIoError::OversizedBundle { max_bytes: 4 }
        ));
    }

    #[test]
    fn unpack_release_rejects_path_traversal_and_invalid_versions() {
        let layout = InstallLayout::new(temp_root("invalid-version"));
        for invalid in [
            "",
            ".",
            "..",
            "../escape",
            "a/b",
            "a\\b",
            "v1..2",
            " v1.0.0 ",
            "C:evil",
            "v1:0",
            ".hidden",
        ] {
            let err = unpack_release(&layout, invalid, b"bytes")
                .expect_err("invalid version must be rejected");
            assert!(
                matches!(err, UpdateAgentIoError::InvalidVersion(_)),
                "expected InvalidVersion for {invalid:?}, got {err:?}"
            );
        }
    }

    #[test]
    fn unpack_release_rejects_a_bundle_missing_required_files_and_leaves_nothing_behind() {
        let layout = InstallLayout::new(temp_root("incomplete-bundle"));
        let err = unpack_release(&layout, "v1.0.0", b"not a tarball").expect_err("must fail");
        assert!(matches!(err, UpdateAgentIoError::InvalidBundle(_)));
        let leftovers: Vec<_> = std::fs::read_dir(layout.releases_dir()).unwrap().collect();
        assert!(leftovers.is_empty(), "partial extraction must be removed");
    }

    #[test]
    fn switch_link_replaces_the_target_atomically_with_a_relative_link() {
        let layout = InstallLayout::new(temp_root("switch-link"));
        install(&layout, "v1.0.0");
        unpack_release(&layout, "v1.1.0", &bundle("v1.1.0")).unwrap();
        switch_link(&layout.current_link(), "v1.1.0").unwrap();
        assert_eq!(
            std::fs::read_link(layout.current_link()).unwrap(),
            Path::new("releases/v1.1.0")
        );
        assert_eq!(
            std::fs::read_to_string(layout.current_link().join("dashboard-pi")).unwrap(),
            "dashboard-pi v1.1.0"
        );
    }

    #[test]
    fn asset_urls_outside_this_repository_are_refused() {
        assert!(is_expected_asset_url(&assets("v1.0.0").bundle_url));
        for url in [
            "https://api.github.com/repos/someone-else/pi-dashboard/releases/assets/1",
            "http://api.github.com/repos/ktjn/pi-dashboard/releases/assets/1",
            "https://github.com/ktjn/pi-dashboard/releases/download/v1/x.tar.gz",
        ] {
            assert!(!is_expected_asset_url(url), "{url}");
        }
        for rest in ["", "../../evil", "1/../2", "1?x=y"] {
            let url = format!("{RELEASE_ASSET_PREFIX}{rest}");
            assert!(!is_expected_asset_url(&url), "{url}");
        }
    }

    #[test]
    fn a_healthy_release_is_activated_and_the_previous_one_kept_for_rollback() {
        let root = temp_root("activate");
        let layout = InstallLayout::new(&root);
        install(&layout, "v1.0.0");
        let mut host = FakeHost::new(&root, "v1.1.0");
        host.healthy_versions.push("v1.1.0".to_string());

        let outcome = run_once(&layout, &mut host).unwrap();

        assert_eq!(
            outcome,
            RunOutcome::Activated {
                version: "v1.1.0".to_string()
            }
        );
        assert_eq!(
            linked_version(&layout.current_link()).as_deref(),
            Some("v1.1.0")
        );
        assert_eq!(
            linked_version(&layout.previous_link()).as_deref(),
            Some("v1.0.0")
        );
        assert!(layout.release_dir("v1.0.0").is_dir());
        let state = persisted(&layout);
        assert_eq!(state.current_version, "v1.1.0");
        assert_eq!(state.last_known_good_version, "v1.1.0");
        assert_eq!(state.status, "idle");
        assert_eq!(state.etag.as_deref(), Some("\"etag-v1.1.0\""));
    }

    #[test]
    fn a_release_that_never_reports_healthy_rolls_back_and_is_not_retried() {
        let root = temp_root("rollback");
        let layout = InstallLayout::new(&root);
        install(&layout, "v1.0.0");
        let mut host = FakeHost::new(&root, "v1.1.0");
        host.healthy_versions.push("v1.0.0".to_string());

        let outcome = run_once(&layout, &mut host).unwrap();

        assert_eq!(
            outcome,
            RunOutcome::RolledBack {
                failed: "v1.1.0".to_string(),
                kept: "v1.0.0".to_string()
            }
        );
        assert_eq!(
            linked_version(&layout.current_link()).as_deref(),
            Some("v1.0.0")
        );
        assert_eq!(
            host.restarts,
            vec![Some("v1.1.0".to_string()), Some("v1.0.0".to_string())]
        );
        let state = persisted(&layout);
        assert_eq!(state.status, "rolled_back");
        assert_eq!(
            state.rollback_notice(Language::Swedish).as_deref(),
            Some("v1.1.0 misslyckades, behöll v1.0.0")
        );

        // Next tick, same latest release: nothing is downloaded or restarted.
        let downloads = host.downloads;
        let restarts = host.restarts.len();
        let outcome = run_once(&layout, &mut host).unwrap();
        assert_eq!(outcome, RunOutcome::UpToDate);
        assert_eq!(host.downloads, downloads);
        assert_eq!(host.restarts.len(), restarts);
        assert_eq!(
            linked_version(&layout.current_link()).as_deref(),
            Some("v1.0.0")
        );
    }

    #[test]
    fn a_digest_mismatch_never_unpacks_or_activates_and_is_retried_next_tick() {
        let root = temp_root("mismatch");
        let layout = InstallLayout::new(&root);
        install(&layout, "v1.0.0");
        let mut host = FakeHost::new(&root, "v1.1.0");
        host.published_digest = "0".repeat(64);

        let outcome = run_once(&layout, &mut host).unwrap();

        assert_eq!(outcome, RunOutcome::DigestMismatch);
        assert!(!layout.release_dir("v1.1.0").exists());
        assert!(host.restarts.is_empty());
        assert_eq!(
            linked_version(&layout.current_link()).as_deref(),
            Some("v1.0.0")
        );
        assert_eq!(
            persisted(&layout).etag,
            None,
            "a mismatch must not be cached by ETag"
        );
    }

    #[test]
    fn during_standby_a_verified_release_waits_and_activates_on_wake_without_redownload() {
        let root = temp_root("standby");
        let layout = InstallLayout::new(&root);
        install(&layout, "v1.0.0");
        let mut host = FakeHost::new(&root, "v1.1.0");
        host.healthy_versions.push("v1.1.0".to_string());
        host.awake = false;

        let outcome = run_once(&layout, &mut host).unwrap();
        assert_eq!(
            outcome,
            RunOutcome::StagedDeferred {
                version: "v1.1.0".to_string()
            }
        );
        assert!(host.restarts.is_empty());
        assert_eq!(
            linked_version(&layout.current_link()).as_deref(),
            Some("v1.0.0")
        );

        host.awake = true;
        host.latest = Ok(LatestRelease::NotModified);
        let downloads = host.downloads;
        let outcome = run_once(&layout, &mut host).unwrap();
        assert_eq!(
            outcome,
            RunOutcome::Activated {
                version: "v1.1.0".to_string()
            }
        );
        assert_eq!(host.downloads, downloads);
        assert_eq!(host.seen_etag.as_deref(), Some("\"etag-v1.1.0\""));
    }

    #[test]
    fn a_failing_github_poll_leaves_the_running_release_untouched_but_still_activates_a_staged_one()
    {
        let root = temp_root("poll-fails");
        let layout = InstallLayout::new(&root);
        install(&layout, "v1.0.0");
        let mut host = FakeHost::new(&root, "v1.1.0");
        host.latest = Err("network down".to_string());

        let outcome = run_once(&layout, &mut host).unwrap();
        assert_eq!(outcome, RunOutcome::PollFailed("network down".to_string()));
        assert!(host.restarts.is_empty());
        assert_eq!(persisted(&layout).current_version, "v1.0.0");

        // Staged on an earlier tick, then GitHub goes away before wake.
        host.latest = Ok(LatestRelease::Release {
            assets: assets("v1.1.0"),
            etag: None,
        });
        host.awake = false;
        run_once(&layout, &mut host).unwrap();
        host.awake = true;
        host.latest = Err("network down".to_string());
        host.healthy_versions.push("v1.1.0".to_string());
        let outcome = run_once(&layout, &mut host).unwrap();
        assert_eq!(
            outcome,
            RunOutcome::Activated {
                version: "v1.1.0".to_string()
            }
        );
    }

    #[test]
    fn an_interrupted_activation_resumes_the_health_check_on_the_next_tick() {
        let root = temp_root("interrupted");
        let layout = InstallLayout::new(&root);
        install(&layout, "v1.0.0");
        unpack_release(&layout, "v1.1.0", &bundle("v1.1.0")).unwrap();
        switch_link(&layout.current_link(), "v1.1.0").unwrap();
        let activating = UpdateAgentState {
            candidate_version: Some("v1.1.0".to_string()),
            candidate_digest: Some("a".repeat(64)),
            status: UpdateAgentStatus::Activating,
            ..UpdateAgentState::starting_at("v1.0.0")
        };
        save_state(&layout, &activating, None).unwrap();
        let mut host = FakeHost::new(&root, "v1.1.0");

        // No health report from v1.1.0: roll back to the last known good.
        let outcome = run_once(&layout, &mut host).unwrap();
        assert_eq!(
            outcome,
            RunOutcome::RolledBack {
                failed: "v1.1.0".to_string(),
                kept: "v1.0.0".to_string()
            }
        );
        assert_eq!(
            linked_version(&layout.current_link()).as_deref(),
            Some("v1.0.0")
        );
    }

    #[test]
    fn activation_prunes_releases_older_than_the_previous_one() {
        let root = temp_root("prune");
        let layout = InstallLayout::new(&root);
        install(&layout, "v1.0.0");
        for version in ["v1.1.0", "v1.2.0"] {
            let mut host = FakeHost::new(&root, version);
            host.healthy_versions.push(version.to_string());
            run_once(&layout, &mut host).unwrap();
        }
        assert!(!layout.release_dir("v1.0.0").exists());
        assert!(layout.release_dir("v1.1.0").is_dir());
        assert!(layout.release_dir("v1.2.0").is_dir());
    }

    #[test]
    fn run_once_refuses_to_start_without_an_installed_release() {
        let layout = InstallLayout::new(temp_root("not-installed"));
        let mut host = FakeHost::new(&layout.root, "v1.0.0");
        assert!(run_once(&layout, &mut host).is_err());
    }

    #[test]
    fn rollback_notice_is_only_shown_after_a_rollback() {
        let idle = PersistedUpdateState::from_core(&UpdateAgentState::starting_at("v1.0.0"), None);
        assert_eq!(idle.rollback_notice(Language::Swedish), None);
        let round_trip = PersistedUpdateState::from_core(&idle.to_core(), None);
        assert_eq!(round_trip, idle);
    }

    #[test]
    fn release_changes_and_failures_are_logged_above_info() {
        let rolled_back = RunOutcome::RolledBack {
            failed: "v0.3.0".to_string(),
            kept: "v0.2.0".to_string(),
        };
        assert_eq!(rolled_back.severity(), OutcomeSeverity::Error);
        assert_eq!(
            rolled_back.describe("v0.2.0"),
            "rolled back: v0.3.0 failed its health check, kept v0.2.0"
        );
        let activated = RunOutcome::Activated {
            version: "v0.3.0".to_string(),
        };
        assert_eq!(activated.severity(), OutcomeSeverity::Warning);
        assert_eq!(
            activated.describe("v0.2.0"),
            "activated v0.3.0, replacing v0.2.0"
        );
        assert_eq!(activated.kind(), "activated");
        for failure in [
            RunOutcome::PollFailed("timeout".to_string()),
            RunOutcome::DownloadFailed("reset".to_string()),
            RunOutcome::DigestMismatch,
        ] {
            assert_eq!(failure.severity(), OutcomeSeverity::Warning);
        }
        assert_eq!(RunOutcome::UpToDate.severity(), OutcomeSeverity::Info);
    }
}
