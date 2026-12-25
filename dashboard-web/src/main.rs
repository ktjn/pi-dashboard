use dashboard_core::board_config::{SeasonWindow, Station, TransitMode};
use dashboard_core::calendar::{
    CALENDAR_PANEL_ID, CALENDAR_STALE_AFTER, CalendarEvent, CalendarStore, EventWhen,
};
use dashboard_core::clock::local_clock;
use dashboard_core::daylight::daylight_window;
use dashboard_core::departures::{
    DEPARTURES_STALE_AFTER, DeparturesBoard, DeparturesPanelState, DeparturesSource,
    DeviationsSource, FixtureDeparturesSource, FixtureDeviationsSource, RawDeparture, RawDeviation,
    parse_sl_departures_response, parse_sl_deviations_response,
};
use dashboard_core::flat::{
    CalendarPanelView, DESIGN_WIDTH, FlatDashboardFrame, IdeasPanelView, Viewport, local_civil_now,
    render_flat_dashboard, use_night_palette,
};
use dashboard_core::ideas::{
    IDEAS_PANEL_ID, IDEAS_STALE_AFTER, IdeaBank, IdeasPanelState, IdeasStore, daily_picks,
    day_weather, parse_idea_sheets,
};
use dashboard_core::lang::Language;
use dashboard_core::render::{
    StandingsRenderContext, StationHeaderMeta, StationLayoutInput, add_idea_hit_regions,
    compute_dashboard_layout, hit_test,
};
use dashboard_core::standings::{
    FixtureStandingsSource, STANDINGS_STALE_AFTER, StandingsBoard, StandingsPanelState,
    StandingsRotation, StandingsRow, StandingsSource,
};
use dashboard_core::theme::{Theme, glance_palette, load_display_font, load_sans_font};
use dashboard_core::touch::{
    DisplayContext, TouchConfig, TouchEffect, TouchState, apply_touch, revert_idle,
};
use dashboard_core::weather::{
    FixtureWeatherSource, WEATHER_STALE_AFTER, WeatherPanelState, WeatherReading,
    WeatherSnapshotStore, WeatherSource, parse_open_meteo_response,
};
use jiff::civil::Date;
use std::collections::HashMap;
use time::Duration;

mod live;

const STOCKHOLM_LAT: f64 = 59.3626;
const STOCKHOLM_LON: f64 = 17.9158;
const STOCKHOLM_TZ: &str = "Europe/Stockholm";

const DUVBO_SITE_ID: u32 = 9324;
const SUNDBYBERG_SITE_ID: u32 = 9325;

const ALLSVENSKAN_ID: &str = "allsvenskan";
const SERIE_A_ID: &str = "serie-a";
const STANDINGS_ROTATION_INTERVAL_SECONDS: u32 = 15;

const PLAYGROUND_DEPARTURES_REFRESH_INTERVAL: Duration = Duration::seconds(30);
const LIVE_DEVIATIONS_INTERVAL: Duration = Duration::minutes(5);
const PLAYGROUND_WEATHER_REFRESH_INTERVAL: Duration = Duration::minutes(10);
const PLAYGROUND_STANDINGS_REFRESH_INTERVAL: Duration = Duration::minutes(5);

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

/// Approximate seasons, mirroring `board.toml`.
fn playground_season(competition_id: &str) -> Option<SeasonWindow> {
    match competition_id {
        ALLSVENSKAN_ID => Some(SeasonWindow {
            start: (4, 4),
            end: (11, 8),
        }),
        SERIE_A_ID => Some(SeasonWindow {
            start: (8, 22),
            end: (5, 24),
        }),
        _ => None,
    }
}

