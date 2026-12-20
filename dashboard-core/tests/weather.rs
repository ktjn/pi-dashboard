use dashboard_core::clock::local_clock;
use dashboard_core::weather::{
    DayRain, FixtureWeatherSource, PrecipKind, RAIN_TODAY_THRESHOLD_PCT, RainOutlook,
    WEATHER_STALE_AFTER, WeatherCacheSnapshot, WeatherFetchError, WeatherPanelState,
    WeatherReading, WeatherSnapshotStore, WeatherSource, parse_open_meteo_response, rain_outlook,
    todays_rain,
};
use time::macros::datetime;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!("tests/fixtures/{name}")).expect("fixture must exist")
}

#[test]
fn parses_current_temperature_and_next_hour_precipitation_probability() {
    let reading = parse_open_meteo_response(&fixture("weather_current.json"))
        .expect("valid response must parse");

    assert_eq!(reading.temp_c, 0.5);
    assert_eq!(reading.precip_probability_pct, 35);
    assert_eq!(reading.observed_at, datetime!(2026-11-24 20:00:00 UTC));
}

#[test]
fn falls_back_to_last_hourly_entry_when_no_later_entry_exists() {
    let reading = parse_open_meteo_response(&fixture("weather_last_hour_only.json"))
        .expect("valid response must parse");

    assert_eq!(reading.precip_probability_pct, 10);
}

#[test]
fn skips_a_null_hourly_slot_instead_of_failing_the_whole_response() {
    let json = r#"{
        "current": {"time": "2026-11-24T20:00", "temperature_2m": 0.5},
        "hourly": {
            "time": ["2026-11-24T20:00", "2026-11-24T21:00", "2026-11-24T22:00"],
            "precipitation_probability": [10, null, 55]
        }
    }"#;
    let reading = parse_open_meteo_response(json).expect("a null slot must not fail parsing");
    assert_eq!(reading.precip_probability_pct, 55);
}

#[test]
fn falls_back_to_the_last_non_null_hourly_value_when_every_later_slot_is_null() {
    let json = r#"{
        "current": {"time": "2026-11-24T20:00", "temperature_2m": 0.5},
        "hourly": {
            "time": ["2026-11-24T20:00", "2026-11-24T21:00", "2026-11-24T22:00"],
            "precipitation_probability": [10, null, null]
        }
    }"#;
    let reading = parse_open_meteo_response(json).expect("must fall back to the last known value");
    assert_eq!(reading.precip_probability_pct, 10);
}

#[test]
fn rejects_malformed_json() {
    let error = parse_open_meteo_response("{not json").unwrap_err();
    assert!(matches!(error, WeatherFetchError::InvalidJson(_)));
}

#[test]
fn rejects_response_with_empty_hourly_data() {
    let error = parse_open_meteo_response(&fixture("weather_empty_hourly.json")).unwrap_err();
    assert!(matches!(error, WeatherFetchError::MissingData(_)));
}

#[test]
fn rejects_out_of_range_precipitation_probability() {
    let error =
        parse_open_meteo_response(&fixture("weather_out_of_range_probability.json")).unwrap_err();
    assert!(matches!(error, WeatherFetchError::MissingData(_)));
}

#[test]
fn panel_is_unavailable_before_any_successful_fetch() {
    let store = WeatherSnapshotStore::new();
    let state = store.state(datetime!(2026-11-24 20:00:00 UTC));
    assert_eq!(state, WeatherPanelState::Unavailable);
}

#[test]
fn panel_is_fresh_immediately_after_a_successful_fetch() {
    let mut store = WeatherSnapshotStore::new();
    let reading = WeatherReading {
        temp_c: 1.0,
        precip_probability_pct: 20,
        precip_kind: PrecipKind::Rain,
        day_rain: None,
        humidity_pct: None,
        observed_at: datetime!(2026-11-24 20:00:00 UTC),
    };
    store.record_success(reading);

    assert_eq!(
        store.state(reading.observed_at),
        WeatherPanelState::Fresh {
            reading,
            age: time::Duration::ZERO,
        }
    );
}

