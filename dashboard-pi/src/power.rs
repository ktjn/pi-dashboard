use crate::atomic_fs;
use crate::remote_control::read_override_state;
use dashboard_core::schedule::{
    DisplayPowerControl, DisplayPowerError, LoggingDisplayPowerControl, OverridePower,
    OverrideState, active_override_power, reconcile, resolved_power,
};
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DisplayEvent {
    #[default]
    Tick,
    Timer,
    Tap,
    RemoteOn,
    RemoteOff,
    Clear,
}

#[derive(Clone, Debug)]
pub struct DisplayDecision {
    pub visible: bool,
    pub powered: bool,
    pub wake_until: Option<OffsetDateTime>,
    pub next_transition: Option<OffsetDateTime>,
    pub override_state: Option<OverrideState>,
    pub power_error: Option<String>,
}

impl DisplayDecision {
    pub fn initial(visible: bool) -> Self {
        Self {
            visible,
            powered: true,
            wake_until: None,
            next_transition: None,
            override_state: None,
            power_error: None,
        }
    }

    pub fn visible_at(&self, now: OffsetDateTime) -> bool {
        self.visible && self.next_transition.is_none_or(|until| now < until)
    }
}

const BLACK_DURATION: time::Duration = time::Duration::minutes(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
struct Standby {
    scheduled: bool,
    manual_on: Option<bool>,
    blank_at: i128,
    temporary: bool,
    changed_at: i128,
    output_on: bool,
}

impl Standby {
    fn blank_time(self) -> Result<OffsetDateTime, String> {
        OffsetDateTime::from_unix_timestamp_nanos(self.blank_at).map_err(|e| e.to_string())
    }

    fn decision(self, now: OffsetDateTime) -> Result<DisplayDecision, String> {
        let blank_at = self.blank_time()?;
        let off_at = blank_at + BLACK_DURATION;
        let visible = now < blank_at;
        let powered = now < off_at;
        Ok(DisplayDecision {
            visible,
            powered,
            wake_until: (visible && self.temporary).then_some(blank_at),
            next_transition: if visible {
                Some(blank_at)
            } else {
                powered.then_some(off_at)
            },
            ..DisplayDecision::initial(visible)
        })
    }
}

pub struct DisplayPolicy {
    path: PathBuf,
    wake: Option<time::Duration>,
    last_power: Option<bool>,
}

impl DisplayPolicy {
    pub fn new(path: PathBuf, wake_seconds: Option<u32>) -> Self {
        Self {
            path,
            wake: wake_seconds.map(|s| time::Duration::seconds(i64::from(s))),
            last_power: None,
        }
    }

    fn lock(&self) -> io::Result<File> {
        if let Some(parent) = self.path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let mut path = self.path.as_os_str().to_owned();
        path.push(".lock");
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path)?;
        file.lock()?;
        Ok(file)
    }

    pub fn reconcile(
        &mut self,
        override_path: &Path,
        schedule_awake: bool,
        now: OffsetDateTime,
        event: DisplayEvent,
        control: &mut dyn DisplayPowerControl,
    ) -> Result<DisplayDecision, String> {
        let _lock = self.lock().map_err(|error| error.to_string())?;
        let override_state = read_override_state(override_path);
        let active = active_override_power(override_state, now);
        let awake = resolved_power(reconcile(schedule_awake, active));
        let mut decision = if let Some(wake) = self.wake {
            self.staged(schedule_awake, active, now, event, wake)?
        } else {
            DisplayDecision {
                powered: awake,
                ..DisplayDecision::initial(awake)
            }
        };
        decision.override_state = override_state;
        if self.last_power != Some(decision.powered) {
            match control.set_power(decision.powered) {
                Ok(()) => self.last_power = Some(decision.powered),
                Err(error) => {
                    self.last_power = None;
                    decision.power_error = Some(error.to_string());
                }
            }
        }
        Ok(decision)
    }

    fn staged(
        &mut self,
        scheduled: bool,
        active: Option<OverridePower>,
        now: OffsetDateTime,
        event: DisplayEvent,
        wake: time::Duration,
    ) -> Result<DisplayDecision, String> {
        let contents = match std::fs::read_to_string(&self.path) {
            Ok(data) => data,
            Err(error) if error.kind() == io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(error.to_string()),
        };
        let previous = serde_json::from_str::<Standby>(&contents)
            .ok()
            .filter(|state| {
                event == DisplayEvent::Timer
                    || state.changed_at
                        <= (now + time::Duration::seconds(65)).unix_timestamp_nanos()
            });
        let awake = resolved_power(reconcile(scheduled, active));
        let manual_on = active.map(|power| power == OverridePower::On);
        let now_ns = now.unix_timestamp_nanos();
        let mut state = previous.unwrap_or_else(|| {
            let legacy = OffsetDateTime::parse(contents.trim(), &Rfc3339).ok();
            let blank = if awake {
                now + wake
            } else {
                legacy.unwrap_or(now)
            };
            Standby {
                scheduled,
                manual_on,
                blank_at: blank.unix_timestamp_nanos(),
                temporary: !awake && legacy.is_some(),
                changed_at: now_ns,
                output_on: true,
            }
        });
        if matches!(event, DisplayEvent::Tick | DisplayEvent::Timer) && now_ns < state.changed_at {
            let changed_at = OffsetDateTime::from_unix_timestamp_nanos(state.changed_at)
                .map_err(|error| error.to_string())?;
            return state.decision(changed_at);
        }
        let prior = state.decision(now)?;
        let start = scheduled && !state.scheduled;
        let changed = state.manual_on != manual_on;
        if event == DisplayEvent::Tap {
            state.blank_at = (now + wake).unix_timestamp_nanos();
            state.temporary = !awake || !prior.visible || state.temporary;
        } else if event == DisplayEvent::RemoteOn || (awake && (start || changed)) {
            state.blank_at = (now + wake).unix_timestamp_nanos();
            state.temporary = false;
        } else if event == DisplayEvent::RemoteOff
            || (changed && manual_on == Some(false))
            || (!awake && !state.temporary)
        {
            state.blank_at = state.blank_at.min(now_ns);
            state.temporary = false;
        }
        state.scheduled = scheduled;
        state.manual_on = manual_on;
        let decision = state.decision(now)?;
        if state.output_on != decision.powered {
            self.last_power = None;
            state.output_on = decision.powered;
        }
        if previous != Some(state) {
            state.changed_at = now_ns;
            let data = serde_json::to_vec(&state).map_err(|error| error.to_string())?;
            atomic_fs::write_bytes_atomic(&self.path, &data).map_err(|error| error.to_string())?;
        }
        Ok(decision)
    }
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
    use dashboard_core::schedule::NullDisplayPowerControl;

    fn paths(label: &str) -> (PathBuf, PathBuf) {
        let path = std::env::temp_dir().join(format!(
            "dashboard-standby-{label}-{}-{}",
            std::process::id(),
            OffsetDateTime::now_utc().unix_timestamp_nanos()
        ));
        let manual = path.with_extension("json");
        (path, manual)
    }

    #[test]
    fn a_tap_on_black_during_normal_hours_survives_scheduled_standby() {
        let (path, manual) = paths("temporary");
        let mut policy = DisplayPolicy::new(path, Some(120));
        let mut control = NullDisplayPowerControl::new();
        let mut step = |at, schedule, event| {
            policy
                .reconcile(
                    &manual,
                    schedule,
                    OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(at),
                    event,
                    &mut control,
                )
                .unwrap()
        };
        assert!(step(0, true, DisplayEvent::Tick).visible);
        assert!(!step(120, true, DisplayEvent::Tick).visible);
        assert!(step(130, true, DisplayEvent::Tap).visible);
        assert!(step(140, false, DisplayEvent::Tick).visible);
        assert!(step(249, false, DisplayEvent::Tick).visible);
        assert!(!step(250, false, DisplayEvent::Tick).visible);
    }

    #[test]
    fn scheduled_start_resets_a_custom_wake_while_standby_and_off_do_not_restart_black() {
        let (path, manual) = paths("schedule");
        let mut policy = DisplayPolicy::new(path, Some(30));
        let mut control = NullDisplayPowerControl::new();
        let mut step = |at, schedule, event| {
            policy
                .reconcile(
                    &manual,
                    schedule,
                    OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(at),
                    event,
                    &mut control,
                )
                .unwrap()
        };
        assert!(!step(0, false, DisplayEvent::Tick).visible);
        assert!(step(300, false, DisplayEvent::Tap).visible);
        assert!(step(310, true, DisplayEvent::Tick).visible);
        assert!(step(339, true, DisplayEvent::Tick).visible);
        assert!(!step(340, true, DisplayEvent::Tick).visible);
        assert!(!step(350, false, DisplayEvent::Tick).visible);
        assert!(!step(640, false, DisplayEvent::RemoteOff).powered);
        assert!(step(650, false, DisplayEvent::Tap).visible);
        assert!(step(670, false, DisplayEvent::Tap).visible);
        assert!(step(690, false, DisplayEvent::Tick).visible);
        assert!(!step(695, false, DisplayEvent::RemoteOff).visible);
        assert!(!step(995, false, DisplayEvent::Tick).powered);
        std::fs::write(
            &manual,
            r#"{"power":"on","override_until":"1970-01-01T01:00:00Z"}"#,
        )
        .unwrap();
        assert!(step(996, false, DisplayEvent::RemoteOn).visible);
        assert!(step(1025, false, DisplayEvent::Tick).visible);
    }

    #[test]
    fn failed_switches_retry_on_the_next_tick_even_after_a_tap() {
        #[derive(Default)]
        struct Intermittent(Vec<bool>);
        impl DisplayPowerControl for Intermittent {
            fn set_power(&mut self, on: bool) -> Result<(), DisplayPowerError> {
                self.0.push(on);
                if self.0.len() % 2 == 1 {
                    return Err(DisplayPowerError::BacklightControlUnavailable(
                        "failed switch".into(),
                    ));
                }
                Ok(())
            }
        }
        let (path, manual) = paths("fail");
        let mut policy = DisplayPolicy::new(path, Some(120));
        let mut control = Intermittent::default();
        let mut step = |at, event| {
            policy
                .reconcile(
                    &manual,
                    false,
                    OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(at),
                    event,
                    &mut control,
                )
                .unwrap()
        };
        for (elapsed, event) in [
            (0, DisplayEvent::Tick),
            (300, DisplayEvent::Tick),
            (302, DisplayEvent::Tap),
        ] {
            assert!(step(elapsed, event).power_error.is_some());
            assert!(step(elapsed + 1, DisplayEvent::Tick).power_error.is_none());
        }
        assert_eq!(control.0, [true, true, false, false, true, true]);
    }

    #[test]
    fn tap_at_exact_output_cutoff_wins_in_both_lock_orders() {
        for timer_first in [true, false] {
            let (path, manual) = paths("simultaneous");
            let mut app = DisplayPolicy::new(path.clone(), Some(120));
            let mut timer = DisplayPolicy::new(path, Some(120));
            let mut control = NullDisplayPowerControl::new();
            let start = OffsetDateTime::UNIX_EPOCH;
            let cutoff = start + time::Duration::seconds(420);
            let mut step = |policy: &mut DisplayPolicy, at, event| {
                policy
                    .reconcile(&manual, true, at, event, &mut control)
                    .unwrap()
            };
            assert!(step(&mut app, start, DisplayEvent::Tick).visible);
            if timer_first {
                assert!(!step(&mut timer, cutoff, DisplayEvent::Timer).powered);
            }
            let wake = step(&mut app, cutoff, DisplayEvent::Tap);
            assert!(wake.powered && wake.visible);
            if !timer_first {
                assert!(step(&mut timer, cutoff, DisplayEvent::Timer).visible);
            }
            assert!(
                step(
                    &mut app,
                    cutoff + time::Duration::seconds(119),
                    DisplayEvent::Tick
                )
                .visible
            );
            assert!(
                !step(
                    &mut app,
                    cutoff + time::Duration::seconds(120),
                    DisplayEvent::Tick
                )
                .visible
            );
            assert_eq!(control.calls().last(), Some(&true));
        }
    }

    #[test]
    fn app_and_timer_share_cutoff_and_a_delayed_tick_cannot_undo_a_wake() {
        let (path, manual) = paths("cutoff");
        let mut app = DisplayPolicy::new(path.clone(), Some(120));
        let mut control = NullDisplayPowerControl::new();
        let now = OffsetDateTime::UNIX_EPOCH + time::Duration::days(20000);
        let tick =
            |policy: &mut DisplayPolicy, at, event, backend: &mut NullDisplayPowerControl| {
                policy
                    .reconcile(
                        &manual,
                        true,
                        now + time::Duration::seconds(at),
                        event,
                        backend,
                    )
                    .unwrap()
            };
        assert!(tick(&mut app, 0, DisplayEvent::Tick, &mut control).visible);
        assert!(tick(&mut app, 119, DisplayEvent::Tick, &mut control).visible);
        assert!(!tick(&mut app, 120, DisplayEvent::Tick, &mut control).visible);
        for (elapsed, on) in [(419, true), (420, false)] {
            let mut timer = DisplayPolicy::new(path.clone(), Some(120));
            assert_eq!(
                tick(&mut timer, elapsed, DisplayEvent::Tick, &mut control).powered,
                on
            );
        }
        assert!(tick(&mut app, 419, DisplayEvent::Tap, &mut control).visible);
        let mut stale = DisplayPolicy::new(path.clone(), Some(120));
        assert!(tick(&mut stale, 420, DisplayEvent::Tick, &mut control).visible);
        assert_eq!(control.calls(), &[true, true, false, true, true]);
        let mut delayed = DisplayPolicy::new(path.clone(), Some(120));
        let restored = delayed
            .reconcile(
                &manual,
                false,
                now + time::Duration::seconds(300),
                DisplayEvent::Timer,
                &mut control,
            )
            .unwrap();
        assert!(restored.visible_at(now + time::Duration::seconds(538)));
        let corrected = tick(&mut app, -3600, DisplayEvent::Tick, &mut control);
        assert!(!corrected.visible_at(now - time::Duration::seconds(3480)));
    }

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
    fn missing_corrupt_and_legacy_deadlines_recover_across_service_restarts() {
        let (path, manual) = paths("legacy");
        let tick = |elapsed| {
            let mut policy = DisplayPolicy::new(path.clone(), Some(120));
            let mut control = NullDisplayPowerControl::new();
            let now = OffsetDateTime::UNIX_EPOCH + time::Duration::seconds(elapsed);
            policy
                .reconcile(&manual, false, now, DisplayEvent::Tick, &mut control)
                .unwrap()
        };
        assert!(!tick(0).visible);
        assert!(!tick(300).powered);
        std::fs::write(&path, "not-a-timestamp").unwrap();
        assert!(tick(310).powered);
        assert!(!tick(610).powered);
        std::fs::write(&path, "1970-01-01T00:12:00Z").unwrap();
        assert!(tick(619).visible);
        assert!(tick(719).visible);
        assert!(!tick(720).visible);
        assert!(!tick(1020).powered);
    }
}
