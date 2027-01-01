use dashboard_core::touch::{
    DisplayContext, REFETCH_RATE_LIMIT_SECONDS, TouchConfig, TouchEffect, TouchMode, TouchState,
    TouchTarget, apply_tap, apply_touch, clear_wake, revert_idle,
};
use time::Duration;
use time::macros::datetime;

const ENABLED: TouchConfig = TouchConfig {
    enabled: true,
    wake_seconds: 120,
    idle_timeout_seconds: 45,
};

const DISABLED: TouchConfig = TouchConfig {
    enabled: false,
    ..ENABLED
};

#[test]
fn a_tap_while_blanked_wakes_the_display_and_requests_a_departures_refresh() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (state, effects) = apply_touch(
        &TouchState::new(),
        DisplayContext::Blanked,
        TouchTarget::Header,
        now,
        &ENABLED,
    );

    assert_eq!(state.mode, TouchMode::Wake);
    assert_eq!(state.wake_until, Some(now + Duration::seconds(120)));
    assert_eq!(
        effects,
        vec![
            TouchEffect::WakeDisplay,
            TouchEffect::RefreshDeparturesRequested
        ]
    );
}

#[test]
fn a_second_tap_during_an_active_wake_window_restarts_inactivity() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (woken, _) = apply_touch(
        &TouchState::new(),
        DisplayContext::Blanked,
        TouchTarget::Header,
        now,
        &ENABLED,
    );

    let later = now + Duration::seconds(60);
    let (state, effects) = apply_touch(
        &woken,
        DisplayContext::Dashboard,
        TouchTarget::Header,
        later,
        &ENABLED,
    );

    assert_eq!(state.wake_until, Some(later + Duration::seconds(120)));
    assert_eq!(state.last_input_at, Some(now));
    assert!(effects.is_empty());
}

#[test]
fn a_new_blank_consumes_a_wake_tap_even_if_the_previous_wake_is_cached() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let stale = TouchState {
        mode: TouchMode::Wake,
        wake_until: Some(now + Duration::seconds(60)),
        football_index: Some(1),
        ..TouchState::new()
    };
    let (fresh, effects) = apply_touch(
        &stale,
        DisplayContext::Blanked,
        TouchTarget::FootballPanel {
            panel_count: 3,
            current_index: 1,
        },
        now,
        &ENABLED,
    );
    assert_eq!(fresh.football_index, None);
    assert_eq!(fresh.wake_until, Some(now + Duration::seconds(120)));
    assert_eq!(
        effects,
        vec![
            TouchEffect::WakeDisplay,
            TouchEffect::RefreshDeparturesRequested
        ]
    );
}

#[test]
fn taps_without_a_target_and_quick_idea_taps_restart_display_inactivity() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (mut state, _) = apply_touch(
        &TouchState::new(),
        DisplayContext::Blanked,
        TouchTarget::Header,
        now,
        &ENABLED,
    );
    for (i, target) in [None, idea_row("Bio"), None, None].into_iter().enumerate() {
        let at = now + Duration::milliseconds(100 * (i as i64 + 1));
        let (next, effects) = apply_tap(&state, target, (10.0, 10.0), at, &ENABLED);
        assert_eq!(next.wake_until, Some(at + Duration::seconds(120)));
        if i == 3 {
            assert_eq!(
                effects,
                vec![TouchEffect::ReplaceIdea {
                    title: "Bio".into()
                }]
            );
        } else {
            assert!(effects.is_empty());
        }
        state = next;
    }
}

#[test]
fn a_tap_during_an_active_display_window_with_the_screen_already_on_has_no_wake_effect() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (state, effects) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::Header,
        now,
        &ENABLED,
    );

    assert_eq!(state, TouchState::new());
    assert!(effects.is_empty());
}

#[test]
fn the_wake_window_reverts_to_default_once_the_configured_duration_elapses() {
    let woke_at = datetime!(2026-11-26 20:00:00 UTC);
    let (woken, _) = apply_touch(
        &TouchState::new(),
        DisplayContext::Blanked,
        TouchTarget::Header,
        woke_at,
        &ENABLED,
    );

    let expired = revert_idle(&woken, woke_at + Duration::seconds(120), &ENABLED);
    assert_eq!(expired.mode, TouchMode::Default);
    assert_eq!(expired.wake_until, None);
}

#[test]
fn a_tap_on_the_bottom_panel_shows_the_next_one() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (state, effects) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::FootballPanel {
            panel_count: 3,
            current_index: 0,
        },
        now,
        &ENABLED,
    );

    assert_eq!(state.football_index, Some(1));
    assert_eq!(state.last_input_at, Some(now));
    assert!(effects.is_empty());
}