#[test]
fn a_backward_clock_step_never_reports_a_negative_age() {
    let mut store = WeatherSnapshotStore::new();
    let reading = WeatherReading {
        temp_c: 1.0,
        precip_probability_pct: 20,
        precip_kind: PrecipKind::Rain,
        day_rain: None,
        humidity_pct: None,
        observed_at: datetime!(2026-11-24 20:00:00 UTC),
    };
    store.record_success(reading);

    let now = datetime!(2026-11-24 19:58:00 UTC);

    match store.state(now) {
        WeatherPanelState::Fresh { age, .. } => assert_eq!(age, time::Duration::ZERO),
        other => panic!("expected Fresh, got {other:?}"),
    }
}

#[test]
fn panel_becomes_stale_once_the_reading_exceeds_the_staleness_threshold() {
    let mut store = WeatherSnapshotStore::new();
    let reading = WeatherReading {
        temp_c: 1.0,
        precip_probability_pct: 20,
        precip_kind: PrecipKind::Rain,
        day_rain: None,
        humidity_pct: None,
        observed_at: datetime!(2026-11-24 20:00:00 UTC),
    };
    store.record_success(reading);

    let now = reading.observed_at + WEATHER_STALE_AFTER + time::Duration::seconds(1);

    assert_eq!(
        store.state(now),
        WeatherPanelState::Stale {
            reading,
            age: now - reading.observed_at,
        }
    );
}

#[test]
fn clock_keeps_advancing_through_an_hour_boundary_while_the_weather_endpoint_is_offline() {
    // A prior successful fetch is cached...
    let mut store = WeatherSnapshotStore::new();
    let reading = WeatherReading {
        temp_c: -2.0,
        precip_probability_pct: 5,
        precip_kind: PrecipKind::Rain,
        day_rain: None,
        humidity_pct: None,
        observed_at: datetime!(2026-11-24 23:50:00 UTC),
    };
    store.record_success(reading);

    // ...and the weather endpoint is now offline.
    let mut offline_source = FixtureWeatherSource::new(vec![Err(WeatherFetchError::MissingData(
        "endpoint offline".to_string(),
    ))]);
    let fetch_result = offline_source.fetch();
    assert!(
        fetch_result.is_err(),
        "weather endpoint must be offline for this test"
    );

    let before_boundary = datetime!(2026-11-24 23:59:58 UTC);
    let after_boundary = datetime!(2026-11-25 00:00:02 UTC);

    let clock_before = local_clock("UTC", before_boundary).expect("UTC must resolve");
    let clock_after = local_clock("UTC", after_boundary).expect("UTC must resolve");

    assert_eq!(clock_before.hour, 23);
    assert_eq!(clock_before.minute, 59);
    assert_eq!(clock_after.hour, 0);
    assert_eq!(clock_after.day, 25);

    // The weather panel still shows the last known reading, consistently,
    // on both sides of the hour boundary - never Unavailable just because
    // the clock ticked over.
    for now in [before_boundary, after_boundary] {
        match store.state(now) {
            WeatherPanelState::Fresh { reading: r, .. }
            | WeatherPanelState::Stale { reading: r, .. } => {
                assert_eq!(r, reading);
            }
            WeatherPanelState::Unavailable => {
                panic!("expected the cached reading to still be shown while offline")
            }
        }
    }
}

#[test]
fn fixture_weather_source_replays_configured_responses_then_repeats_the_last_one() {
    let first = WeatherReading {
        temp_c: 3.0,
        precip_probability_pct: 10,
        precip_kind: PrecipKind::Rain,
        day_rain: None,
        humidity_pct: None,
        observed_at: datetime!(2026-11-24 20:00:00 UTC),
    };
    let second = WeatherReading {
        temp_c: 4.0,
        precip_probability_pct: 15,
        precip_kind: PrecipKind::Rain,
        day_rain: None,
        humidity_pct: None,
        observed_at: datetime!(2026-11-24 21:00:00 UTC),
    };
    let mut source = FixtureWeatherSource::new(vec![Ok(first), Ok(second)]);

    assert_eq!(source.fetch().unwrap(), first);
    assert_eq!(source.fetch().unwrap(), second);
    assert_eq!(source.fetch().unwrap(), second);
}

#[test]
fn fixture_weather_source_can_simulate_a_failing_fetch() {
    let mut source = FixtureWeatherSource::new(vec![Err(WeatherFetchError::MissingData(
        "endpoint offline".to_string(),
    ))]);

    let error = source.fetch().unwrap_err();
    assert!(matches!(error, WeatherFetchError::MissingData(_)));
}

#[test]
fn export_snapshot_is_none_before_any_successful_fetch() {
    let store = WeatherSnapshotStore::new();
    assert_eq!(store.export_snapshot(), None);
}

