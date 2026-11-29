use dashboard_core::board_config::{MatchType, ScreensaverRule, Station, TransitMode};
use dashboard_core::clock::local_clock;
use dashboard_core::daylight::daylight_window;
use dashboard_core::departures::{
    DEPARTURES_STALE_AFTER, DeparturesBoard, DeparturesPanelState, DeparturesSource,
    DeviationsSource, FixtureDeparturesSource, FixtureDeviationsSource, RawDeparture, RawDeviation,
};
use dashboard_core::render::{
    StandingsRenderContext, StationHeaderMeta, StationLayoutInput, compute_dashboard_layout,
    hit_test, render_calendar_availability_note, render_clock_weather_header,
    render_daylight_strip_at, render_departures_panel_3d, render_screensaver_view_rich,
    render_standings_panel_3d, update_diorama_orbit, weather_precip_probability,
};
use dashboard_core::scene3d::{
    DioramaOrbitController, PanelFlipTransition, PanelSurfaceCache, SplitFlapBoard,
    compute_solar_scene, render_dashboard_sky_backdrop_3d,
};
use dashboard_core::schedule::{DisplayState, reconcile};
use dashboard_core::screensaver::{
    CalendarEvent, CalendarPollState, FixtureCalendarSource, poll_calendar,
};
use dashboard_core::shaders3d::ShaderBank;
use dashboard_core::standings::{
    FixtureStandingsSource, STANDINGS_STALE_AFTER, StandingsBoard, StandingsPanelState,
    StandingsRotation, StandingsRow, StandingsSource,
};
use dashboard_core::theme::{Theme, load_fonts, palette};
use dashboard_core::touch::{
    DisplayContext, TouchConfig, TouchEffect, TouchMode, TouchState, TouchTarget, apply_touch,
    revert_idle,
};
use dashboard_core::weather::{
    FixtureWeatherSource, WEATHER_STALE_AFTER, WeatherPanelState, WeatherReading,
    WeatherSnapshotStore, WeatherSource,
};
use jiff::civil::Date;
use std::collections::HashMap;
use time::Duration;
use time::macros::datetime;

const STOCKHOLM_LAT: f64 = 59.3626;
const STOCKHOLM_LON: f64 = 17.9158;
const STOCKHOLM_TZ: &str = "Europe/Stockholm";

const DUVBO_SITE_ID: u32 = 9324;
const SUNDBYBERG_SITE_ID: u32 = 9325;

const ALLSVENSKAN_ID: &str = "allsvenskan";
const SERIE_A_ID: &str = "serie-a";
const STANDINGS_ROTATION_INTERVAL_SECONDS: u32 = 15;

const SCREENSAVER_CALENDAR_ID: &str = "primary";

const PLAYGROUND_CALENDAR_POLL_INTERVAL: Duration = Duration::seconds(15);
const PLAYGROUND_DEPARTURES_REFRESH_INTERVAL: Duration = Duration::seconds(30);
const PLAYGROUND_WEATHER_REFRESH_INTERVAL: Duration = Duration::minutes(10);
const PLAYGROUND_STANDINGS_REFRESH_INTERVAL: Duration = Duration::minutes(5);

const DEMO_SCREENSAVER_FROM: Duration = Duration::seconds(60);
const DEMO_SCREENSAVER_UNTIL: Duration = Duration::seconds(180);
const DEMO_STALE_FROM: Duration = Duration::seconds(200);
const DEMO_STALE_UNTIL: Duration = Duration::seconds(215);
const DEMO_UNAVAILABLE_FROM: Duration = Duration::seconds(225);
const DEMO_CYCLE_LENGTH: Duration = Duration::seconds(240);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DemoPhase {
    Unavailable,
    Fresh,
    Stale,
}

fn demo_phase(elapsed_since_start: Duration) -> DemoPhase {
    if elapsed_since_start >= DEMO_UNAVAILABLE_FROM {
        DemoPhase::Unavailable
    } else if elapsed_since_start >= DEMO_STALE_FROM && elapsed_since_start < DEMO_STALE_UNTIL {
        DemoPhase::Stale
    } else {
        DemoPhase::Fresh
    }
}

fn resolve_competition_index(
    ids: &[&str],
    active_id: &str,
    override_index: Option<usize>,
) -> usize {
    if ids.is_empty() {
        return 0;
    }
    match override_index {
        Some(index) => index % ids.len(),
        None => ids.iter().position(|&id| id == active_id).unwrap_or(0),
    }
}

fn playground_stations() -> [Station; 3] {
    [
        Station {
            site_id: DUVBO_SITE_ID,
            name: "Duvbo".to_string(),
            mode: TransitMode::Metro,
            walk_time_min: 10,
            direction: "stockholm".to_string(),
        },
        Station {
            site_id: SUNDBYBERG_SITE_ID,
            name: "Sundbyberg".to_string(),
            mode: TransitMode::Train,
            walk_time_min: 15,
            direction: "stockholm".to_string(),
        },
        Station {
            site_id: SUNDBYBERG_SITE_ID,
            name: "Sundbyberg".to_string(),
            mode: TransitMode::Tram,
            walk_time_min: 13,
            direction: "sickla".to_string(),
        },
    ]
}