#[test]
fn tapping_the_bottom_panel_advances_from_the_displayed_index() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (state, effects) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::FootballPanel {
            panel_count: 3,
            current_index: 1,
        },
        now,
        &ENABLED,
    );

    assert_eq!(state.football_index, Some(2));
    assert!(effects.is_empty());

    let (wrapped, _) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::FootballPanel {
            panel_count: 2,
            current_index: 1,
        },
        now,
        &ENABLED,
    );
    assert_eq!(wrapped.football_index, Some(0));
}

#[test]
fn a_tap_on_the_last_bottom_panel_wraps_back_to_the_first() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let on_last = TouchState {
        football_index: Some(2),
        ..TouchState::new()
    };
    let (state, _) = apply_touch(
        &on_last,
        DisplayContext::Dashboard,
        TouchTarget::FootballPanel {
            panel_count: 3,
            current_index: 0,
        },
        now,
        &ENABLED,
    );

    assert_eq!(state.football_index, Some(0));
}

#[test]
fn the_default_bottom_panel_returns_once_the_idle_timeout_elapses_with_no_further_input() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (tapped, _) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::FootballPanel {
            panel_count: 3,
            current_index: 0,
        },
        now,
        &ENABLED,
    );

    let reverted = revert_idle(&tapped, now + Duration::seconds(45), &ENABLED);
    assert_eq!(reverted.football_index, None);
    assert_eq!(
        reverted.last_input_at, None,
        "a timestamp with nothing left to describe shouldn't linger"
    );
}

#[test]
fn a_wake_tap_discards_whatever_panel_state_was_showing_before_the_screen_blanked() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (mid_interaction, _) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::FootballPanel {
            panel_count: 3,
            current_index: 0,
        },
        now,
        &ENABLED,
    );
    let (mid_interaction, _) = apply_touch(
        &mid_interaction,
        DisplayContext::Dashboard,
        TouchTarget::DepartureRow {
            departure_id: "9324-stockholm-metro".to_string(),
        },
        now,
        &ENABLED,
    );
    assert!(mid_interaction.football_index.is_some());
    assert!(mid_interaction.expanded_departure.is_some());

    let (woken, _) = apply_touch(
        &mid_interaction,
        DisplayContext::Blanked,
        TouchTarget::Header,
        now + Duration::seconds(5),
        &ENABLED,
    );
    assert_eq!(woken.football_index, None);
    assert_eq!(woken.expanded_departure, None);
}

#[test]
fn tapping_a_departure_row_expands_it() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (state, effects) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::DepartureRow {
            departure_id: "9324-stockholm-metro".to_string(),
        },
        now,
        &ENABLED,
    );

    assert_eq!(
        state.expanded_departure,
        Some("9324-stockholm-metro".to_string())
    );
    assert!(effects.is_empty());
}

#[test]
fn tapping_the_same_expanded_departure_row_again_collapses_it() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let expanded = TouchState {
        expanded_departure: Some("9324-stockholm-metro".to_string()),
        ..TouchState::new()
    };

    let (state, _) = apply_touch(
        &expanded,
        DisplayContext::Dashboard,
        TouchTarget::DepartureRow {
            departure_id: "9324-stockholm-metro".to_string(),
        },
        now,
        &ENABLED,
    );

    assert_eq!(state.expanded_departure, None);
}

#[test]
fn an_expanded_departure_row_collapses_once_the_idle_timeout_elapses() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let expanded = TouchState {
        expanded_departure: Some("9324-stockholm-metro".to_string()),
        last_input_at: Some(now),
        ..TouchState::new()
    };

    let collapsed = revert_idle(&expanded, now + Duration::seconds(45), &ENABLED);
    assert_eq!(collapsed.expanded_departure, None);
}

#[test]
fn tapping_the_header_has_no_effect() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (state, effects) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::Header,
        now,
        &ENABLED,
    );

    assert_eq!(state, TouchState::new());
    assert!(effects.is_empty());
}

#[test]
fn tapping_a_stale_panel_requests_a_refetch_for_that_provider() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (state, effects) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::StalePanel {
            provider: "weather".to_string(),
        },
        now,
        &ENABLED,
    );

    assert_eq!(
        effects,
        vec![TouchEffect::RequestPanelRefetch {
            provider: "weather".to_string()
        }]
    );
    assert_eq!(state.last_input_at, Some(now));
}

#[test]
fn a_disabled_touch_config_leaves_state_and_effects_untouched() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (state, effects) = apply_touch(
        &TouchState::new(),
        DisplayContext::Blanked,
        TouchTarget::Header,
        now,
        &DISABLED,
    );

    assert_eq!(state, TouchState::new());
    assert!(effects.is_empty());
}