#[test]
fn snapshot_round_trips_through_json_preserving_fresh_and_stale_age() {
    let mut store = WeatherSnapshotStore::new();
    let observed_at = datetime!(2026-11-24 20:00:00 UTC);
    let reading = WeatherReading {
        temp_c: 2.5,
        precip_probability_pct: 40,
        precip_kind: PrecipKind::Rain,
        day_rain: None,
        humidity_pct: None,
        observed_at,
    };
    store.record_success(reading);

    let exported = store.export_snapshot().expect("snapshot must exist");
    let json = serde_json::to_string(&exported).expect("must serialize");
    let decoded: WeatherCacheSnapshot = serde_json::from_str(&json).expect("must deserialize");

    let mut restored = WeatherSnapshotStore::new();
    restored.restore_snapshot(decoded);

    let fresh_now = observed_at + time::Duration::minutes(5);
    assert_eq!(
        restored.state(fresh_now),
        WeatherPanelState::Fresh {
            reading,
            age: time::Duration::minutes(5),
        }
    );

    let stale_now = observed_at + WEATHER_STALE_AFTER + time::Duration::seconds(1);
    assert_eq!(
        restored.state(stale_now),
        WeatherPanelState::Stale {
            reading,
            age: stale_now - observed_at,
        }
    );
}

fn today_reading(day_rain: Option<(time::Date, u8)>) -> WeatherReading {
    WeatherReading {
        temp_c: 1.0,
        precip_probability_pct: 10,
        precip_kind: PrecipKind::Rain,
        day_rain: day_rain.map(|(date, max_probability_pct)| DayRain {
            date,
            max_probability_pct,
            kind: PrecipKind::Rain,
            hourly_pct: [None; 24],
            daytime_temp_c: None,
        }),
        humidity_pct: None,
        observed_at: datetime!(2026-11-24 12:00:00 UTC),
    }
}

fn fresh(reading: WeatherReading) -> WeatherPanelState {
    WeatherPanelState::Fresh {
        reading,
        age: time::Duration::minutes(1),
    }
}

fn clock_on(day: u8) -> dashboard_core::clock::LocalClock {
    dashboard_core::clock::LocalClock {
        year: 2026,
        month: 11,
        day,
        hour: 9,
        minute: 0,
        second: 0,
    }
}

#[test]
fn parses_the_daily_peak_for_the_local_day_of_the_reading() {
    let reading = parse_open_meteo_response(&fixture("weather_daily_local_tz.json"))
        .expect("valid response must parse");

    // 00:30 local (UTC+1) is 23:30 UTC the previous day; the daily value
    // belongs to the local date, not the UTC one.
    assert_eq!(reading.observed_at, datetime!(2026-11-24 23:30:00 UTC));
    assert_eq!(
        reading.day_rain,
        Some(DayRain {
            date: time::macros::date!(2026 - 11 - 25),
            max_probability_pct: 65,
            kind: PrecipKind::Rain,
            hourly_pct: {
                let mut hours = [None; 24];
                hours[0] = Some(10);
                hours[1] = Some(20);
                hours
            },
            daytime_temp_c: None,
        })
    );
}

#[test]
fn a_response_without_daily_data_still_yields_a_reading() {
    let reading = parse_open_meteo_response(&fixture("weather_current.json"))
        .expect("valid response must parse");
    assert_eq!(reading.day_rain, None);
}

#[test]
fn an_unusable_daily_value_drops_only_the_indicator() {
    for daily in [
        r#""daily": {"time": ["2026-11-24"], "precipitation_probability_max": [null]}"#,
        r#""daily": {"time": ["2026-11-24"], "precipitation_probability_max": [140]}"#,
        r#""daily": {"time": ["2026-11-25"], "precipitation_probability_max": [80]}"#,
        r#""daily": {"time": [], "precipitation_probability_max": []}"#,
    ] {
        let json = format!(
            r#"{{
                "current": {{"time": "2026-11-24T20:00", "temperature_2m": 0.5}},
                "hourly": {{"time": ["2026-11-24T21:00"], "precipitation_probability": [35]}},
                {daily}
            }}"#
        );
        let reading = parse_open_meteo_response(&json).expect("temperature must survive");
        assert_eq!(reading.temp_c, 0.5, "{daily}");
        assert_eq!(reading.day_rain, None, "{daily}");
    }
}