fn fixture_duvbo_departures(now: time::OffsetDateTime) -> Vec<RawDeparture> {
    let inbound = [10, 14, 22, 30].into_iter().map(|offset_min| RawDeparture {
        destination: "Kungsträdgården".to_string(),
        direction: Some("Kungsträdgården".to_string()),
        transport_mode: TransitMode::Metro,
        line_designation: "10".to_string(),
        scheduled: now + Duration::minutes(offset_min),
        expected: Some(now + Duration::minutes(offset_min)),
    });
    let outbound = std::iter::once(RawDeparture {
        destination: "Hjulsta".to_string(),
        direction: Some("Hjulsta".to_string()),
        transport_mode: TransitMode::Metro,
        line_designation: "10".to_string(),
        scheduled: now + Duration::minutes(2),
        expected: Some(now + Duration::minutes(2)),
    });
    inbound.chain(outbound).collect()
}

fn fixture_duvbo_deviations(now: time::OffsetDateTime) -> Vec<RawDeviation> {
    vec![RawDeviation {
        deviation_case_id: 932401,
        header: "Signalfel vid Västra skogen — räkna med 5–10 min förseningar.".to_string(),
        importance_level: 5,
        publish_from: Some(now - Duration::minutes(15)),
        publish_upto: Some(now + Duration::hours(2)),
        affected_modes: vec![TransitMode::Metro],
    }]
}

fn fixture_sundbyberg_departures(now: time::OffsetDateTime) -> Vec<RawDeparture> {
    [
        ("40", "Stockholm Central", TransitMode::Train, 18),
        ("41", "Stockholm Central", TransitMode::Train, 24),
        ("40", "Nynäshamn", TransitMode::Train, 33),
        ("30", "Sickla", TransitMode::Tram, 15),
        ("30", "Sickla", TransitMode::Tram, 23),
        ("30", "Sickla", TransitMode::Tram, 31),
        ("30", "Solna station", TransitMode::Tram, 16),
    ]
    .into_iter()
    .map(|(line, destination, mode, offset_min)| RawDeparture {
        destination: destination.to_string(),
        direction: Some(destination.to_string()),
        transport_mode: mode,
        line_designation: line.to_string(),
        scheduled: now + Duration::minutes(offset_min),
        expected: Some(now + Duration::minutes(offset_min)),
    })
    .collect()
}

fn refresh_fixture_departures_for_site(
    board: &mut DeparturesBoard,
    site_id: u32,
    generation_time: time::OffsetDateTime,
    fetched_at: time::OffsetDateTime,
) -> bool {
    let departures = match site_id {
        DUVBO_SITE_ID => fixture_duvbo_departures(generation_time),
        SUNDBYBERG_SITE_ID => fixture_sundbyberg_departures(generation_time),
        _ => return false,
    };
    let mut departures_responses = HashMap::new();
    departures_responses.insert(site_id, Ok(departures));
    let mut deviations_responses = HashMap::new();
    if site_id == DUVBO_SITE_ID {
        deviations_responses.insert(site_id, Ok(fixture_duvbo_deviations(generation_time)));
    }
    let mut departures_source = FixtureDeparturesSource::new(departures_responses);
    let mut deviations_source = FixtureDeviationsSource::new(deviations_responses);

    if let Ok(departures) = departures_source.fetch_departures(site_id) {
        board.record_departures_success(site_id, departures, fetched_at);
    }
    if let Ok(deviations) = deviations_source.fetch_deviations(site_id) {
        board.record_deviations_success_at(site_id, deviations, fetched_at);
    }
    true
}

fn refresh_fixture_departures(
    board: &mut DeparturesBoard,
    generation_time: time::OffsetDateTime,
    fetched_at: time::OffsetDateTime,
) {
    for site_id in [DUVBO_SITE_ID, SUNDBYBERG_SITE_ID] {
        refresh_fixture_departures_for_site(board, site_id, generation_time, fetched_at);
    }
}

fn refresh_fixture_weather(
    store: &mut WeatherSnapshotStore,
    observed_at: time::OffsetDateTime,
    fetched_at: time::OffsetDateTime,
) {
    let mut weather_source = FixtureWeatherSource::new(vec![Ok(WeatherReading {
        temp_c: 3.5,
        precip_probability_pct: 45,
        observed_at,
    })]);
    if let Ok(reading) = weather_source.fetch() {
        store.record_success(reading, fetched_at);
    }
}

fn fixture_allsvenskan_table() -> Vec<StandingsRow> {
    [
        (1, "Malmö FF", 30, 26, 62),
        (2, "Djurgården", 30, 19, 57),
        (3, "Hammarby", 30, 15, 54),
        (4, "AIK", 30, 11, 50),
        (5, "Häcken", 30, 4, 43),
        (6, "Elfsborg", 30, 0, 40),
        (7, "Brommapojkarna", 30, -9, 29),
        (8, "Halmstad", 30, -16, 24),
    ]
    .into_iter()
    .map(
        |(position, team, played, goal_difference, points)| StandingsRow {
            competition: "Allsvenskan".to_string(),
            season: "2026".to_string(),
            position,
            team: team.to_string(),
            played,
            goal_difference,
            points,
        },
    )
    .collect()
}

