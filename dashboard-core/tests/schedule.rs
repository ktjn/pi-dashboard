use dashboard_core::board_config::{DayType, DisplayWindow};
use dashboard_core::schedule::{
    DisplayPowerControl, DisplayState, OverridePower, OverrideState, ScheduleError,
    active_override_power, is_within_display_window, next_window_boundary, reconcile,
    resolved_power,
};
use time::macros::{datetime, time};

const STOCKHOLM_TZ: &str = "Europe/Stockholm";

fn weekday_windows() -> Vec<DisplayWindow> {
    vec![
        DisplayWindow {
            day_type: DayType::Weekday,
            start: time!(06:00),
            end: time!(09:00),
        },
        DisplayWindow {
            day_type: DayType::Weekday,
            start: time!(16:00),
            end: time!(22:30),
        },
        DisplayWindow {
            day_type: DayType::Weekend,
            start: time!(08:00),
            end: time!(23:00),
        },
    ]
}

#[test]
fn a_weekday_moment_inside_the_morning_window_is_within_display_hours() {
    // 2026-11-24 is a Tuesday.
    let now_utc = datetime!(2026-11-24 05:30:00 UTC);
    let within = is_within_display_window(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("computation must succeed");
    assert!(within);
}

#[test]
fn a_weekday_moment_between_the_two_windows_is_outside_display_hours() {
    // 2026-11-24 is a Tuesday; Stockholm is UTC+1 in November, so 10:00
    // local is 09:00 UTC, which sits between the 06:00-09:00 and
    // 16:00-22:30 weekday windows.
    let now_utc = datetime!(2026-11-24 09:00:00 UTC);
    let within = is_within_display_window(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("computation must succeed");
    assert!(!within);
}

#[test]
fn a_weekday_moment_in_the_evening_window_is_within_display_hours() {
    let now_utc = datetime!(2026-11-24 20:00:00 UTC);
    let within = is_within_display_window(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("computation must succeed");
    assert!(within);
}

#[test]
fn the_window_end_boundary_is_exclusive() {
    // 09:00 local on a weekday is exactly the configured end of the first
    // window: the display must already be dark at the boundary itself.
    let now_utc = datetime!(2026-11-24 08:00:00 UTC);
    let within = is_within_display_window(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("computation must succeed");
    assert!(!within);
}

#[test]
fn the_window_start_boundary_is_inclusive() {
    let now_utc = datetime!(2026-11-24 05:00:00 UTC);
    let within = is_within_display_window(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("computation must succeed");
    assert!(within);
}

#[test]
fn a_weekend_moment_uses_the_weekend_window_not_the_weekday_windows() {
    // 2026-11-28 is a Saturday. 07:00 local falls inside the weekend
    // 08:00-23:00 window's neighbourhood but before it starts, and would
    // be inside a weekday morning window if the day-type split were
    // ignored.
    let before_weekend_window = datetime!(2026-11-28 06:30:00 UTC);
    let within = is_within_display_window(&weekday_windows(), STOCKHOLM_TZ, before_weekend_window)
        .expect("computation must succeed");
    assert!(!within);

    let inside_weekend_window = datetime!(2026-11-28 10:00:00 UTC);
    let within = is_within_display_window(&weekday_windows(), STOCKHOLM_TZ, inside_weekend_window)
        .expect("computation must succeed");
    assert!(within);
}

#[test]
fn a_moment_outside_every_configured_window_is_not_within_display_hours() {
    // 2026-11-24 02:00 local, well before any weekday window.
    let now_utc = datetime!(2026-11-24 01:00:00 UTC);
    let within = is_within_display_window(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("computation must succeed");
    assert!(!within);
}

#[test]
fn rejects_an_unrecognized_time_zone_without_panicking() {
    let now_utc = datetime!(2026-11-24 05:30:00 UTC);
    let error = is_within_display_window(&weekday_windows(), "Not/AZone", now_utc).unwrap_err();
    assert!(matches!(error, ScheduleError::UnknownTimeZone(_)));
}

// --- DST correctness ---
//
// 2026-03-29 is Europe/Stockholm's real spring-forward date (offset UTC+1
// -> UTC+2) and 2026-10-25 is its real fall-back date (offset UTC+2 ->
// UTC+1); both are Sundays (weekend). These tests check instants several
// hours after each transition (not the transition instant itself) to
// confirm the correct post-transition UTC offset is in effect and applied
// when evaluating the weekend window's boundary. A fixed UTC-offset
// computation (rather than deriving local civil time from the IANA tz
// database for the correct instant) would misjudge the window boundary by
// a full hour on either of these dates, in opposite directions.

#[test]
fn spring_forward_transition_day_just_before_the_weekend_window_start_is_outside() {
    // 07:59:59 local on 2026-03-29 is, post-transition (UTC+2), 05:59:59 UTC.
    let now_utc = datetime!(2026-03-29 05:59:59 UTC);
    let within = is_within_display_window(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("computation must succeed across a spring-forward transition");
    assert!(!within);
}

#[test]
fn spring_forward_transition_day_at_the_weekend_window_start_is_inside() {
    // 08:00:00 local on 2026-03-29 (post-transition, UTC+2) -> 06:00:00 UTC.
    let now_utc = datetime!(2026-03-29 06:00:00 UTC);
    let within = is_within_display_window(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("computation must succeed across a spring-forward transition");
    assert!(within);
}

#[test]
fn fall_back_transition_day_just_before_the_weekend_window_start_is_outside() {
    // 2026-10-25 is Europe/Stockholm's fall-back date (Sunday, weekend;
    // local clocks move 03:00 -> 02:00, offset UTC+2 -> UTC+1).
    // 07:59:59 local, post-transition (UTC+1) -> 06:59:59 UTC.
    let now_utc = datetime!(2026-10-25 06:59:59 UTC);
    let within = is_within_display_window(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("computation must succeed across a fall-back transition");
    assert!(!within);
}

#[test]
fn fall_back_transition_day_at_the_weekend_window_start_is_inside() {
    // 08:00:00 local, post-transition (UTC+1) -> 07:00:00 UTC.
    let now_utc = datetime!(2026-10-25 07:00:00 UTC);
    let within = is_within_display_window(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("computation must succeed across a fall-back transition");
    assert!(within);
}

// --- The state machine ---

#[test]
fn normal_when_schedule_says_awake_and_nothing_else_is_active() {
    assert_eq!(reconcile(true, None), DisplayState::Normal);
}

#[test]
fn scheduled_standby_when_schedule_says_asleep_and_nothing_else_is_active() {
    assert_eq!(reconcile(false, None), DisplayState::ScheduledStandby);
}

#[test]
fn manual_override_wins_over_an_awake_schedule() {
    assert_eq!(
        reconcile(true, Some(OverridePower::Off)),
        DisplayState::ManualOverride(OverridePower::Off)
    );
}

#[test]
fn manual_override_wins_over_scheduled_standby() {
    assert_eq!(
        reconcile(false, Some(OverridePower::On)),
        DisplayState::ManualOverride(OverridePower::On)
    );
}

#[test]
fn reconcile_is_deterministic_given_fixed_inputs() {
    // Demonstrates the "atomic read" shape: reconcile takes its override
    // input as a single already-read value rather than re-reading any
    // mutable source mid-computation, so calling it repeatedly with the
    // same arguments always yields the same decision - there is nothing
    // inside reconcile that could observe a torn/partial update.
    let first = reconcile(false, Some(OverridePower::On));
    let second = reconcile(false, Some(OverridePower::On));
    let third = reconcile(false, Some(OverridePower::On));
    assert_eq!(first, second);
    assert_eq!(second, third);
}

#[test]
fn resolved_power_is_off_for_scheduled_standby() {
    assert!(!resolved_power(DisplayState::ScheduledStandby));
}

#[test]
fn resolved_power_follows_the_override_direction_during_manual_override() {
    assert!(resolved_power(DisplayState::ManualOverride(
        OverridePower::On
    )));
    assert!(!resolved_power(DisplayState::ManualOverride(
        OverridePower::Off
    )));
}

// --- Backlight-control seam ---

struct RecordingDisplayPowerControl {
    calls: Vec<bool>,
}

impl DisplayPowerControl for RecordingDisplayPowerControl {
    fn set_power(&mut self, on: bool) -> Result<(), dashboard_core::schedule::DisplayPowerError> {
        self.calls.push(on);
        Ok(())
    }
}

#[test]
fn display_power_control_trait_is_object_safe_and_callable() {
    let mut control = RecordingDisplayPowerControl { calls: Vec::new() };
    control.set_power(true).expect("set_power must succeed");
    control.set_power(false).expect("set_power must succeed");
    assert_eq!(control.calls, vec![true, false]);
}

#[test]
fn null_display_power_control_records_every_call_without_touching_hardware() {
    use dashboard_core::schedule::NullDisplayPowerControl;

    let mut control = NullDisplayPowerControl::new();
    control.set_power(true).expect("set_power must succeed");
    control.set_power(true).expect("set_power must succeed");
    control.set_power(false).expect("set_power must succeed");

    assert_eq!(control.calls(), &[true, true, false]);
}

#[test]
fn logging_display_power_control_is_zero_sized_and_accepts_power_calls() {
    use dashboard_core::schedule::LoggingDisplayPowerControl;

    assert_eq!(std::mem::size_of::<LoggingDisplayPowerControl>(), 0);
    let mut control = LoggingDisplayPowerControl::new();
    control.set_power(true).expect("set_power must succeed");
    control.set_power(false).expect("set_power must succeed");
}

// --- next_window_boundary ---

#[test]
fn next_boundary_from_before_the_morning_window_is_its_start() {
    // 2026-11-24 is a Tuesday. 05:00 local (04:00 UTC, Stockholm is UTC+1 in
    // November) is before the 06:00-09:00 weekday window; the next
    // boundary is that window's start, 06:00 local = 05:00 UTC.
    let now_utc = datetime!(2026-11-24 04:00:00 UTC);
    let boundary = next_window_boundary(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("a boundary must exist");
    assert_eq!(boundary, datetime!(2026-11-24 05:00:00 UTC));
}

#[test]
fn next_boundary_from_inside_the_morning_window_is_its_end() {
    // 07:00 local (06:00 UTC) is inside 06:00-09:00; the next boundary is
    // that window's end, 09:00 local = 08:00 UTC.
    let now_utc = datetime!(2026-11-24 06:00:00 UTC);
    let boundary = next_window_boundary(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("a boundary must exist");
    assert_eq!(boundary, datetime!(2026-11-24 08:00:00 UTC));
}

#[test]
fn next_boundary_is_strictly_after_now_even_exactly_at_a_boundary() {
    // now_utc lands exactly on the window's start instant (06:00 local).
    // The next boundary must be the *following* one (the window's end),
    // not the instant we are already at.
    let now_utc = datetime!(2026-11-24 05:00:00 UTC);
    let boundary = next_window_boundary(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("a boundary must exist");
    assert_eq!(boundary, datetime!(2026-11-24 08:00:00 UTC));
}

#[test]
fn next_boundary_crosses_from_a_weekday_into_the_weekend_day_type() {
    // 2026-11-27 is a Friday; 23:00 local (22:00 UTC) is after the last
    // weekday window (16:00-22:30) ends. The next boundary is the
    // following day's (Saturday, weekend day-type) window start:
    // 08:00 local 2026-11-28 = 07:00 UTC.
    let now_utc = datetime!(2026-11-27 22:00:00 UTC);
    let boundary = next_window_boundary(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("a boundary must exist");
    assert_eq!(boundary, datetime!(2026-11-28 07:00:00 UTC));
}

#[test]
fn next_boundary_is_dst_correct_across_the_spring_forward_transition() {
    // 2026-03-28 is a Saturday (weekend window 08:00-23:00); 23:30 local
    // is pre-transition UTC+1, so 22:30 UTC. The next boundary is Sunday
    // 2026-03-29's weekend-window start, 08:00 local - but by then
    // Stockholm's spring-forward transition (01:00 UTC) has already
    // happened, so the correct offset is UTC+2: 06:00 UTC, not 07:00 UTC.
    let now_utc = datetime!(2026-03-28 22:30:00 UTC);
    let boundary = next_window_boundary(&weekday_windows(), STOCKHOLM_TZ, now_utc)
        .expect("a boundary must succeed across a spring-forward transition");
    assert_eq!(boundary, datetime!(2026-03-29 06:00:00 UTC));
}

#[test]
fn next_boundary_finds_the_second_fall_back_occurrence_of_a_boundary() {
    // 2026-10-25 is Europe/Stockholm's fall-back date: civil 02:00-02:59
    // happens twice (03:00 CEST -> 02:00 CET at UTC 01:00). A window ending
    // at 02:30 crosses that boundary once per occurrence: first at
    // 2026-10-25 00:30 UTC (CEST), then again at 01:30 UTC (CET) after the
    // clock folds back. `now` sits between the fold (01:00 UTC, which
    // re-enters the window since 02:00 < 02:30) and the second occurrence,
    // so the correct next boundary is that second occurrence, not a whole
    // week later because the (Compatible-disambiguated) first occurrence
    // had already passed.
    let windows = vec![DisplayWindow {
        day_type: DayType::Weekend,
        start: time!(01:00),
        end: time!(02:30),
    }];
    let now_utc = datetime!(2026-10-25 01:15:00 UTC);
    let boundary = next_window_boundary(&windows, STOCKHOLM_TZ, now_utc)
        .expect("a boundary must be found within the search horizon");
    assert_eq!(boundary, datetime!(2026-10-25 01:30:00 UTC));
}

#[test]
fn next_boundary_uses_the_real_gap_transition_not_a_shifted_civil_time() {
    // 2026-03-29 is Europe/Stockholm's spring-forward date: civil clocks
    // jump 02:00 CET -> 03:00 CEST at 2026-03-29 01:00 UTC, so civil
    // 02:00-02:59 never happens. A window ending at 02:30 (inside the gap)
    // actually closes exactly at that gap transition (01:00 UTC), because
    // the civil clock jumps straight past 02:30 to 03:00. The default
    // (Compatible) disambiguation of civil 02:30 instead lands on
    // 01:30 UTC -- 30 minutes late.
    let windows = vec![DisplayWindow {
        day_type: DayType::Weekend,
        start: time!(01:30),
        end: time!(02:30),
    }];
    let now_utc = datetime!(2026-03-29 00:45:00 UTC);
    let boundary = next_window_boundary(&windows, STOCKHOLM_TZ, now_utc)
        .expect("a boundary must be found within the search horizon");
    assert_eq!(boundary, datetime!(2026-03-29 01:00:00 UTC));
}

#[test]
fn next_boundary_skips_the_shared_edge_of_adjacent_windows() {
    // Two adjacent weekday windows share the 09:00 edge; membership is
    // unbroken across it, so it must not be reported as a boundary. The
    // real next boundary is the second window's end, 12:00.
    let windows = vec![
        DisplayWindow {
            day_type: DayType::Weekday,
            start: time!(06:00),
            end: time!(09:00),
        },
        DisplayWindow {
            day_type: DayType::Weekday,
            start: time!(09:00),
            end: time!(12:00),
        },
    ];
    // 2026-11-24 is a Tuesday; Stockholm is UTC+1 in November.
    let now_utc = datetime!(2026-11-24 06:00:00 UTC);
    let boundary = next_window_boundary(&windows, STOCKHOLM_TZ, now_utc)
        .expect("a boundary must be found within the search horizon");
    assert_eq!(boundary, datetime!(2026-11-24 11:00:00 UTC));
}

#[test]
fn next_boundary_rejects_an_unrecognized_time_zone_without_panicking() {
    let now_utc = datetime!(2026-11-24 05:30:00 UTC);
    let error = next_window_boundary(&weekday_windows(), "Not/AZone", now_utc).unwrap_err();
    assert!(matches!(error, ScheduleError::UnknownTimeZone(_)));
}

#[test]
fn next_boundary_errors_without_panicking_when_no_windows_are_configured() {
    let now_utc = datetime!(2026-11-24 05:30:00 UTC);
    let error = next_window_boundary(&[], STOCKHOLM_TZ, now_utc).unwrap_err();
    assert!(matches!(error, ScheduleError::NoUpcomingBoundary));
}

// --- active_override_power / override expiry ---

#[test]
fn an_override_before_its_expiry_is_active() {
    let state = OverrideState {
        power: OverridePower::Off,
        expires_at: datetime!(2026-11-24 08:00:00 UTC),
    };
    let now_utc = datetime!(2026-11-24 06:00:00 UTC);
    assert_eq!(
        active_override_power(Some(state), now_utc),
        Some(OverridePower::Off)
    );
}

#[test]
fn an_override_exactly_at_its_expiry_is_no_longer_active() {
    let state = OverrideState {
        power: OverridePower::Off,
        expires_at: datetime!(2026-11-24 08:00:00 UTC),
    };
    let now_utc = datetime!(2026-11-24 08:00:00 UTC);
    assert_eq!(active_override_power(Some(state), now_utc), None);
}

#[test]
fn an_override_past_its_expiry_is_no_longer_active() {
    let state = OverrideState {
        power: OverridePower::On,
        expires_at: datetime!(2026-11-24 08:00:00 UTC),
    };
    let now_utc = datetime!(2026-11-24 09:00:00 UTC);
    assert_eq!(active_override_power(Some(state), now_utc), None);
}

#[test]
fn no_override_state_resolves_to_no_active_override() {
    let now_utc = datetime!(2026-11-24 06:00:00 UTC);
    assert_eq!(active_override_power(None, now_utc), None);
}

#[test]
fn resolved_power_is_on_for_normal() {
    assert!(resolved_power(DisplayState::Normal));
}