#[test]
fn rain_outlook_flips_to_rain_at_the_threshold() {
    let day = time::macros::date!(2026 - 11 - 24);
    let outlook = |pct| rain_outlook(&fresh(today_reading(Some((day, pct)))), &clock_on(24));

    assert_eq!(
        outlook(RAIN_TODAY_THRESHOLD_PCT - 1),
        RainOutlook::Dry(RAIN_TODAY_THRESHOLD_PCT - 1)
    );
    assert_eq!(
        outlook(RAIN_TODAY_THRESHOLD_PCT),
        RainOutlook::Wet(PrecipKind::Rain, RAIN_TODAY_THRESHOLD_PCT)
    );
    assert_eq!(outlook(0), RainOutlook::Dry(0));
    assert_eq!(outlook(100), RainOutlook::Wet(PrecipKind::Rain, 100));
}

#[test]
fn rain_outlook_is_unknown_without_data_or_for_another_day() {
    let day = time::macros::date!(2026 - 11 - 24);
    assert_eq!(
        rain_outlook(&WeatherPanelState::Unavailable, &clock_on(24)),
        RainOutlook::Unknown
    );
    assert_eq!(
        rain_outlook(&fresh(today_reading(None)), &clock_on(24)),
        RainOutlook::Unknown
    );
    // A reading carried past midnight must not report yesterday's verdict.
    assert_eq!(
        rain_outlook(&fresh(today_reading(Some((day, 90)))), &clock_on(25)),
        RainOutlook::Unknown
    );
}

#[test]
fn a_stale_reading_from_today_still_shows_todays_outlook() {
    let day = time::macros::date!(2026 - 11 - 24);
    let stale = WeatherPanelState::Stale {
        reading: today_reading(Some((day, 80))),
        age: time::Duration::minutes(45),
    };
    assert_eq!(
        rain_outlook(&stale, &clock_on(24)),
        RainOutlook::Wet(PrecipKind::Rain, 80)
    );
}

#[test]
fn snapshot_preserves_the_day_rain_and_reads_caches_written_before_it_existed() {
    let day = time::macros::date!(2026 - 11 - 24);
    let mut store = WeatherSnapshotStore::new();
    store.record_success(today_reading(Some((day, 60))));
    let json = serde_json::to_string(&store.export_snapshot().unwrap()).unwrap();
    let mut restored = WeatherSnapshotStore::new();
    restored.restore_snapshot(serde_json::from_str(&json).unwrap());
    assert_eq!(
        rain_outlook(
            &restored.state(datetime!(2026-11-24 12:05:00 UTC)),
            &clock_on(24)
        ),
        RainOutlook::Wet(PrecipKind::Rain, 60)
    );

    let legacy = r#"{"temp_c":1.0,"precip_probability_pct":10,"observed_at_unix":1795000000}"#;
    let snapshot: WeatherCacheSnapshot = serde_json::from_str(legacy).expect("legacy cache parses");
    let mut legacy_store = WeatherSnapshotStore::new();
    legacy_store.restore_snapshot(snapshot);
    assert_eq!(
        rain_outlook(
            &legacy_store.state(datetime!(2026-11-24 12:05:00 UTC)),
            &clock_on(24)
        ),
        RainOutlook::Unknown
    );
}

fn response_with_humidity(value: &str) -> String {
    format!(
        r#"{{
            "current": {{"time": "2026-11-24T20:00", "temperature_2m": 0.5, "relative_humidity_2m": {value}}},
            "hourly": {{"time": ["2026-11-24T21:00"], "precipitation_probability": [35]}}
        }}"#
    )
}

#[test]
fn parses_current_relative_humidity_rounded_to_a_whole_percent() {
    let reading = parse_open_meteo_response(&response_with_humidity("81.6"))
        .expect("valid response must parse");
    assert_eq!(reading.humidity_pct, Some(82));
    let reading =
        parse_open_meteo_response(&response_with_humidity("0")).expect("zero is a valid humidity");
    assert_eq!(reading.humidity_pct, Some(0));
}

#[test]
fn missing_null_or_out_of_range_humidity_drops_only_humidity() {
    for value in ["null", "140", "-3"] {
        let reading = parse_open_meteo_response(&response_with_humidity(value))
            .expect("temperature must survive");
        assert_eq!(reading.temp_c, 0.5, "{value}");
        assert_eq!(reading.humidity_pct, None, "{value}");
    }
    let reading = parse_open_meteo_response(&fixture("weather_current.json"))
        .expect("valid response must parse");
    assert_eq!(reading.humidity_pct, None);
}