fn fixture_serie_a_table() -> Vec<StandingsRow> {
    [
        (1, "Internazionale", 13, 18, 32),
        (2, "Napoli", 13, 13, 30),
        (3, "Atalanta", 13, 14, 28),
        (4, "Juventus", 13, 10, 26),
        (5, "Lazio", 13, 6, 24),
        (6, "Milan", 13, 0, 20),
        (7, "Como", 13, -7, 11),
        (8, "Venezia", 13, -12, 8),
    ]
    .into_iter()
    .map(
        |(position, team, played, goal_difference, points)| StandingsRow {
            competition: "Serie A".to_string(),
            season: "2025/2026".to_string(),
            position,
            team: team.to_string(),
            played,
            goal_difference,
            points,
        },
    )
    .collect()
}

fn refresh_fixture_standings_for_competition(
    board: &mut StandingsBoard,
    competition_id: &str,
    now: time::OffsetDateTime,
) -> bool {
    let rows = match competition_id {
        ALLSVENSKAN_ID => fixture_allsvenskan_table(),
        SERIE_A_ID => fixture_serie_a_table(),
        _ => return false,
    };
    let mut responses = HashMap::new();
    responses.insert(competition_id.to_string(), Ok(rows));
    let mut source = FixtureStandingsSource::new(responses);

    if let Ok(rows) = source.fetch_standings(competition_id) {
        board.record_success(competition_id, rows, now);
    }
    true
}

fn refresh_fixture_standings(board: &mut StandingsBoard, now: time::OffsetDateTime) {
    for competition_id in [ALLSVENSKAN_ID, SERIE_A_ID] {
        refresh_fixture_standings_for_competition(board, competition_id, now);
    }
}

fn apply_panel_refetch(
    provider: &str,
    now_utc: time::OffsetDateTime,
    weather_store: &mut WeatherSnapshotStore,
    departures_board: &mut DeparturesBoard,
    standings_board: &mut StandingsBoard,
) -> bool {
    if provider == "weather" {
        refresh_fixture_weather(weather_store, now_utc, now_utc);
        return true;
    }
    if let Some(site_str) = provider.strip_prefix("departures:") {
        return site_str.parse::<u32>().is_ok_and(|site_id| {
            refresh_fixture_departures_for_site(departures_board, site_id, now_utc, now_utc)
        });
    }
    if let Some(competition_id) = provider.strip_prefix("standings:") {
        return refresh_fixture_standings_for_competition(standings_board, competition_id, now_utc);
    }
    false
}

fn fixture_screensaver_rules() -> Vec<ScreensaverRule> {
    vec![ScreensaverRule {
        pattern: "focus".to_string(),
        match_type: MatchType::Substring,
    }]
}

fn fixture_calendar_events(cycle_start_utc: time::OffsetDateTime) -> Vec<CalendarEvent> {
    vec![CalendarEvent {
        event_id: "playground-focus-block".to_string(),
        title: "Focus 14:00-15:00".to_string(),
        start: cycle_start_utc + DEMO_SCREENSAVER_FROM,
        end: cycle_start_utc + DEMO_SCREENSAVER_UNTIL,
    }]
}

fn refresh_fixture_calendar(
    state: &mut CalendarPollState,
    rules: &[ScreensaverRule],
    cycle_start_utc: time::OffsetDateTime,
    now: time::OffsetDateTime,
) {
    let mut responses = HashMap::new();
    responses.insert(
        SCREENSAVER_CALENDAR_ID.to_string(),
        Ok(fixture_calendar_events(cycle_start_utc)),
    );
    let mut source = FixtureCalendarSource::new(responses);
    poll_calendar(&mut source, SCREENSAVER_CALENDAR_ID, rules, now, state);
}

fn collect_frame_taps() -> Vec<(f32, f32)> {
    let mut taps: Vec<(f32, f32)> = macroquad::input::touches()
        .into_iter()
        .filter(|touch| touch.phase == macroquad::input::TouchPhase::Started)
        .map(|touch| (touch.position.x, touch.position.y))
        .collect();
    if taps.is_empty()
        && macroquad::input::is_mouse_button_pressed(macroquad::input::MouseButton::Left)
    {
        taps.push(macroquad::input::mouse_position());
    }
    taps
}

