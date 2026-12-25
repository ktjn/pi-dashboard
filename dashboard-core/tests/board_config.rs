use dashboard_core::board_config::{
    BoardConfigError, SeasonWindow, TransitMode, load_board_config, parse_board_config,
};
use dashboard_core::lang::Language;
use dashboard_core::touch::TouchConfig;
use std::path::Path;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("tests/fixtures/{name}")).expect("fixture must exist")
}

#[test]
fn parses_valid_board_toml() {
    let config = parse_board_config(&fixture("valid.toml")).expect("valid config must parse");

    assert_eq!(config.time_zone, "Europe/Stockholm");
    assert_eq!(config.stations.len(), 2);
    assert_eq!(config.stations[0].name, "Duvbo");
    assert_eq!(config.stations[0].walk_time_min, 10);
    assert_eq!(config.competitions.len(), 2);
    assert_eq!(config.display_windows.len(), 3);
}

#[test]
fn rejects_missing_required_field() {
    let err = parse_board_config(&fixture("missing_field.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Schema(_)));
}

#[test]
fn rejects_wrong_field_type() {
    let err = parse_board_config(&fixture("wrong_type.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Schema(_)));
}

#[test]
fn rejects_out_of_range_latitude() {
    let err = parse_board_config(&fixture("out_of_range_latitude.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Invalid(_)));
}

#[test]
fn rejects_walk_time_that_does_not_fit_u32() {
    let err = parse_board_config(&fixture("out_of_range_walk_time.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Schema(_)));
}

#[test]
fn rejects_bad_time_format() {
    let err = parse_board_config(&fixture("bad_time_format.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Invalid(_)));
}

#[test]
fn rejects_invalid_transit_mode() {
    let err = parse_board_config(&fixture("invalid_mode.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Invalid(_)));
}

#[test]
fn rejects_display_window_ending_before_it_starts() {
    let err = parse_board_config(&fixture("invalid_display_window.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Invalid(_)));
}

#[test]
fn rejects_invalid_football_provider() {
    let err = parse_board_config(&fixture("invalid_provider.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Invalid(_)));
}

#[test]
fn rejects_blank_time_zone() {
    let err = parse_board_config(&fixture("blank_time_zone.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Invalid(_)));
}

#[test]
fn error_messages_are_descriptive() {
    let err = parse_board_config(&fixture("invalid_mode.toml")).unwrap_err();
    let message = err.to_string();
    assert!(message.contains("mode"));
    assert!(message.contains("ROCKET"));
}

#[test]
fn rejects_empty_display_windows() {
    let err = parse_board_config(&fixture("empty_display_windows.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Invalid(_)));
}

#[test]
fn rejects_invalid_panel_rotation() {
    let err = parse_board_config(&fixture("invalid_panel_rotation.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Invalid(_)));
}

#[test]
fn rejects_a_highlightly_competition_missing_its_numeric_league_id() {
    let err = parse_board_config(&fixture("missing_highlightly_league_id.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Invalid(_)));
}

#[test]
fn accepts_a_highlightly_competition_with_its_numeric_league_id() {
    let config = parse_board_config(&fixture("valid.toml")).expect("valid config must parse");
    let allsvenskan = config
        .competitions
        .iter()
        .find(|competition| competition.id == "allsvenskan")
        .expect("allsvenskan competition must be present");
    assert_eq!(allsvenskan.highlightly_league_id, Some(113));
}

#[test]
fn load_board_config_reports_missing_file() {
    let err = load_board_config(Path::new("tests/fixtures/does_not_exist.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Io(_)));
}

#[test]
fn load_board_config_loads_the_real_root_board_toml() {
    let config = load_board_config(Path::new("../board.toml")).expect("root board.toml must load");

    assert_eq!(config.time_zone, "Europe/Stockholm");
    assert_eq!(config.stations.len(), 3);

    assert_eq!(config.stations[0].site_id, 9324);
    assert_eq!(config.stations[0].name, "Duvbo");
    assert_eq!(config.stations[0].mode, TransitMode::Metro);
    assert_eq!(config.stations[0].walk_time_min, 10);
    assert_eq!(config.stations[0].direction, "stockholm");

    assert_eq!(config.stations[1].site_id, 9325);
    assert_eq!(config.stations[1].name, "Sundbyberg");
    assert_eq!(config.stations[1].mode, TransitMode::Train);
    assert_eq!(config.stations[1].walk_time_min, 15);
    assert_eq!(config.stations[1].direction, "stockholm");

    assert_eq!(config.stations[2].site_id, 9325);
    assert_eq!(config.stations[2].name, "Sundbyberg");
    assert_eq!(config.stations[2].mode, TransitMode::Tram);
    assert_eq!(config.stations[2].walk_time_min, 13);
    assert_eq!(config.stations[2].direction, "sickla");

    assert_eq!(config.competitions.len(), 2);
    assert_eq!(config.display_windows.len(), 3);
    let panel_rotation = config
        .panel_rotation
        .expect("panel_rotation must be present");
    assert_eq!(panel_rotation.panels, vec!["football".to_string()]);
    let touch = config.touch.expect("touch must be present");
    assert!(touch.enabled);
}

#[test]
fn board_config_without_a_touch_table_treats_touch_as_absent() {
    let config = parse_board_config(&fixture("valid.toml")).expect("valid config must parse");
    assert!(config.touch.is_none());
}

#[test]
fn touch_config_fills_in_defaults_for_omitted_durations() {
    let config = parse_board_config(&fixture("touch_minimal.toml")).expect("must parse");
    let touch = config.touch.expect("touch must be present");
    assert!(touch.enabled);
    assert_eq!(touch.wake_seconds, TouchConfig::DEFAULT_WAKE_SECONDS);
    assert_eq!(
        touch.idle_timeout_seconds,
        TouchConfig::DEFAULT_IDLE_TIMEOUT_SECONDS
    );
}

#[test]
fn rejects_a_touch_config_with_a_zero_duration() {
    let err = parse_board_config(&fixture("invalid_touch.toml")).unwrap_err();
    assert!(matches!(err, BoardConfigError::Invalid(_)));
}

#[test]
fn rejects_unrecognized_time_zone() {
    let input = fixture("valid.toml").replace("Europe/Stockholm", "Not/A_Real_Zone");
    let err = parse_board_config(&input).unwrap_err();
    assert!(matches!(err, BoardConfigError::Invalid(_)));
    assert!(err.to_string().contains("Not/A_Real_Zone"));
}

#[test]
fn root_board_toml_follows_hammarby_and_milan() {
    let config = load_board_config(Path::new("../board.toml")).expect("root board.toml must load");
    let followed: Vec<(&str, Option<&str>)> = config
        .competitions
        .iter()
        .map(|competition| {
            (
                competition.id.as_str(),
                competition.followed_team.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        followed,
        vec![
            ("allsvenskan", Some("Hammarby")),
            ("serie-a", Some("Milan"))
        ]
    );
}

#[test]
fn followed_team_is_optional_and_rejected_when_blank() {
    let config = parse_board_config(&fixture("valid.toml")).expect("valid config must parse");
    assert!(
        config
            .competitions
            .iter()
            .all(|c| c.followed_team.is_none())
    );

    let blank = fixture("valid.toml").replace(
        "competition_code = \"SA\"",
        "competition_code = \"SA\"\nfollowed_team = \"  \"",
    );
    let err = parse_board_config(&blank).unwrap_err();
    assert!(matches!(err, BoardConfigError::Invalid(message) if message.contains("followed_team")));
}

#[test]
fn root_board_toml_shows_tables_only_in_season_plus_a_week() {
    use jiff::civil::date;
    let config = load_board_config(Path::new("../board.toml")).expect("root board.toml must load");
    let active = |day| {
        config
            .competitions
            .iter()
            .filter(|c| c.is_active_on(day))
            .map(|c| c.id.as_str())
            .collect::<Vec<_>>()
    };
    // Allsvenskan 04-04..11-08, Serie A 08-22..05-24 (wraps New Year).
    assert_eq!(active(date(2026, 11, 29)), vec!["serie-a"]);
    assert_eq!(active(date(2026, 11, 15)), vec!["allsvenskan", "serie-a"]);
    assert_eq!(active(date(2026, 11, 16)), vec!["serie-a"]);
    assert_eq!(active(date(2027, 3, 27)), vec!["serie-a"]);
    assert_eq!(active(date(2027, 3, 28)), vec!["allsvenskan", "serie-a"]);
    assert_eq!(active(date(2027, 5, 31)), vec!["allsvenskan", "serie-a"]);
    assert_eq!(active(date(2027, 6, 1)), vec!["allsvenskan"]);
    assert_eq!(active(date(2026, 6, 21)), vec!["allsvenskan"]);
    assert_eq!(active(date(2026, 8, 14)), vec!["allsvenskan"]);
    assert_eq!(active(date(2026, 8, 15)), vec!["allsvenskan", "serie-a"]);
}

#[test]
fn season_window_requires_both_ends_and_valid_dates() {
    let one = fixture("valid.toml").replace(
        "competition_code = \"SA\"",
        "competition_code = \"SA\"\nseason_start = \"08-22\"",
    );
    assert!(
        matches!(parse_board_config(&one), Err(BoardConfigError::Invalid(m)) if m.contains("together"))
    );
    let bad = fixture("valid.toml").replace(
        "competition_code = \"SA\"",
        "competition_code = \"SA\"\nseason_start = \"13-01\"\nseason_end = \"05-24\"",
    );
    assert!(
        matches!(parse_board_config(&bad), Err(BoardConfigError::Invalid(m)) if m.contains("season_start"))
    );
}

#[test]
fn calendar_is_optional_and_validated() {
    let config = parse_board_config(&fixture("valid.toml")).expect("valid config must parse");
    assert!(config.calendar.is_none());

    let with_calendar = format!(
        "{}\n[calendar]\nical_url_ref = \" CALENDAR_ICAL_URL \"\n",
        fixture("valid.toml")
    );
    let config = parse_board_config(&with_calendar).expect("calendar config must parse");
    let calendar = config.calendar.expect("calendar must be present");
    assert_eq!(calendar.ical_url_ref, "CALENDAR_ICAL_URL");

    let blank = with_calendar.replace("CALENDAR_ICAL_URL", "  ");
    assert!(matches!(
        parse_board_config(&blank),
        Err(BoardConfigError::Invalid(message)) if message.contains("calendar.ical_url_ref")
    ));

    // The service-account fields are gone: a leftover config fails loudly.
    let service_account = format!(
        "{}\n[calendar]\ncalendar_id = \"family@group.calendar.google.com\"\ncredential_ref = \"GOOGLE_SERVICE_ACCOUNT\"\n",
        fixture("valid.toml")
    );
    assert!(matches!(
        parse_board_config(&service_account),
        Err(BoardConfigError::Schema(message)) if message.contains("calendar_id")
    ));
}

#[test]
fn board_toml_rejects_an_unknown_field_instead_of_silently_ignoring_it() {
    let typo = fixture("valid.toml").replace(
        "time_zone = \"Europe/Stockholm\"",
        "time_zone = \"Europe/Stockholm\"\ntiem_zone = \"Europe/Stockholm\"",
    );
    assert!(matches!(
        parse_board_config(&typo),
        Err(BoardConfigError::Schema(message)) if message.contains("tiem_zone")
    ));
}

#[test]
fn rejects_a_blank_competition_id_or_code() {
    let blank_id = fixture("valid.toml").replace("id = \"allsvenskan\"", "id = \"  \"");
    assert!(matches!(
        parse_board_config(&blank_id),
        Err(BoardConfigError::Invalid(message)) if message.contains("competitions[0].id")
    ));

    let blank_code =
        fixture("valid.toml").replace("competition_code = \"ALLSV\"", "competition_code = \"  \"");
    assert!(matches!(
        parse_board_config(&blank_code),
        Err(BoardConfigError::Invalid(message)) if message.contains("competitions[0].competition_code")
    ));
}

#[test]
fn rejects_a_duplicate_competition_id() {
    let duplicate = fixture("valid.toml").replace("id = \"serie-a\"", "id = \"allsvenskan\"");
    assert!(matches!(
        parse_board_config(&duplicate),
        Err(BoardConfigError::Invalid(message))
            if message.contains("competitions[1].id") && message.contains("duplicates")
    ));
}

#[test]
fn season_window_finds_the_pre_season_grace_window_across_a_december_to_january_boundary() {
    // A season starting January 5th needs its 7-day pre-season grace
    // window to reach back into the *previous* December. A loop over
    // only [date.year()-1, date.year()] as the candidate start year
    // misses this: the candidate that covers late December must use
    // date.year()+1 as the season's start year.
    let season = SeasonWindow {
        start: (1, 5),
        end: (5, 24),
    };
    assert!(season.is_active_on(jiff::civil::date(2026, 12, 29)));
    assert!(season.is_active_on(jiff::civil::date(2026, 12, 31)));
    assert!(!season.is_active_on(jiff::civil::date(2026, 12, 28)));
}

#[test]
fn season_window_treats_a_february_29_boundary_as_february_28_in_a_non_leap_year() {
    // 2025 is not a leap year, so a literal Date::new(2025, 2, 29) errors
    // and that candidate year used to be skipped outright, making the
    // whole season window vanish around its own start in any non-leap
    // year.
    let season = SeasonWindow {
        start: (2, 29),
        end: (5, 24),
    };
    assert!(season.is_active_on(jiff::civil::date(2025, 2, 28)));
    assert!(season.is_active_on(jiff::civil::date(2025, 3, 1)));
}

#[test]
fn calendar_ical_url_ref_must_be_a_valid_environment_variable_name() {
    let with_hyphen = format!(
        "{}\n[calendar]\nical_url_ref = \"calendar-ical-url\"\n",
        fixture("valid.toml")
    );
    assert!(matches!(
        parse_board_config(&with_hyphen),
        Err(BoardConfigError::Invalid(message)) if message.contains("calendar.ical_url_ref")
    ));

    let starts_with_digit = with_hyphen.replace("calendar-ical-url", "1_CALENDAR");
    assert!(matches!(
        parse_board_config(&starts_with_digit),
        Err(BoardConfigError::Invalid(message)) if message.contains("calendar.ical_url_ref")
    ));

    // The address itself pasted into board.toml is refused, so it can't be
    // committed by mistake.
    let pasted_url = with_hyphen.replace(
        "calendar-ical-url",
        "https://calendar.google.com/calendar/ical/x/private-y/basic.ics",
    );
    assert!(matches!(
        parse_board_config(&pasted_url),
        Err(BoardConfigError::Invalid(message)) if message.contains("calendar.ical_url_ref")
    ));

    let valid = with_hyphen.replace("calendar-ical-url", "CALENDAR_ICAL_URL");
    assert!(parse_board_config(&valid).is_ok());
}

#[test]
fn ideas_sheet_is_optional_and_validated() {
    let config = parse_board_config(&fixture("valid.toml")).expect("valid config must parse");
    assert!(config.ideas.is_none());

    let with_ideas = format!(
        "{}\n[ideas]\nspreadsheet_id = \" 1R1ZOcCDhs3A3b2urQHbD0O3JLjYmGRG4aQVfSZYEb0w \"\n",
        fixture("valid.toml")
    );
    let ideas = parse_board_config(&with_ideas)
        .expect("ideas config must parse")
        .ideas
        .expect("ideas must be present");
    assert_eq!(
        ideas.spreadsheet_id,
        "1R1ZOcCDhs3A3b2urQHbD0O3JLjYmGRG4aQVfSZYEb0w"
    );

    let pasted_url = with_ideas.replace(
        " 1R1ZOcCDhs3A3b2urQHbD0O3JLjYmGRG4aQVfSZYEb0w ",
        "https://docs.google.com/spreadsheets/d/abc/edit",
    );
    assert!(matches!(
        parse_board_config(&pasted_url),
        Err(BoardConfigError::Invalid(message)) if message.contains("ideas.spreadsheet_id")
    ));
}

#[test]
fn language_defaults_to_swedish_and_rejects_unsupported_values() {
    let base = fixture("valid.toml");
    let language = |line: &str| parse_board_config(&format!("{line}\n{base}"));

    assert_eq!(language("").unwrap().language, Language::Swedish);
    assert_eq!(
        language("language = \"sv\"").unwrap().language,
        Language::Swedish
    );
    assert_eq!(
        language("language = \"en\"").unwrap().language,
        Language::English
    );
    let err = language("language = \"de\"").unwrap_err();
    assert!(matches!(&err, BoardConfigError::Invalid(message) if message.contains("sv or en")));
}