#[test]
fn snapshot_preserves_humidity_and_reads_caches_written_before_it_existed() {
    let mut store = WeatherSnapshotStore::new();
    store.record_success(WeatherReading {
        humidity_pct: Some(77),
        ..today_reading(None)
    });
    let json = serde_json::to_string(&store.export_snapshot().unwrap()).unwrap();
    let mut restored = WeatherSnapshotStore::new();
    restored.restore_snapshot(serde_json::from_str(&json).unwrap());
    match restored.state(datetime!(2026-11-24 12:05:00 UTC)) {
        WeatherPanelState::Fresh { reading, .. } => assert_eq!(reading.humidity_pct, Some(77)),
        other => panic!("expected a fresh reading, got {other:?}"),
    }

    let legacy = r#"{"temp_c":1.0,"precip_probability_pct":10,"observed_at_unix":1795000000}"#;
    let snapshot: WeatherCacheSnapshot = serde_json::from_str(legacy).expect("legacy cache parses");
    assert_eq!(snapshot.humidity_pct, None);
}

#[test]
fn hourly_strip_holds_only_todays_hours_and_skips_unusable_slots() {
    let json = r#"{
        "utc_offset_seconds": 7200,
        "current": {"time": "2026-06-21T23:30", "temperature_2m": 15.0},
        "hourly": {
            "time": ["2026-06-21T22:00", "2026-06-21T23:00", "2026-06-22T00:00", "2026-06-21T21:00", "2026-06-21T20:00"],
            "precipitation_probability": [40, 90, 100, null, 130]
        },
        "daily": {"time": ["2026-06-21", "2026-06-22"], "precipitation_probability_max": [90, 100]}
    }"#;
    let reading = parse_open_meteo_response(json).expect("valid response must parse");
    let day = reading.day_rain.expect("daily value present");
    assert_eq!(day.max_probability_pct, 90);
    assert_eq!(day.hourly_pct[22], Some(40));
    assert_eq!(day.hourly_pct[23], Some(90));
    // Tomorrow's 00:00 must not land on today's slot 0; a null and an
    // out-of-range slot stay empty.
    assert_eq!(day.hourly_pct[0], None);
    assert_eq!(day.hourly_pct[21], None);
    assert_eq!(day.hourly_pct[20], None);
    // The next-hour reading still crosses midnight into tomorrow.
    assert_eq!(reading.precip_probability_pct, 100);
}

#[test]
fn todays_rain_is_only_returned_for_the_local_day_it_was_forecast_for() {
    let day = time::macros::date!(2026 - 11 - 24);
    let state = fresh(today_reading(Some((day, 60))));
    assert_eq!(
        todays_rain(&state, &clock_on(24)).map(|d| d.date),
        Some(day)
    );
    assert_eq!(todays_rain(&state, &clock_on(25)), None);
    assert_eq!(
        todays_rain(&WeatherPanelState::Unavailable, &clock_on(24)),
        None
    );
}

#[test]
fn snapshot_preserves_the_hourly_strip() {
    let day = time::macros::date!(2026 - 11 - 24);
    let mut reading = today_reading(Some((day, 60)));
    let mut hours = [None; 24];
    hours[9] = Some(55);
    hours[10] = Some(0);
    reading.day_rain = reading.day_rain.map(|d| DayRain {
        hourly_pct: hours,
        ..d
    });
    let mut store = WeatherSnapshotStore::new();
    store.record_success(reading);
    let json = serde_json::to_string(&store.export_snapshot().unwrap()).unwrap();
    let mut restored = WeatherSnapshotStore::new();
    restored.restore_snapshot(serde_json::from_str(&json).unwrap());
    let state = restored.state(datetime!(2026-11-24 12:05:00 UTC));
    assert_eq!(
        todays_rain(&state, &clock_on(24)).map(|d| d.hourly_pct),
        Some(hours)
    );
}