#[test]
fn tapping_the_same_stale_panel_within_the_rate_limit_emits_no_refetch() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (first_state, first_effects) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::StalePanel {
            provider: "weather".to_string(),
        },
        now,
        &ENABLED,
    );
    assert_eq!(
        first_effects,
        vec![TouchEffect::RequestPanelRefetch {
            provider: "weather".to_string()
        }]
    );

    let within_limit = now + Duration::seconds(i64::from(REFETCH_RATE_LIMIT_SECONDS) - 1);
    let (second_state, second_effects) = apply_touch(
        &first_state,
        DisplayContext::Dashboard,
        TouchTarget::StalePanel {
            provider: "weather".to_string(),
        },
        within_limit,
        &ENABLED,
    );
    assert!(second_effects.is_empty());
    assert_eq!(second_state.last_refetch_at.get("weather"), Some(&now));
}

#[test]
fn tapping_a_different_stale_panel_is_not_blocked_by_another_providers_rate_limit() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (after_weather, _) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::StalePanel {
            provider: "weather".to_string(),
        },
        now,
        &ENABLED,
    );

    let later = now + Duration::seconds(5);
    let (after_departures, effects) = apply_touch(
        &after_weather,
        DisplayContext::Dashboard,
        TouchTarget::StalePanel {
            provider: "departures".to_string(),
        },
        later,
        &ENABLED,
    );
    assert_eq!(
        effects,
        vec![TouchEffect::RequestPanelRefetch {
            provider: "departures".to_string()
        }]
    );
    assert_eq!(after_departures.last_refetch_at.get("weather"), Some(&now));
    assert_eq!(
        after_departures.last_refetch_at.get("departures"),
        Some(&later)
    );
}

#[test]
fn tapping_a_stale_panel_again_after_the_rate_limit_elapses_requests_refetch() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (first_state, _) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::StalePanel {
            provider: "weather".to_string(),
        },
        now,
        &ENABLED,
    );

    let after_limit = now + Duration::seconds(i64::from(REFETCH_RATE_LIMIT_SECONDS));
    let (second_state, effects) = apply_touch(
        &first_state,
        DisplayContext::Dashboard,
        TouchTarget::StalePanel {
            provider: "weather".to_string(),
        },
        after_limit,
        &ENABLED,
    );
    assert_eq!(
        effects,
        vec![TouchEffect::RequestPanelRefetch {
            provider: "weather".to_string()
        }]
    );
    assert_eq!(
        second_state.last_refetch_at.get("weather"),
        Some(&after_limit)
    );
}

#[test]
fn revert_idle_preserves_active_refetch_rate_limit_and_prunes_expired_entries() {
    let short_idle = TouchConfig {
        idle_timeout_seconds: 10,
        ..ENABLED
    };
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (state, _) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::StalePanel {
            provider: "weather".to_string(),
        },
        now,
        &short_idle,
    );

    let after_idle_before_rate_limit = now + Duration::seconds(15);
    let still_limited = revert_idle(&state, after_idle_before_rate_limit, &short_idle);
    assert_eq!(still_limited.last_refetch_at.get("weather"), Some(&now));

    let after_rate_limit = now + Duration::seconds(i64::from(REFETCH_RATE_LIMIT_SECONDS));
    let pruned = revert_idle(&still_limited, after_rate_limit, &short_idle);
    assert!(pruned.last_refetch_at.is_empty());
}

#[test]
fn clear_wake_ends_an_active_wake_window_but_leaves_other_state_untouched() {
    let now = datetime!(2026-11-26 20:00:00 UTC);
    let (woken, _) = apply_touch(
        &TouchState::new(),
        DisplayContext::Blanked,
        TouchTarget::Header,
        now,
        &ENABLED,
    );
    let mut woken = woken;
    woken.football_index = Some(2);
    woken.expanded_departure = Some("9324:10:Kungsträdgården".to_string());
    woken.last_refetch_at.insert("weather".to_string(), now);
    assert_eq!(woken.mode, TouchMode::Wake);
    assert!(woken.wake_until.is_some());

    let cleared = clear_wake(&woken);
    assert_eq!(cleared.mode, TouchMode::Default);
    assert_eq!(cleared.wake_until, None);
    assert_eq!(cleared.football_index, woken.football_index);
    assert_eq!(cleared.expanded_departure, woken.expanded_departure);
    assert_eq!(cleared.last_input_at, woken.last_input_at);
    assert_eq!(cleared.last_refetch_at, woken.last_refetch_at);
}