fn playground_followed_team(competition_id: &str) -> Option<&'static str> {
    match competition_id {
        ALLSVENSKAN_ID => Some("Hammarby"),
        SERIE_A_ID => Some("Milan"),
        _ => None,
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

fn refresh_fixture_weather(store: &mut WeatherSnapshotStore, observed_at: time::OffsetDateTime) {
    let mut weather_source = FixtureWeatherSource::new(vec![Ok(WeatherReading {
        temp_c: 3.5,
        precip_probability_pct: 45,
        precip_kind: dashboard_core::weather::PrecipKind::Rain,
        day_rain: Some(dashboard_core::weather::DayRain {
            date: observed_at.date(),
            max_probability_pct: 70,
            kind: dashboard_core::weather::PrecipKind::Rain,
            // A showery afternoon so the playground shows the strip's shape.
            hourly_pct: [
                Some(5),
                Some(5),
                Some(0),
                Some(0),
                Some(5),
                Some(10),
                Some(10),
                Some(15),
                Some(20),
                Some(25),
                Some(30),
                Some(40),
                Some(55),
                Some(70),
                Some(65),
                Some(60),
                Some(45),
                Some(35),
                Some(30),
                Some(20),
                Some(15),
                Some(10),
                Some(10),
                Some(5),
            ],
            daytime_temp_c: Some((2.0, 5.0)),
        }),
        humidity_pct: Some(82),
        observed_at,
    })]);
    if let Ok(reading) = weather_source.fetch() {
        store.record_success(reading);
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

/// A slice of the real Idébank, as the sheet's CSV export returns it.
fn fixture_idea_bank() -> IdeaBank {
    parse_idea_sheets(
        include_str!("../fixtures/ideas.csv"),
        Some(include_str!("../fixtures/ideas-conditions.csv")),
    )
    .expect("ideas fixture must parse")
}

fn fixture_calendar_events(now: time::OffsetDateTime) -> Vec<CalendarEvent> {
    // "In 3 days" means 3 days from today in the board's own time zone, not
    // from a UTC day boundary - near midnight in Stockholm (UTC+1/+2) those
    // disagree on which day "today" even is.
    let today_stockholm = jiff::Timestamp::from_second(now.unix_timestamp())
        .expect("valid timestamp")
        .in_tz(STOCKHOLM_TZ)
        .expect("Stockholm resolves")
        .date();
    let all_day_first = today_stockholm
        .checked_add(jiff::Span::new().days(3))
        .expect("valid date");
    let timed = |id: &str, title: &str, from: Duration, length: Duration| CalendarEvent {
        event_id: id.to_string(),
        title: title.to_string(),
        when: EventWhen::Timed {
            start: now + from,
            end: now + from + length,
        },
    };
    vec![
        timed(
            "e1",
            "Middag hos Anna",
            Duration::minutes(40),
            Duration::hours(2),
        ),
        timed("e2", "Tandläkare", Duration::hours(20), Duration::hours(1)),
        timed("e3", "Padel", Duration::hours(52), Duration::minutes(90)),
        CalendarEvent {
            event_id: "e4".to_string(),
            title: "Semester".to_string(),
            when: EventWhen::AllDay {
                first: all_day_first,
                last: all_day_first.tomorrow().expect("valid date"),
            },
        },
    ]
}

fn refresh_fixture_standings(board: &mut StandingsBoard, now: time::OffsetDateTime) {
    for competition_id in [ALLSVENSKAN_ID, SERIE_A_ID] {
        refresh_fixture_standings_for_competition(board, competition_id, now);
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_panel_refetch(
    provider: &str,
    now_utc: time::OffsetDateTime,
    weather_store: &mut WeatherSnapshotStore,
    departures_board: &mut DeparturesBoard,
    standings_board: &mut StandingsBoard,
    calendar_store: &mut CalendarStore,
    ideas_store: &mut IdeasStore,
    live_poller: &mut live::Poller,
) -> bool {
    if live::AVAILABLE {
        if provider == "weather" {
            live_poller.request_refetch(&live::Kind::Weather);
            return true;
        }
        if let Some(site_str) = provider.strip_prefix("departures:") {
            return site_str.parse::<u32>().is_ok_and(|site_id| {
                live_poller.request_refetch(&live::Kind::Departures(site_id));
                true
            });
        }
    }
    if provider == "weather" {
        refresh_fixture_weather(weather_store, now_utc);
        return true;
    }
    if let Some(site_str) = provider.strip_prefix("departures:") {
        return site_str.parse::<u32>().is_ok_and(|site_id| {
            refresh_fixture_departures_for_site(departures_board, site_id, now_utc, now_utc)
        });
    }
    // The calendar panel is always fixture-driven, even when live:: AVAILABLE,
    // since it needs credentials the playground never has.
    if provider == CALENDAR_PANEL_ID {
        calendar_store.record_success(fixture_calendar_events(now_utc), now_utc);
        return true;
    }
    if provider == IDEAS_PANEL_ID {
        ideas_store.record_success(fixture_idea_bank(), now_utc);
        return true;
    }
    if let Some(competition_id) = provider.strip_prefix("standings:") {
        return refresh_fixture_standings_for_competition(standings_board, competition_id, now_utc);
    }
    false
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

/// `high_dpi` renders at the device pixel ratio. Without it a phone draws the
/// whole dashboard into a CSS-pixel-sized canvas and the browser upscales it
/// 2-3x, which looks blurry.
fn window_conf() -> macroquad::window::Conf {
    macroquad::window::Conf {
        window_title: "pi-dashboard (playground)".to_string(),
        high_dpi: true,
        ..Default::default()
    }
}

#[macroquad::main(window_conf)]
async fn main() {
    let sans_font = load_sans_font().expect("vendored sans font must load");
    let display_font = load_display_font().expect("vendored display font must load");
    let theme = Theme {
        sans: &sans_font,
        display: &display_font,
        lang: Language::default(),
    };

    // Real wall-clock start, so dates, daylight and season checks match today.
    let base_utc =
        time::OffsetDateTime::from_unix_timestamp(macroquad::miniquad::date::now() as i64)
            .expect("system clock must be a valid timestamp");
    let start_time = macroquad::time::get_time();

    let mut weather_store = WeatherSnapshotStore::new();
    let mut last_weather_refresh = base_utc;

    let mut departures_board = DeparturesBoard::new();
    let mut last_departures_refresh = base_utc;

    let mut standings_board = StandingsBoard::new();
    let mut last_standings_refresh = base_utc;

    let mut last_demo_phase: Option<DemoPhase> = None;

    let all_competition_ids = [ALLSVENSKAN_ID, SERIE_A_ID];
    let mut calendar_store = CalendarStore::new();
    let mut ideas_store = IdeasStore::new();

    let touch_config = TouchConfig {
        enabled: true,
        wake_seconds: TouchConfig::DEFAULT_WAKE_SECONDS,
        idle_timeout_seconds: TouchConfig::DEFAULT_IDLE_TIMEOUT_SECONDS,
    };
    let mut touch_state = TouchState::new();

    let stations = playground_stations();

    let mut live_poller = live::Poller::new(if live::AVAILABLE {
        let mut kinds = vec![(live::Kind::Weather, PLAYGROUND_WEATHER_REFRESH_INTERVAL)];
        for site in [DUVBO_SITE_ID, SUNDBYBERG_SITE_ID] {
            kinds.push((
                live::Kind::Departures(site),
                PLAYGROUND_DEPARTURES_REFRESH_INTERVAL,
            ));
            kinds.push((live::Kind::Deviations(site), LIVE_DEVIATIONS_INTERVAL));
        }
        kinds
    } else {
        Vec::new()
    });

    let mut daylight_date: Option<Date> = None;
    let mut daylight = None;

    let cycle_length_seconds = DEMO_CYCLE_LENGTH.whole_seconds();

    loop {
        let elapsed_seconds = (macroquad::time::get_time() - start_time).max(0.0) as i64;
        let now_utc = base_utc + Duration::seconds(elapsed_seconds);
        let cycle_index = elapsed_seconds / cycle_length_seconds;
        let elapsed_in_cycle = elapsed_seconds - cycle_index * cycle_length_seconds;
        let elapsed_since_start = Duration::seconds(elapsed_in_cycle);

        touch_state = revert_idle(&touch_state, now_utc, &touch_config);

        let phase = demo_phase(elapsed_since_start);
        if Some(phase) != last_demo_phase {
            last_demo_phase = Some(phase);
            match phase {
                DemoPhase::Unavailable => {
                    if !live::AVAILABLE {
                        weather_store = WeatherSnapshotStore::new();
                        departures_board = DeparturesBoard::new();
                    }
                    standings_board = StandingsBoard::new();
                    calendar_store = CalendarStore::new();
                    ideas_store = IdeasStore::new();
                }
                DemoPhase::Fresh => {
                    if !live::AVAILABLE {
                        refresh_fixture_weather(&mut weather_store, now_utc);
                        last_weather_refresh = now_utc;
                        refresh_fixture_departures(&mut departures_board, now_utc, now_utc);
                        last_departures_refresh = now_utc;
                    }
                    refresh_fixture_standings(&mut standings_board, now_utc);
                    last_standings_refresh = now_utc;
                    calendar_store.record_success(fixture_calendar_events(now_utc), now_utc);
                    ideas_store.record_success(fixture_idea_bank(), now_utc);
                }
                DemoPhase::Stale => {
                    if !live::AVAILABLE {
                        let weather_observed_at =
                            now_utc - WEATHER_STALE_AFTER - Duration::minutes(5);
                        refresh_fixture_weather(&mut weather_store, weather_observed_at);
                        let departures_fetched_at =
                            now_utc - DEPARTURES_STALE_AFTER - Duration::minutes(1);
                        refresh_fixture_departures(
                            &mut departures_board,
                            now_utc,
                            departures_fetched_at,
                        );
                    }
                    let standings_fetched_at = now_utc - STANDINGS_STALE_AFTER - Duration::hours(1);
                    refresh_fixture_standings(&mut standings_board, standings_fetched_at);
                    calendar_store.record_success(
                        fixture_calendar_events(now_utc),
                        now_utc - CALENDAR_STALE_AFTER - Duration::minutes(5),
                    );
                    ideas_store.record_success(
                        fixture_idea_bank(),
                        now_utc - IDEAS_STALE_AFTER - Duration::minutes(5),
                    );
                }
            }
        }

        if phase == DemoPhase::Fresh
            && !live::AVAILABLE
            && now_utc - last_departures_refresh >= PLAYGROUND_DEPARTURES_REFRESH_INTERVAL
        {
            refresh_fixture_departures(&mut departures_board, now_utc, now_utc);
            last_departures_refresh = now_utc;
        }
        if phase == DemoPhase::Fresh
            && !live::AVAILABLE
            && now_utc - last_weather_refresh >= PLAYGROUND_WEATHER_REFRESH_INTERVAL
        {
            refresh_fixture_weather(&mut weather_store, now_utc);
            last_weather_refresh = now_utc;
        }
        if phase == DemoPhase::Fresh
            && now_utc - last_standings_refresh >= PLAYGROUND_STANDINGS_REFRESH_INTERVAL
        {
            refresh_fixture_standings(&mut standings_board, now_utc);
            last_standings_refresh = now_utc;
            calendar_store.record_success(fixture_calendar_events(now_utc), now_utc);
        }
        for (kind, result) in live_poller.tick(now_utc, STOCKHOLM_LAT, STOCKHOLM_LON) {
            let Ok(body) = result else { continue };
            match kind {
                live::Kind::Weather => match parse_open_meteo_response(&body) {
                    Ok(reading) => weather_store.record_success(reading),
                    Err(error) => {
                        macroquad::logging::warn!("weather parse failed: {error:?}");
                    }
                },
                live::Kind::Departures(site) => {
                    match parse_sl_departures_response(&body, STOCKHOLM_TZ) {
                        Ok(departures) => {
                            departures_board.record_departures_success(site, departures, now_utc)
                        }
                        Err(error) => {
                            macroquad::logging::warn!("departures parse failed: {error:?}");
                        }
                    }
                }
                live::Kind::Deviations(site) => match parse_sl_deviations_response(&body) {
                    Ok(deviations) => {
                        departures_board.record_deviations_success_at(site, deviations, now_utc)
                    }
                    Err(error) => {
                        macroquad::logging::warn!("deviations parse failed: {error:?}");
                    }
                },
            }
        }
        let taps = collect_frame_taps();

        let clock = local_clock(STOCKHOLM_TZ, now_utc).expect("time zone must resolve");

        let today = Date::new(clock.year, clock.month as i8, clock.day as i8)
            .expect("local clock must yield a valid calendar date");
        if daylight_date != Some(today) {
            daylight = daylight_window(STOCKHOLM_TZ, STOCKHOLM_LAT, STOCKHOLM_LON, today).ok();
            daylight_date = Some(today);
        }
        let viewport = Viewport::from_screen();
        let screen_width = DESIGN_WIDTH;
        let mut competition_ids: Vec<&str> = all_competition_ids
            .iter()
            .copied()
            .filter(|id| playground_season(id).is_none_or(|season| season.is_active_on(today)))
            .collect();
        competition_ids.push(CALENDAR_PANEL_ID);
        competition_ids.push(IDEAS_PANEL_ID);
        let standings_rotation = StandingsRotation::new(
            competition_ids.iter().map(|id| id.to_string()).collect(),
            STANDINGS_ROTATION_INTERVAL_SECONDS,
        );
        // competition_ids always has at least the just-pushed
        // CALENDAR_PANEL_ID, so it's never actually empty here.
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
        let mut active_competition_id = competition_ids
            .get(active_competition_index)
            .copied()
            .unwrap_or("");
        let mut standings_state = standings_board.competition_state(active_competition_id, now_utc);
        let calendar_state = calendar_store.state(now_utc);
        let ideas_state = ideas_store.state(now_utc);
        let (ideas_bank, ideas_stale_age) = match &ideas_state {
            IdeasPanelState::Fresh(bank) => (Some(bank), None),
            IdeasPanelState::Stale { bank, age } => (Some(bank), Some(*age)),
            IdeasPanelState::Unavailable => (None, None),
        };
        let ideas_weather = day_weather(&weather_state, &clock);
        let ideas_picks = ideas_bank.map(|bank| daily_picks(bank, today, &ideas_weather));
        let idea_titles: Vec<&str> = ideas_picks
            .iter()
            .flatten()
            .map(|idea| idea.title.as_str())
            .collect();
        let bottom_panel_is_stale = |id: &str, standings: &StandingsPanelState| {
            if id == IDEAS_PANEL_ID {
                ideas_stale_age.is_some()
            } else {
                matches!(standings, StandingsPanelState::Stale { .. })
            }
        };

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
            bottom_panel_is_stale(active_competition_id, &standings_state),
            competition_ids.len(),
            active_competition_index,
            active_competition_id,
        );
        if active_competition_id == IDEAS_PANEL_ID {
            add_idea_hit_regions(
                &mut layout,
                screen_width,
                &idea_titles,
                touch_state.expanded_idea.as_deref(),
                competition_ids.len(),
                active_competition_index,
            );
        }

        let mut state_updated = false;
        for (tap_x, tap_y) in taps {
            let (tap_x, tap_y) = viewport.to_logical(tap_x, tap_y);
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
                            &mut calendar_store,
                            &mut ideas_store,
                            &mut live_poller,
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
            active_competition_id = competition_ids
                .get(active_competition_index)
                .copied()
                .unwrap_or("");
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
                bottom_panel_is_stale(active_competition_id, &standings_state),
                competition_ids.len(),
                active_competition_index,
                active_competition_id,
            );
            if active_competition_id == IDEAS_PANEL_ID {
                add_idea_hit_regions(
                    &mut layout,
                    screen_width,
                    &idea_titles,
                    touch_state.expanded_idea.as_deref(),
                    competition_ids.len(),
                    active_competition_index,
                );
            }
        }

        let station_meta: Vec<StationHeaderMeta<'_>> = stations
            .iter()
            .map(|station| StationHeaderMeta {
                name: &station.name,
                site_id: station.site_id,
                mode: station.mode,
                walk_time_min: station.walk_time_min,
            })
            .collect();
        render_flat_dashboard(
            &FlatDashboardFrame {
                clock: &clock,
                weather: &weather_state,
                stations: &station_meta,
                layout: &layout,
                daylight: daylight.as_ref(),
                palette: glance_palette(use_night_palette(
                    daylight.as_ref(),
                    local_civil_now(&clock),
                )),
                // competition_ids always has at least the calendar panel,
                // so this panel is never actually absent in the playground.
                standings: Some(StandingsRenderContext {
                    competition_label: active_competition_id,
                    panel_count: competition_ids.len(),
                    active_index: active_competition_index,
                    is_paused: touch_state.football_index.is_some(),
                    rotation_progress: standings_rotation.rotation_progress(now_utc),
                    followed_team: playground_followed_team(active_competition_id),
                }),
                standings_state: &standings_state,
                calendar: (active_competition_id == CALENDAR_PANEL_ID).then_some(
                    CalendarPanelView {
                        state: &calendar_state,
                        now: now_utc,
                        time_zone: STOCKHOLM_TZ,
                    },
                ),
                ideas: (active_competition_id == IDEAS_PANEL_ID).then_some(IdeasPanelView {
                    picks: ideas_picks.as_deref(),
                    expanded: touch_state.expanded_idea.as_deref(),
                    stale_age: ideas_stale_age,
                    skipped_rows: ideas_bank.map_or(0, |bank| bank.skipped_rows),
                }),
                version: None,
                viewport,
            },
            &theme,
        );

        macroquad::window::next_frame().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dashboard_core::calendar::CalendarPanelState;
    use time::macros::datetime;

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
    fn fixture_calendar_all_day_event_counts_from_stockholm_today_not_a_utc_day_boundary() {
        use dashboard_core::calendar::EventWhen;

        // 23:30 UTC in November is already past midnight in Stockholm
        // (UTC+1): "today" there is the 25th, not the 24th.
        let now = datetime!(2026-11-24 23:30:00 UTC);
        let events = fixture_calendar_events(now);
        let all_day = events
            .iter()
            .find_map(|event| match &event.when {
                EventWhen::AllDay { first, .. } => Some(*first),
                EventWhen::Timed { .. } => None,
            })
            .expect("an all-day event must be present");

        assert_eq!(all_day, jiff::civil::date(2026, 11, 28));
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
    fn demo_phases_are_ordered_within_the_cycle() {
        assert!(DEMO_STALE_FROM < DEMO_STALE_UNTIL);
        assert!(DEMO_STALE_UNTIL < DEMO_UNAVAILABLE_FROM);
        assert!(DEMO_UNAVAILABLE_FROM < DEMO_CYCLE_LENGTH);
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
        let mut calendar_store = CalendarStore::new();
        let mut ideas_store = IdeasStore::new();
        let mut live_poller = live::Poller::new(Vec::new());

        refresh_fixture_weather(
            &mut weather_store,
            now - WEATHER_STALE_AFTER - Duration::minutes(5),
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
            &mut calendar_store,
            &mut ideas_store,
            &mut live_poller,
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
            &mut calendar_store,
            &mut ideas_store,
            &mut live_poller,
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
            &mut calendar_store,
            &mut ideas_store,
            &mut live_poller,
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
            &mut calendar_store,
            &mut ideas_store,
            &mut live_poller,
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
            &mut calendar_store,
            &mut ideas_store,
            &mut live_poller,
        ));
        assert!(matches!(
            standings_board.competition_state(SERIE_A_ID, now),
            StandingsPanelState::Fresh(_)
        ));

        assert_eq!(calendar_store.state(now), CalendarPanelState::Unavailable);
        assert!(apply_panel_refetch(
            CALENDAR_PANEL_ID,
            now,
            &mut weather_store,
            &mut departures_board,
            &mut standings_board,
            &mut calendar_store,
            &mut ideas_store,
            &mut live_poller,
        ));
        assert!(matches!(
            calendar_store.state(now),
            CalendarPanelState::Fresh(_)
        ));

        assert!(!apply_panel_refetch(
            "unknown:provider",
            now,
            &mut weather_store,
            &mut departures_board,
            &mut standings_board,
            &mut calendar_store,
            &mut ideas_store,
            &mut live_poller,
        ));
    }

    #[test]
    fn the_ideas_fixture_parses_and_yields_three_picks_every_day_of_the_year() {
        let bank = fixture_idea_bank();
        assert!(bank.ideas.len() >= 30);
        assert_eq!(bank.skipped_rows, 0);
        let mut day = Date::new(2026, 1, 1).expect("valid date");
        for _ in 0..365 {
            let picks = daily_picks(&bank, day, &Default::default());
            assert_eq!(picks.len(), 3, "{day}");
            day = day.tomorrow().expect("next day");
        }
    }

    #[test]
    fn the_ideas_panel_refetch_reloads_the_fixture() {
        let now = time::macros::datetime!(2026-12-20 12:00:00 UTC);
        let mut ideas_store = IdeasStore::new();
        assert!(apply_panel_refetch(
            IDEAS_PANEL_ID,
            now,
            &mut WeatherSnapshotStore::new(),
            &mut DeparturesBoard::new(),
            &mut StandingsBoard::new(),
            &mut CalendarStore::new(),
            &mut ideas_store,
            &mut live::Poller::new(Vec::new()),
        ));
        assert!(matches!(ideas_store.state(now), IdeasPanelState::Fresh(_)));
    }
}
