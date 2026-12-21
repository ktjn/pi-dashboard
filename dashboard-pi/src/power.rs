use crate::atomic_fs;
use dashboard_core::schedule::{
    DisplayPowerControl, DisplayPowerError, LoggingDisplayPowerControl,
};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

const DEFAULT_DISPLAY_OUTPUT: &str = "DSI-1";

pub fn env_path(var_name: &str, default_path: &str) -> PathBuf {
    std::env::var(var_name)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default_path))
}

pub fn write_touch_wake_until_atomic(path: &Path, until: OffsetDateTime) -> io::Result<()> {
    let formatted = until.format(&Rfc3339).map_err(io::Error::other)?;
    atomic_fs::write_bytes_atomic(path, formatted.as_bytes())
}

pub fn clear_touch_wake_file(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub fn read_touch_wake_until(path: &Path) -> Option<OffsetDateTime> {
    let contents = std::fs::read_to_string(path).ok()?;
    let trimmed = contents.trim();
    if trimmed.is_empty() {
        return None;
    }
    OffsetDateTime::parse(trimmed, &Rfc3339).ok()
}

pub struct WlrRandrDisplayPowerControl {
    output: String,
}

impl WlrRandrDisplayPowerControl {
    pub fn new(output: impl Into<String>) -> Self {
        Self {
            output: output.into(),
        }
    }
}

pub fn wlr_randr_args(output: &str, on: bool) -> [String; 3] {
    [
        "--output".to_string(),
        output.to_string(),
        if on { "--on" } else { "--off" }.to_string(),
    ]
}

/// A hung `wlr-randr` (e.g. a frozen Wayland compositor) must not be able to
/// block the display-power reconciliation thread forever.
const WLR_RANDR_TIMEOUT: Duration = Duration::from_secs(5);

/// Polls `child` for up to `timeout`, killing it if it hasn't exited by
/// then. `std::process::Command` has no built-in timeout, so this spawns
/// and waits manually instead of using `.status()`, which blocks
/// unconditionally until the child exits.
fn wait_with_timeout(
    child: &mut std::process::Child,
    timeout: Duration,
) -> io::Result<std::process::ExitStatus> {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!("process did not exit within {timeout:?}"),
            ));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl DisplayPowerControl for WlrRandrDisplayPowerControl {
    fn set_power(&mut self, on: bool) -> Result<(), DisplayPowerError> {
        let mut child = Command::new("wlr-randr")
            .args(wlr_randr_args(&self.output, on))
            .spawn()
            .map_err(|error| DisplayPowerError::BacklightControlUnavailable(error.to_string()))?;
        let status = wait_with_timeout(&mut child, WLR_RANDR_TIMEOUT)
            .map_err(|error| DisplayPowerError::BacklightControlUnavailable(error.to_string()))?;
        if !status.success() {
            return Err(DisplayPowerError::BacklightControlUnavailable(format!(
                "wlr-randr exited with {status}"
            )));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PowerBackendChoice {
    WlrRandr { output: String },
    Logging,
}

pub fn resolve_power_backend_choice(
    backend_env: Option<&str>,
    output_env: Option<&str>,
    is_linux: bool,
) -> PowerBackendChoice {
    let default_backend = if is_linux { "wlr-randr" } else { "null" };
    let backend = backend_env
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(default_backend);
    let output = output_env
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_DISPLAY_OUTPUT)
        .to_string();

    match backend {
        "wlr-randr" => PowerBackendChoice::WlrRandr { output },
        "null" => PowerBackendChoice::Logging,
        other => {
            crate::log_warn!(
                "unknown DISPLAY_POWER_BACKEND '{other}'; falling back to logging backend"
            );
            PowerBackendChoice::Logging
        }
    }
}

pub fn select_display_power_control() -> Box<dyn DisplayPowerControl + Send> {
    let backend_env = std::env::var("DISPLAY_POWER_BACKEND").ok();
    let output_env = std::env::var("DISPLAY_OUTPUT").ok();
    match resolve_power_backend_choice(
        backend_env.as_deref(),
        output_env.as_deref(),
        cfg!(target_os = "linux"),
    ) {
        PowerBackendChoice::WlrRandr { output } => {
            Box::new(WlrRandrDisplayPowerControl::new(output))
        }
        PowerBackendChoice::Logging => Box::new(LoggingDisplayPowerControl::new()),
    }
}

#[derive(Clone, Default)]
pub struct WakeSignal {
    inner: Arc<(Mutex<u64>, Condvar)>,
}

impl WakeSignal {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn notify(&self) {
        let (lock, cvar) = &*self.inner;
        let mut generation = lock.lock().expect("wake signal mutex poisoned");
        *generation = generation.wrapping_add(1);
        cvar.notify_all();
    }

    pub fn wait_timeout(&self, duration: Duration) -> bool {
        let (lock, cvar) = &*self.inner;
        let guard = lock.lock().expect("wake signal mutex poisoned");
        let start_generation = *guard;
        let (guard, _) = cvar
            .wait_timeout_while(guard, duration, |generation| {
                *generation == start_generation
            })
            .expect("wake signal mutex poisoned");
        *guard != start_generation
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wlr_randr_args_builds_on_and_off_commands() {
        assert_eq!(wlr_randr_args("DSI-1", true), ["--output", "DSI-1", "--on"]);
        assert_eq!(
            wlr_randr_args("HDMI-A-1", false),
            ["--output", "HDMI-A-1", "--off"]
        );
    }

    fn quick_exit_command() -> Command {
        if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.args(["/C", "exit 0"]);
            command
        } else {
            Command::new("true")
        }
    }

    fn sleep_command(seconds: u64) -> Command {
        if cfg!(windows) {
            let mut command = Command::new("powershell");
            command.args([
                "-NoProfile",
                "-Command",
                &format!("Start-Sleep -Seconds {seconds}"),
            ]);
            command
        } else {
            let mut command = Command::new("sleep");
            command.arg(seconds.to_string());
            command
        }
    }

    #[test]
    fn wait_with_timeout_returns_the_exit_status_of_a_process_that_finishes_in_time() {
        let mut child = quick_exit_command().spawn().expect("process must spawn");
        let status = wait_with_timeout(&mut child, Duration::from_secs(5))
            .expect("process must exit before the timeout");
        assert!(status.success());
    }

    #[test]
    fn wait_with_timeout_kills_and_errors_on_a_process_that_outlives_the_timeout() {
        let mut child = sleep_command(30).spawn().expect("process must spawn");
        let result = wait_with_timeout(&mut child, Duration::from_millis(200));
        assert!(result.is_err());
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
        // The process must actually have been killed, not just abandoned:
        // a non-blocking wait on an already-reaped child returns Some(_).
        assert!(child.try_wait().expect("try_wait must not error").is_some());
    }

    #[test]
    fn resolve_power_backend_choice_defaults_by_platform_and_respects_overrides() {
        assert_eq!(
            resolve_power_backend_choice(None, None, true),
            PowerBackendChoice::WlrRandr {
                output: "DSI-1".to_string()
            }
        );
        assert_eq!(
            resolve_power_backend_choice(None, None, false),
            PowerBackendChoice::Logging
        );
        assert_eq!(
            resolve_power_backend_choice(Some("wlr-randr"), Some("HDMI-A-1"), false),
            PowerBackendChoice::WlrRandr {
                output: "HDMI-A-1".to_string()
            }
        );
        assert_eq!(
            resolve_power_backend_choice(Some("null"), Some("DSI-1"), true),
            PowerBackendChoice::Logging
        );
    }

    #[test]
    fn wake_signal_returns_true_when_notified_before_timeout() {
        let signal = WakeSignal::new();
        let notifier = signal.clone();
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            notifier.notify();
        });

        let woken = signal.wait_timeout(Duration::from_secs(2));
        handle.join().expect("notifier thread must not panic");
        assert!(woken);
    }

    #[test]
    fn wake_signal_returns_false_when_timeout_elapses() {
        let signal = WakeSignal::new();
        assert!(!signal.wait_timeout(Duration::from_millis(20)));
    }

    #[test]
    fn touch_wake_file_round_trips_clears_and_ignores_missing_or_malformed() {
        let path = std::env::temp_dir().join(format!(
            "pi-dashboard-touch-wake-test-{}.txt",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);

        assert_eq!(read_touch_wake_until(&path), None);
        clear_touch_wake_file(&path).expect("clearing missing file must succeed");

        let until = time::OffsetDateTime::from_unix_timestamp(1_795_600_800).expect("valid ts");
        write_touch_wake_until_atomic(&path, until).expect("atomic write must succeed");
        assert_eq!(read_touch_wake_until(&path), Some(until));

        clear_touch_wake_file(&path).expect("clearing existing file must succeed");
        assert_eq!(read_touch_wake_until(&path), None);

        std::fs::write(&path, "not-a-timestamp").expect("corrupt fixture must write");
        assert_eq!(read_touch_wake_until(&path), None);
        let _ = std::fs::remove_file(&path);
    }
}