#[test]
fn wmo_codes_map_snow_to_snow_and_liquid_to_rain() {
    for code in [71, 73, 75, 77, 85, 86] {
        assert_eq!(
            PrecipKind::from_wmo_code(code),
            Some(PrecipKind::Snow),
            "{code}"
        );
    }
    for code in [
        51, 53, 55, 56, 57, 61, 63, 65, 66, 67, 80, 81, 82, 95, 96, 99,
    ] {
        assert_eq!(
            PrecipKind::from_wmo_code(code),
            Some(PrecipKind::Rain),
            "{code}"
        );
    }
    for code in [0, 1, 2, 3, 45, 48, -1, 100] {
        assert_eq!(PrecipKind::from_wmo_code(code), None, "{code}");
    }
}

fn response_with_codes(probabilities: &str, codes: &str) -> String {
    format!(
        r#"{{
            "current": {{"time": "2026-12-10T07:30", "temperature_2m": -1.0}},
            "hourly": {{
                "time": ["2026-12-10T07:00", "2026-12-10T08:00", "2026-12-10T09:00", "2026-12-10T10:00"],
                "precipitation_probability": {probabilities},
                "weather_code": {codes}
            }},
            "daily": {{"time": ["2026-12-10"], "precipitation_probability_max": [95]}}
        }}"#
    )
}

#[test]
fn a_snowy_forecast_reads_as_snow_not_rain() {
    let reading =
        parse_open_meteo_response(&response_with_codes("[90, 95, 80, 40]", "[73, 75, 71, 3]"))
            .expect("valid response must parse");
    assert_eq!(reading.precip_kind, PrecipKind::Snow);
    assert_eq!(reading.day_rain.map(|d| d.kind), Some(PrecipKind::Snow));
    let state = fresh(reading);
    let clock = dashboard_core::clock::LocalClock {
        year: 2026,
        month: 12,
        day: 10,
        hour: 7,
        minute: 30,
        second: 0,
    };
    assert_eq!(
        rain_outlook(&state, &clock),
        RainOutlook::Wet(PrecipKind::Snow, 95)
    );
}

#[test]
fn the_day_kind_is_the_probability_weighted_majority_of_precipitating_hours() {
    // A likely snowy morning outweighs an unlikely rainy hour; the next
    // hour (08:00) itself is rain-coded and is reported as rain.
    let reading =
        parse_open_meteo_response(&response_with_codes("[90, 20, 90, 0]", "[71, 61, 73, 0]"))
            .unwrap();
    assert_eq!(reading.day_rain.map(|d| d.kind), Some(PrecipKind::Snow));
    assert_eq!(reading.precip_kind, PrecipKind::Rain);

    let reading =
        parse_open_meteo_response(&response_with_codes("[30, 90, 90, 0]", "[71, 63, 80, 0]"))
            .unwrap();
    assert_eq!(reading.day_rain.map(|d| d.kind), Some(PrecipKind::Rain));
}

#[test]
fn a_dry_coded_next_hour_takes_todays_kind_and_missing_codes_read_as_rain() {
    let reading =
        parse_open_meteo_response(&response_with_codes("[90, 10, 90, 0]", "[73, 3, 75, 0]"))
            .unwrap();
    assert_eq!(reading.precip_kind, PrecipKind::Snow);

    let reading =
        parse_open_meteo_response(&response_with_codes("[90, 10, 90, 0]", "[73, null]")).unwrap();
    assert_eq!(reading.precip_kind, PrecipKind::Snow);

    let reading = parse_open_meteo_response(&fixture("weather_current.json")).unwrap();
    assert_eq!(reading.precip_kind, PrecipKind::Rain);
}

#[test]
fn snapshot_preserves_the_precipitation_kind_and_reads_caches_written_before_it_existed() {
    let reading =
        parse_open_meteo_response(&response_with_codes("[90, 95, 80, 40]", "[73, 75, 71, 3]"))
            .unwrap();
    let mut store = WeatherSnapshotStore::new();
    store.record_success(reading);
    let json = serde_json::to_string(&store.export_snapshot().unwrap()).unwrap();
    let mut restored = WeatherSnapshotStore::new();
    restored.restore_snapshot(serde_json::from_str(&json).unwrap());
    match restored.state(datetime!(2026-12-10 06:35:00 UTC)) {
        WeatherPanelState::Fresh { reading, .. } => {
            assert_eq!(reading.precip_kind, PrecipKind::Snow);
            assert_eq!(reading.day_rain.map(|d| d.kind), Some(PrecipKind::Snow));
        }
        other => panic!("expected a fresh reading, got {other:?}"),
    }

    let legacy = r#"{"temp_c":1.0,"precip_probability_pct":10,"observed_at_unix":1795000000}"#;
    let snapshot: WeatherCacheSnapshot = serde_json::from_str(legacy).expect("legacy cache parses");
    assert_eq!(snapshot.precip_kind, PrecipKind::Rain);
    assert_eq!(snapshot.day_rain_kind, PrecipKind::Rain);
}