#[macroquad::main("pi-dashboard (playground)")]
async fn main() {
    let (mono_font, sans_font) = load_fonts().expect("vendored fonts must load");
    let shaders = ShaderBank::load();
    let theme = Theme {
        mono: &mono_font,
        sans: &sans_font,
        shaders: &shaders,
    };

    let base_utc = datetime!(2026-06-21 10:30:00 UTC);
    let start_time = macroquad::time::get_time();

    let mut weather_store = WeatherSnapshotStore::new();
    let mut last_weather_refresh = base_utc;

    let mut departures_board = DeparturesBoard::new();
    let mut last_departures_refresh = base_utc;

    let mut standings_board = StandingsBoard::new();
    let mut last_standings_refresh = base_utc;

    let mut last_demo_phase: Option<DemoPhase> = None;

    let competition_ids = [ALLSVENSKAN_ID, SERIE_A_ID];
    let standings_rotation = StandingsRotation::new(
        vec![ALLSVENSKAN_ID.to_string(), SERIE_A_ID.to_string()],
        STANDINGS_ROTATION_INTERVAL_SECONDS,
    );

    let screensaver_rules = fixture_screensaver_rules();
    let mut calendar_poll_state = CalendarPollState::new();
    refresh_fixture_calendar(
        &mut calendar_poll_state,
        &screensaver_rules,
        base_utc,
        base_utc,
    );
    let mut last_calendar_refresh = base_utc;

    let touch_config = TouchConfig {
        enabled: true,
        wake_seconds: TouchConfig::DEFAULT_WAKE_SECONDS,
        screensaver_dismiss_seconds: TouchConfig::DEFAULT_SCREENSAVER_DISMISS_SECONDS,
        idle_timeout_seconds: TouchConfig::DEFAULT_IDLE_TIMEOUT_SECONDS,
    };
    let mut touch_state = TouchState::new();

    let stations = playground_stations();

    let mut daylight_date: Option<Date> = None;
    let mut daylight = None;
    let mut split_flap = SplitFlapBoard::new("00:00:00");
    let mut diorama_orbit = DioramaOrbitController::new();
    let mut standings_flip = PanelFlipTransition::new(ALLSVENSKAN_ID);
    let mut panel_surfaces = PanelSurfaceCache::new();

    let cycle_length_seconds = DEMO_CYCLE_LENGTH.whole_seconds();

    loop {
        let elapsed_seconds = (macroquad::time::get_time() - start_time).max(0.0) as i64;
        let now_utc = base_utc + Duration::seconds(elapsed_seconds);
        let cycle_index = elapsed_seconds / cycle_length_seconds;
        let elapsed_in_cycle = elapsed_seconds - cycle_index * cycle_length_seconds;
        let cycle_start_utc = base_utc + Duration::seconds(cycle_index * cycle_length_seconds);
        let elapsed_since_start = Duration::seconds(elapsed_in_cycle);

        touch_state = revert_idle(&touch_state, now_utc, &touch_config);

        let phase = demo_phase(elapsed_since_start);
        if Some(phase) != last_demo_phase {
            last_demo_phase = Some(phase);
            match phase {
                DemoPhase::Unavailable => {
                    weather_store = WeatherSnapshotStore::new();
                    departures_board = DeparturesBoard::new();
                    standings_board = StandingsBoard::new();
                }
                DemoPhase::Fresh => {
                    refresh_fixture_weather(&mut weather_store, now_utc, now_utc);
                    last_weather_refresh = now_utc;
                    refresh_fixture_departures(&mut departures_board, now_utc, now_utc);
                    last_departures_refresh = now_utc;
                    refresh_fixture_standings(&mut standings_board, now_utc);
                    last_standings_refresh = now_utc;
                }
                DemoPhase::Stale => {
                    let weather_observed_at = now_utc - WEATHER_STALE_AFTER - Duration::minutes(5);
                    refresh_fixture_weather(&mut weather_store, weather_observed_at, now_utc);
                    let departures_fetched_at =
                        now_utc - DEPARTURES_STALE_AFTER - Duration::minutes(1);
                    refresh_fixture_departures(
                        &mut departures_board,
                        now_utc,
                        departures_fetched_at,
                    );
                    let standings_fetched_at = now_utc - STANDINGS_STALE_AFTER - Duration::hours(1);
                    refresh_fixture_standings(&mut standings_board, standings_fetched_at);
                }
            }
        }

        if phase == DemoPhase::Fresh
            && now_utc - last_departures_refresh >= PLAYGROUND_DEPARTURES_REFRESH_INTERVAL
        {
            refresh_fixture_departures(&mut departures_board, now_utc, now_utc);
            last_departures_refresh = now_utc;
        }
        if phase == DemoPhase::Fresh
            && now_utc - last_weather_refresh >= PLAYGROUND_WEATHER_REFRESH_INTERVAL
        {
            refresh_fixture_weather(&mut weather_store, now_utc, now_utc);
            last_weather_refresh = now_utc;
        }
        if phase == DemoPhase::Fresh
            && now_utc - last_standings_refresh >= PLAYGROUND_STANDINGS_REFRESH_INTERVAL
        {
            refresh_fixture_standings(&mut standings_board, now_utc);
            last_standings_refresh = now_utc;
        }
        if now_utc - last_calendar_refresh >= PLAYGROUND_CALENDAR_POLL_INTERVAL {
            refresh_fixture_calendar(
                &mut calendar_poll_state,
                &screensaver_rules,
                cycle_start_utc,
                now_utc,
            );
            last_calendar_refresh = now_utc;
        }

        let mut taps = collect_frame_taps();

        macroquad::window::clear_background(palette::INK);

        let frame_dt = macroquad::time::get_frame_time();
        let clock = local_clock(STOCKHOLM_TZ, now_utc).expect("time zone must resolve");
        split_flap.update(
            &format!("{:02}:{:02}:{:02}", clock.hour, clock.minute, clock.second),
            frame_dt,
        );
        let calendar_availability = calendar_poll_state.availability(now_utc);

        let display_state = reconcile(true, None, calendar_poll_state.screensaver_active());
        if display_state == DisplayState::Screensaver
            && touch_state.mode != TouchMode::ScreensaverDismissed
        {
            if !taps.is_empty() {
                let (next_state, _) = apply_touch(
                    &touch_state,
                    DisplayContext::Screensaver,
                    TouchTarget::Header,
                    now_utc,
                    &touch_config,
                );
                touch_state = next_state;
                taps.clear();
            }
            if touch_state.mode != TouchMode::ScreensaverDismissed {
                diorama_orbit.apply_pointer(0.0, 0.0, false, false);
                diorama_orbit.update(frame_dt);
                render_screensaver_view_rich(&clock, &split_flap, &calendar_availability, &theme);
                macroquad::window::next_frame().await;
                continue;
            }
        }

        let screen_width = macroquad::window::screen_width();
        let auto_competition_id = standings_rotation.active_competition(now_utc);

        let mut weather_state = weather_store.state(now_utc);
        let mut station_states: Vec<DeparturesPanelState> = stations
            .iter()
            .map(|station| departures_board.station_state(station, now_utc))
            .collect();
        let mut active_competition_index = resolve_competition_index(
            &competition_ids,
            auto_competition_id,
            touch_state.football_index,
        );
        let mut active_competition_id = competition_ids[active_competition_index];
        let mut standings_state = standings_board.competition_state(active_competition_id, now_utc);

        let layout_inputs: Vec<StationLayoutInput<'_>> = stations
            .iter()
            .zip(station_states.iter())
            .map(|(station, state)| StationLayoutInput {
                site_id: station.site_id,
                state,
            })
            .collect();

        let mut layout = compute_dashboard_layout(
            screen_width,
            matches!(weather_state, WeatherPanelState::Stale { .. }),
            &layout_inputs,
            touch_state.expanded_departure.as_deref(),
            matches!(standings_state, StandingsPanelState::Stale { .. }),
            competition_ids.len(),
            active_competition_index,
            active_competition_id,
        );

        let mut state_updated = false;
        for (tap_x, tap_y) in taps {
            if let Some(target) = hit_test(&layout, tap_x, tap_y) {
                let (next_state, effects) = apply_touch(
                    &touch_state,
                    DisplayContext::Dashboard,
                    target,
                    now_utc,
                    &touch_config,
                );
                touch_state = next_state;
                state_updated = true;

                for effect in effects {
                    if let TouchEffect::RequestPanelRefetch { provider } = effect {
                        let _ = apply_panel_refetch(
                            &provider,
                            now_utc,
                            &mut weather_store,
                            &mut departures_board,
                            &mut standings_board,
                        );
                    }
                }
            }
        }

        if state_updated {
            weather_state = weather_store.state(now_utc);
            station_states = stations
                .iter()
                .map(|station| departures_board.station_state(station, now_utc))
                .collect();
            active_competition_index = resolve_competition_index(
                &competition_ids,
                auto_competition_id,
                touch_state.football_index,
            );
            active_competition_id = competition_ids[active_competition_index];
            standings_state = standings_board.competition_state(active_competition_id, now_utc);

            let updated_inputs: Vec<StationLayoutInput<'_>> = stations
                .iter()
                .zip(station_states.iter())
                .map(|(station, state)| StationLayoutInput {
                    site_id: station.site_id,
                    state,
                })
                .collect();

            layout = compute_dashboard_layout(
                screen_width,
                matches!(weather_state, WeatherPanelState::Stale { .. }),
                &updated_inputs,
                touch_state.expanded_departure.as_deref(),
                matches!(standings_state, StandingsPanelState::Stale { .. }),
                competition_ids.len(),
                active_competition_index,
                active_competition_id,
            );
        }

        let today = Date::new(clock.year, clock.month as i8, clock.day as i8)
            .expect("local clock must yield a valid calendar date");
        if daylight_date != Some(today) {
            daylight = daylight_window(STOCKHOLM_TZ, STOCKHOLM_LAT, STOCKHOLM_LON, today).ok();
            daylight_date = Some(today);
        }
        let solar_scene = daylight
            .as_ref()
            .map(|window| compute_solar_scene(window, now_utc, STOCKHOLM_TZ));

        let precip_pct = weather_precip_probability(&weather_state);
        let orbit_time_s = macroquad::time::get_time();
        let screen_height = macroquad::window::screen_height();
        if let Some(scene) = &solar_scene {
            render_dashboard_sky_backdrop_3d(
                &shaders,
                scene,
                precip_pct,
                orbit_time_s,
                screen_width,
                screen_height,
            );
        }

        update_diorama_orbit(
            &mut diorama_orbit,
            touch_config.enabled,
            screen_width,
            layout.daylight_top,
            frame_dt,
        );

        render_clock_weather_header(&clock, &split_flap, &weather_state, &theme);

        let hover_pointer = Some(macroquad::input::mouse_position());

        for (station_index, ((station, state), top)) in stations
            .iter()
            .zip(station_states.iter())
            .zip(layout.station_tops.iter().copied())
            .enumerate()
        {
            let _ = render_departures_panel_3d(
                StationHeaderMeta {
                    name: &station.name,
                    site_id: station.site_id,
                    mode: station.mode,
                    walk_time_min: station.walk_time_min,
                },
                state,
                top,
                station_index,
                touch_state.expanded_departure.as_deref(),
                hover_pointer,
                &mut panel_surfaces,
                &theme,
            );
        }

        if let (Some(window), Some(scene)) = (&daylight, &solar_scene) {
            let _ = render_daylight_strip_at(
                window,
                scene,
                precip_pct,
                (diorama_orbit.azimuth_offset(), diorama_orbit.pitch_offset()),
                layout.daylight_top,
                &theme,
            );
        }

        standings_flip.update(active_competition_id, frame_dt);
        let rotation_progress = standings_rotation.rotation_progress(now_utc);
        let previous_standings = if standings_flip.is_animating() {
            let prev_id = standings_flip.previous_key();
            let prev_index = resolve_competition_index(&competition_ids, prev_id, None);
            let prev_state = standings_board.competition_state(prev_id, now_utc);
            let prev_ctx = StandingsRenderContext {
                competition_label: prev_id,
                panel_count: competition_ids.len(),
                active_index: prev_index,
                is_paused: touch_state.football_index.is_some(),
                rotation_progress: 1.0,
                flip: None,
            };
            Some((prev_ctx, prev_state))
        } else {
            None
        };
        render_standings_panel_3d(
            StandingsRenderContext {
                competition_label: active_competition_id,
                panel_count: competition_ids.len(),
                active_index: active_competition_index,
                is_paused: touch_state.football_index.is_some(),
                rotation_progress,
                flip: Some(&standings_flip),
            },
            &standings_state,
            previous_standings
                .as_ref()
                .map(|(prev_ctx, prev_state)| (prev_ctx, prev_state)),
            layout.standings_top,
            hover_pointer,
            &mut panel_surfaces,
            &theme,
        );

        render_calendar_availability_note(
            &calendar_availability,
            macroquad::window::screen_height() - 20.0,
            &theme,
        );

        macroquad::window::next_frame().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_phase_transitions_at_expected_boundaries() {
        assert_eq!(demo_phase(Duration::seconds(0)), DemoPhase::Fresh);
        assert_eq!(demo_phase(Duration::seconds(10)), DemoPhase::Fresh);
        assert_eq!(demo_phase(Duration::seconds(199)), DemoPhase::Fresh);
        assert_eq!(demo_phase(Duration::seconds(200)), DemoPhase::Stale);
        assert_eq!(demo_phase(Duration::seconds(214)), DemoPhase::Stale);
        assert_eq!(demo_phase(Duration::seconds(215)), DemoPhase::Fresh);
        assert_eq!(demo_phase(Duration::seconds(224)), DemoPhase::Fresh);
        assert_eq!(demo_phase(Duration::seconds(225)), DemoPhase::Unavailable);
        assert_eq!(demo_phase(Duration::seconds(239)), DemoPhase::Unavailable);
    }

    #[test]
    fn fixture_duvbo_departures_generate_expected_metro_departures_relative_to_now() {
        let now = datetime!(2026-11-24 20:00:00 UTC);
        let departures = fixture_duvbo_departures(now);

        assert_eq!(departures.len(), 5);
        for (idx, offset_min) in [(0, 10), (1, 14), (2, 22), (3, 30)] {
            assert_eq!(departures[idx].destination, "Kungsträdgården");
            assert_eq!(departures[idx].transport_mode, TransitMode::Metro);
            assert_eq!(departures[idx].line_designation, "10");
            assert_eq!(
                departures[idx].scheduled,
                now + Duration::minutes(offset_min)
            );
            assert_eq!(
                departures[idx].expected,
                Some(now + Duration::minutes(offset_min))
            );
        }

        assert_eq!(departures[4].destination, "Hjulsta");
        assert_eq!(departures[4].transport_mode, TransitMode::Metro);
        assert_eq!(departures[4].line_designation, "10");
        assert_eq!(departures[4].scheduled, now + Duration::minutes(2));
        assert_eq!(departures[4].expected, Some(now + Duration::minutes(2)));
    }

    #[test]
    fn playground_stations_configure_all_three_transit_routes() {
        let stations = playground_stations();

        assert_eq!(stations.len(), 3);

        assert_eq!(stations[0].site_id, DUVBO_SITE_ID);
        assert_eq!(stations[0].name, "Duvbo");
        assert_eq!(stations[0].mode, TransitMode::Metro);
        assert_eq!(stations[0].walk_time_min, 10);
        assert_eq!(stations[0].direction, "stockholm");

        assert_eq!(stations[1].site_id, SUNDBYBERG_SITE_ID);
        assert_eq!(stations[1].name, "Sundbyberg");
        assert_eq!(stations[1].mode, TransitMode::Train);
        assert_eq!(stations[1].walk_time_min, 15);
        assert_eq!(stations[1].direction, "stockholm");

        assert_eq!(stations[2].site_id, SUNDBYBERG_SITE_ID);
        assert_eq!(stations[2].name, "Sundbyberg");
        assert_eq!(stations[2].mode, TransitMode::Tram);
        assert_eq!(stations[2].walk_time_min, 13);
        assert_eq!(stations[2].direction, "sickla");
    }

    #[test]
    fn fixture_sundbyberg_departures_generate_expected_train_and_tram_departures_relative_to_now() {
        let now = datetime!(2026-11-24 20:00:00 UTC);
        let departures = fixture_sundbyberg_departures(now);

        assert_eq!(departures.len(), 7);
        let expected = [
            ("40", "Stockholm Central", TransitMode::Train, 18),
            ("41", "Stockholm Central", TransitMode::Train, 24),
            ("40", "Nynäshamn", TransitMode::Train, 33),
            ("30", "Sickla", TransitMode::Tram, 15),
            ("30", "Sickla", TransitMode::Tram, 23),
            ("30", "Sickla", TransitMode::Tram, 31),
            ("30", "Solna station", TransitMode::Tram, 16),
        ];
        for (idx, (line, destination, mode, offset_min)) in expected.into_iter().enumerate() {
            assert_eq!(departures[idx].line_designation, line);
            assert_eq!(departures[idx].destination, destination);
            assert_eq!(departures[idx].transport_mode, mode);
            assert_eq!(
                departures[idx].scheduled,
                now + Duration::minutes(offset_min)
            );
            assert_eq!(
                departures[idx].expected,
                Some(now + Duration::minutes(offset_min))
            );
        }
    }

    #[test]
    fn refresh_fixture_departures_attaches_active_metro_disruption_to_duvbo_only() {
        let now = datetime!(2026-11-24 20:00:00 UTC);
        let mut board = DeparturesBoard::new();
        refresh_fixture_departures(&mut board, now, now);

        let [duvbo, sundbyberg_train, sundbyberg_tram] = playground_stations();

        let DeparturesPanelState::Fresh(duvbo_departures) = board.station_state(&duvbo, now) else {
            panic!("expected fresh Duvbo departures");
        };
        assert_eq!(duvbo_departures.len(), 4);
        assert_eq!(duvbo_departures[0].countdown_min, 0);
        for departure in &duvbo_departures {
            assert!(
                departure
                    .disruption
                    .as_deref()
                    .is_some_and(|text| text.contains("Signalfel vid Västra skogen"))
            );
        }

        let DeparturesPanelState::Fresh(sundbyberg_train_departures) =
            board.station_state(&sundbyberg_train, now)
        else {
            panic!("expected fresh Sundbyberg train departures");
        };
        assert_eq!(sundbyberg_train_departures.len(), 3);
        assert_eq!(
            sundbyberg_train_departures
                .iter()
                .map(|departure| departure.countdown_min)
                .collect::<Vec<_>>(),
            vec![3, 9, 18]
        );
        assert!(
            sundbyberg_train_departures
                .iter()
                .all(|departure| departure.walk_time_min == 15 && departure.disruption.is_none())
        );

        let DeparturesPanelState::Fresh(sundbyberg_tram_departures) =
            board.station_state(&sundbyberg_tram, now)
        else {
            panic!("expected fresh Sundbyberg tram departures");
        };
        assert_eq!(sundbyberg_tram_departures.len(), 3);
        assert_eq!(
            sundbyberg_tram_departures
                .iter()
                .map(|departure| departure.countdown_min)
                .collect::<Vec<_>>(),
            vec![2, 10, 18]
        );
        assert!(sundbyberg_tram_departures.iter().all(|departure| {
            departure.line == "30"
                && departure.destination == "Sickla"
                && departure.walk_time_min == 13
                && departure.disruption.is_none()
        }));
    }

    #[test]
    fn fixture_standings_tables_provide_eight_teams_covering_all_zones() {
        let allsvenskan = fixture_allsvenskan_table();
        let expected_allsvenskan = [
            "Malmö FF",
            "Djurgården",
            "Hammarby",
            "AIK",
            "Häcken",
            "Elfsborg",
            "Brommapojkarna",
            "Halmstad",
        ];
        assert_eq!(allsvenskan.len(), 8);
        for (idx, name) in expected_allsvenskan.into_iter().enumerate() {
            assert_eq!(allsvenskan[idx].position, (idx + 1) as u32);
            assert_eq!(allsvenskan[idx].team, name);
        }

        let serie_a = fixture_serie_a_table();
        let expected_serie_a = [
            "Internazionale",
            "Napoli",
            "Atalanta",
            "Juventus",
            "Lazio",
            "Milan",
            "Como",
            "Venezia",
        ];
        assert_eq!(serie_a.len(), 8);
        for (idx, name) in expected_serie_a.into_iter().enumerate() {
            assert_eq!(serie_a[idx].position, (idx + 1) as u32);
            assert_eq!(serie_a[idx].team, name);
        }
    }

    #[test]
    fn fixture_calendar_events_align_with_demo_screensaver_window() {
        let cycle_start = datetime!(2026-11-24 20:00:00 UTC);
        let events = fixture_calendar_events(cycle_start);

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].start, cycle_start + DEMO_SCREENSAVER_FROM);
        assert_eq!(events[0].end, cycle_start + DEMO_SCREENSAVER_UNTIL);
        assert!(DEMO_SCREENSAVER_UNTIL < DEMO_STALE_FROM);
        assert!(DEMO_STALE_UNTIL < DEMO_UNAVAILABLE_FROM);
        assert!(DEMO_UNAVAILABLE_FROM < DEMO_CYCLE_LENGTH);

        let rules = fixture_screensaver_rules();
        let mut poll_state = CalendarPollState::new();
        refresh_fixture_calendar(
            &mut poll_state,
            &rules,
            cycle_start,
            cycle_start + DEMO_SCREENSAVER_FROM,
        );
        assert!(poll_state.screensaver_active());

        refresh_fixture_calendar(
            &mut poll_state,
            &rules,
            cycle_start,
            cycle_start + DEMO_SCREENSAVER_UNTIL,
        );
        assert!(!poll_state.screensaver_active());
    }

    #[test]
    fn refresh_fixture_departures_records_deviations_timestamp() {
        let now = datetime!(2026-11-24 20:00:00 UTC);
        let fetched_at = now - Duration::seconds(30);
        let mut board = DeparturesBoard::new();

        refresh_fixture_departures(&mut board, now, fetched_at);

        let snapshot = board.export_snapshot();
        assert_eq!(snapshot.deviations.len(), 2);
        for site in snapshot.deviations {
            assert_eq!(site.fetched_at_unix, Some(fetched_at.unix_timestamp()));
        }
    }

    #[test]
    fn resolve_competition_index_uses_active_id_when_no_override() {
        let ids = [ALLSVENSKAN_ID, SERIE_A_ID];

        assert_eq!(resolve_competition_index(&ids, ALLSVENSKAN_ID, None), 0);
        assert_eq!(resolve_competition_index(&ids, SERIE_A_ID, None), 1);
        assert_eq!(resolve_competition_index(&ids, "unknown", None), 0);
        assert_eq!(resolve_competition_index(&[], ALLSVENSKAN_ID, None), 0);
    }

    #[test]
    fn resolve_competition_index_applies_override_and_wraps_out_of_bounds() {
        let ids = [ALLSVENSKAN_ID, SERIE_A_ID];

        assert_eq!(resolve_competition_index(&ids, ALLSVENSKAN_ID, Some(1)), 1);
        assert_eq!(resolve_competition_index(&ids, SERIE_A_ID, Some(0)), 0);
        assert_eq!(resolve_competition_index(&ids, ALLSVENSKAN_ID, Some(2)), 0);
        assert_eq!(resolve_competition_index(&ids, ALLSVENSKAN_ID, Some(5)), 1);
        assert_eq!(resolve_competition_index(&[], ALLSVENSKAN_ID, Some(3)), 0);
    }

    #[test]
    fn apply_panel_refetch_refreshes_matching_stale_provider_to_fresh() {
        let now = datetime!(2026-11-24 20:00:00 UTC);
        let mut weather_store = WeatherSnapshotStore::new();
        let mut departures_board = DeparturesBoard::new();
        let mut standings_board = StandingsBoard::new();

        refresh_fixture_weather(
            &mut weather_store,
            now - WEATHER_STALE_AFTER - Duration::minutes(5),
            now,
        );
        refresh_fixture_departures(
            &mut departures_board,
            now,
            now - DEPARTURES_STALE_AFTER - Duration::minutes(1),
        );
        refresh_fixture_standings(
            &mut standings_board,
            now - STANDINGS_STALE_AFTER - Duration::hours(1),
        );

        let [duvbo, sundbyberg_train, sundbyberg_tram] = playground_stations();

        assert!(matches!(
            weather_store.state(now),
            WeatherPanelState::Stale { .. }
        ));
        assert!(apply_panel_refetch(
            "weather",
            now,
            &mut weather_store,
            &mut departures_board,
            &mut standings_board,
        ));
        assert!(matches!(
            weather_store.state(now),
            WeatherPanelState::Fresh { .. }
        ));

        assert!(matches!(
            departures_board.station_state(&duvbo, now),
            DeparturesPanelState::Stale { .. }
        ));
        assert!(apply_panel_refetch(
            "departures:9324",
            now,
            &mut weather_store,
            &mut departures_board,
            &mut standings_board,
        ));
        assert!(matches!(
            departures_board.station_state(&duvbo, now),
            DeparturesPanelState::Fresh(_)
        ));
        assert!(matches!(
            departures_board.station_state(&sundbyberg_train, now),
            DeparturesPanelState::Stale { .. }
        ));
        assert!(matches!(
            departures_board.station_state(&sundbyberg_tram, now),
            DeparturesPanelState::Stale { .. }
        ));

        assert!(apply_panel_refetch(
            "departures:9325",
            now,
            &mut weather_store,
            &mut departures_board,
            &mut standings_board,
        ));
        assert!(matches!(
            departures_board.station_state(&sundbyberg_train, now),
            DeparturesPanelState::Fresh(ref items) if items.len() == 3
        ));
        assert!(matches!(
            departures_board.station_state(&sundbyberg_tram, now),
            DeparturesPanelState::Fresh(ref items) if items.len() == 3
        ));

        assert!(matches!(
            standings_board.competition_state(ALLSVENSKAN_ID, now),
            StandingsPanelState::Stale { .. }
        ));
        assert!(apply_panel_refetch(
            "standings:allsvenskan",
            now,
            &mut weather_store,
            &mut departures_board,
            &mut standings_board,
        ));
        assert!(matches!(
            standings_board.competition_state(ALLSVENSKAN_ID, now),
            StandingsPanelState::Fresh(_)
        ));
        assert!(matches!(
            standings_board.competition_state(SERIE_A_ID, now),
            StandingsPanelState::Stale { .. }
        ));

        assert!(apply_panel_refetch(
            "standings:serie-a",
            now,
            &mut weather_store,
            &mut departures_board,
            &mut standings_board,
        ));
        assert!(matches!(
            standings_board.competition_state(SERIE_A_ID, now),
            StandingsPanelState::Fresh(_)
        ));

        assert!(!apply_panel_refetch(
            "unknown:provider",
            now,
            &mut weather_store,
            &mut departures_board,
            &mut standings_board,
        ));
    }
}