#[test]
fn clear_wake_is_a_no_op_outside_an_active_wake_window() {
    // mode is already Default (not Wake), but every other field is
    // populated: if clear_wake ever stopped checking `mode` and just
    // force-reset the whole state, this would catch it.
    let mut default_state = TouchState::new();
    default_state.football_index = Some(1);
    default_state.expanded_departure = Some("9325:40:Stockholm Central".to_string());
    default_state.last_input_at = Some(datetime!(2026-11-26 20:00:00 UTC));
    default_state.last_refetch_at.insert(
        "standings:serie-a".to_string(),
        datetime!(2026-11-26 20:00:00 UTC),
    );
    assert_eq!(clear_wake(&default_state), default_state);
}

#[test]
fn a_tap_on_an_idea_shows_its_details_and_keeps_the_ideas_panel_selected() {
    let now = datetime!(2026-12-20 18:00:00 UTC);
    let (state, effects) = apply_touch(
        &TouchState::new(),
        DisplayContext::Dashboard,
        TouchTarget::IdeaRow {
            title: "Bio".to_string(),
            panel_count: 3,
            current_index: 2,
        },
        now,
        &ENABLED,
    );
    assert!(effects.is_empty());
    assert_eq!(state.expanded_idea.as_deref(), Some("Bio"));
    assert_eq!(state.football_index, Some(2));

    let (other, _) = apply_touch(
        &state,
        DisplayContext::Dashboard,
        TouchTarget::IdeaRow {
            title: "Pulka".to_string(),
            panel_count: 3,
            current_index: 2,
        },
        now,
        &ENABLED,
    );
    assert_eq!(other.expanded_idea.as_deref(), Some("Pulka"));

    let (collapsed, _) = apply_touch(
        &other,
        DisplayContext::Dashboard,
        TouchTarget::IdeaRow {
            title: "Pulka".to_string(),
            panel_count: 3,
            current_index: 2,
        },
        now,
        &ENABLED,
    );
    assert_eq!(collapsed.expanded_idea, None);
}

#[test]
fn expanded_idea_details_close_after_the_idle_timeout_and_on_a_wake() {
    let now = datetime!(2026-12-20 18:00:00 UTC);
    let expanded = TouchState {
        expanded_idea: Some("Bio".to_string()),
        football_index: Some(2),
        last_input_at: Some(now),
        ..TouchState::new()
    };
    let reverted = revert_idle(&expanded, now + Duration::seconds(45), &ENABLED);
    assert_eq!(reverted.expanded_idea, None);
    assert_eq!(reverted.football_index, None);

    let (woken, _) = apply_touch(
        &expanded,
        DisplayContext::Blanked,
        TouchTarget::Header,
        now,
        &ENABLED,
    );
    assert_eq!(woken.expanded_idea, None);
}

fn idea_row(title: &str) -> Option<TouchTarget> {
    Some(TouchTarget::IdeaRow {
        title: title.to_string(),
        panel_count: 3,
        current_index: 2,
    })
}

#[test]
fn quick_taps_on_two_different_ideas_are_separate_taps() {
    let now = datetime!(2026-12-26 12:00:00 UTC);
    let mut state = TouchState::new();
    for (step, (title, y)) in [("Bio", 100.0), ("Pulka", 220.0), ("Bio", 100.0)]
        .into_iter()
        .enumerate()
    {
        let at = now + Duration::milliseconds(200 * step as i64);
        let (next, effects) = apply_tap(&state, idea_row(title), (600.0, y), at, &ENABLED);
        assert!(effects.is_empty());
        assert_eq!(next.expanded_idea.as_deref(), Some(title));
        state = next;
    }
}

#[test]
fn input_is_awaited_only_briefly_after_a_tap_on_an_idea() {
    let now = datetime!(2026-12-26 12:00:00 UTC);
    let (state, _) = apply_tap(
        &TouchState::new(),
        idea_row("Bio"),
        (600.0, 100.0),
        now,
        &ENABLED,
    );
    assert!(state.awaits_multi_tap(now + Duration::milliseconds(500)));
    assert!(!state.awaits_multi_tap(now + Duration::milliseconds(501)));

    let (other, _) = apply_tap(
        &state,
        Some(TouchTarget::Header),
        (600.0, 900.0),
        now,
        &ENABLED,
    );
    assert!(!other.awaits_multi_tap(now));
}

#[test]
fn a_tap_that_hits_nothing_or_with_touch_disabled_changes_nothing() {
    let now = datetime!(2026-12-26 12:00:00 UTC);
    let state = TouchState::new();
    let position = (600.0, 100.0);
    assert_eq!(
        apply_tap(&state, None, position, now, &ENABLED),
        (state.clone(), vec![])
    );
    assert_eq!(
        apply_tap(&state, idea_row("Bio"), position, now, &DISABLED),
        (state.clone(), vec![])
    );
}