#[test]
fn liquid_codes_at_or_below_one_degree_read_as_snow_except_freezing_rain() {
    use dashboard_core::weather::SNOW_AT_OR_BELOW_C;
    let at = PrecipKind::from_wmo_code_at;
    for code in [51, 53, 55, 61, 63, 65, 80, 81, 82, 95] {
        assert_eq!(
            at(code, Some(SNOW_AT_OR_BELOW_C)),
            Some(PrecipKind::Snow),
            "{code}"
        );
        assert_eq!(at(code, Some(0.4)), Some(PrecipKind::Snow), "{code}");
        assert_eq!(at(code, Some(1.1)), Some(PrecipKind::Rain), "{code}");
        assert_eq!(at(code, None), Some(PrecipKind::Rain), "{code}");
    }
    for code in [56, 57, 66, 67] {
        assert_eq!(at(code, Some(-2.0)), Some(PrecipKind::Rain), "{code}");
    }
    assert_eq!(at(73, Some(3.0)), Some(PrecipKind::Snow));
    assert_eq!(at(3, Some(-5.0)), None);
}

#[test]
fn wet_snow_coded_as_drizzle_by_met_nordic_reads_as_snow() {
    // Open-Meteo's default model for Stockholm on 2026-12-10 08:45, while
    // it was snowing: drizzle/rain codes at +0.4..+0.8 °C until 11:00.
    let reading = parse_open_meteo_response(&fixture("weather_metno_wet_snow.json"))
        .expect("valid response must parse");
    assert_eq!(reading.precip_kind, PrecipKind::Snow);
    assert_eq!(reading.day_rain.map(|d| d.kind), Some(PrecipKind::Snow));
}

#[test]
fn rain_codes_above_one_degree_stay_rain() {
    let json = r#"{
        "current": {"time": "2026-12-10T07:30", "temperature_2m": 3.0},
        "hourly": {
            "time": ["2026-12-10T07:00", "2026-12-10T08:00"],
            "precipitation_probability": [90, 90],
            "weather_code": [61, 63],
            "temperature_2m": [2.8, 3.1]
        },
        "daily": {"time": ["2026-12-10"], "precipitation_probability_max": [90]}
    }"#;
    let reading = parse_open_meteo_response(json).unwrap();
    assert_eq!(reading.precip_kind, PrecipKind::Rain);
    assert_eq!(reading.day_rain.map(|d| d.kind), Some(PrecipKind::Rain));
}

#[test]
fn daytime_temperature_range_covers_only_todays_local_daytime_hours() {
    let mut times = Vec::new();
    let mut temps = Vec::new();
    for day in ["2026-12-20", "2026-12-21"] {
        for hour in 0..24 {
            times.push(format!("{day}T{hour:02}:00"));
            // Cold nights, mild 14:00; tomorrow much warmer.
            let base = if day == "2026-12-20" { 0.0 } else { 10.0 };
            temps.push(base - (f64::from(hour) - 14.0).abs());
        }
    }
    let json = serde_json::json!({
        "utc_offset_seconds": 3600,
        "current": { "time": "2026-12-20T08:00", "temperature_2m": -6.0 },
        "hourly": {
            "time": times,
            "precipitation_probability": vec![0; 48],
            "temperature_2m": temps,
        },
        "daily": { "time": ["2026-12-20"], "precipitation_probability_max": [5] }
    })
    .to_string();
    let reading = parse_open_meteo_response(&json).expect("valid response must parse");
    let day = reading.day_rain.expect("today's daily value");
    // 10:00 is -4, 14:00 is 0, 18:00 is -4; the -14 midnight is ignored.
    assert_eq!(day.daytime_temp_c, Some((-4.0, 0.0)));

    let mut store = WeatherSnapshotStore::new();
    store.record_success(reading);
    let mut restored = WeatherSnapshotStore::new();
    restored.restore_snapshot(store.export_snapshot().expect("snapshot"));
    assert_eq!(
        restored
            .export_snapshot()
            .and_then(|s| s.day_temp_min_c.zip(s.day_temp_max_c)),
        Some((-4.0, 0.0))
    );
}
