use crate::atomic_fs;
use dashboard_core::calendar::CalendarCacheSnapshot;
use dashboard_core::departures::DeparturesCacheSnapshot;
use dashboard_core::ideas::IdeasCacheSnapshot;
use dashboard_core::standings::StandingsCacheSnapshot;
use dashboard_core::weather::WeatherCacheSnapshot;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DashboardCache {
    pub weather: Option<WeatherCacheSnapshot>,
    pub departures: DeparturesCacheSnapshot,
    pub standings: StandingsCacheSnapshot,
    /// Absent in caches written before the calendar panel existed.
    #[serde(default)]
    pub calendar: CalendarCacheSnapshot,
    /// Absent in caches written before the ideas panel existed.
    #[serde(default)]
    pub ideas: IdeasCacheSnapshot,
}

pub fn save_cache_atomic(path: &Path, cache: &DashboardCache) -> io::Result<()> {
    let bytes = serde_json::to_vec(cache).map_err(io::Error::other)?;
    atomic_fs::write_bytes_atomic(path, &bytes)
}

pub fn load_cache(path: &Path) -> Option<DashboardCache> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        // A missing file is the expected first-boot state, not worth
        // logging; any other read failure (permissions, a damaged
        // filesystem) silently cold-booting the dashboard is not.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return None,
        Err(error) => {
            crate::log_warn!("cache read failed for {}: {error}", path.display());
            return None;
        }
    };
    match serde_json::from_slice(&bytes) {
        Ok(cache) => Some(cache),
        Err(error) => {
            crate::log_warn!(
                "cache at {} is corrupt, starting cold: {error}",
                path.display()
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dashboard_core::board_config::{Station, TransitMode};
    use dashboard_core::calendar::{
        CALENDAR_STALE_AFTER, CalendarEvent, CalendarPanelState, CalendarStore, EventWhen,
    };
    use dashboard_core::departures::{
        DEPARTURES_STALE_AFTER, DeparturesBoard, DeparturesPanelState, RawDeparture, RawDeviation,
    };
    use dashboard_core::standings::{
        STANDINGS_STALE_AFTER, StandingsBoard, StandingsPanelState, StandingsRow,
    };
    use dashboard_core::weather::{
        WEATHER_STALE_AFTER, WeatherPanelState, WeatherReading, WeatherSnapshotStore,
    };
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use time::{Duration, OffsetDateTime};

    static CACHE_TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn unique_cache_path(label: &str) -> PathBuf {
        let id = CACHE_TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "pi-dashboard-cache-test-{label}-{}-{id}.json",
            std::process::id()
        ))
    }

    fn base_time() -> OffsetDateTime {
        OffsetDateTime::from_unix_timestamp(1_795_550_400).expect("valid timestamp")
    }

    fn sample_station() -> Station {
        Station {
            site_id: 9324,
            name: "Duvbo".to_string(),
            mode: TransitMode::Metro,
            walk_time_min: 10,
            direction: "stockholm".to_string(),
        }
    }

    fn populate_stores(
        now: OffsetDateTime,
    ) -> (
        WeatherSnapshotStore,
        DeparturesBoard,
        StandingsBoard,
        CalendarStore,
    ) {
        let mut weather = WeatherSnapshotStore::new();
        weather.record_success(WeatherReading {
            temp_c: 4.5,
            precip_probability_pct: 30,
            precip_kind: dashboard_core::weather::PrecipKind::Rain,
            day_rain: None,
            humidity_pct: None,
            observed_at: now,
        });

        let mut departures = DeparturesBoard::new();
        departures.record_departures_success(
            9324,
            vec![RawDeparture {
                destination: "Kungsträdgården".to_string(),
                direction: Some("Kungsträdgården".to_string()),
                transport_mode: TransitMode::Metro,
                line_designation: "10".to_string(),
                scheduled: now + Duration::hours(4),
                expected: Some(now + Duration::hours(4)),
            }],
            now,
        );
        departures.record_deviations_success_at(
            9324,
            vec![RawDeviation {
                deviation_case_id: 42,
                header: "Minor delay".to_string(),
                publish_from: Some(now - Duration::minutes(5)),
                publish_upto: Some(now + Duration::hours(1)),
                affected_modes: vec![TransitMode::Metro],
            }],
            now,
        );

        let mut standings = StandingsBoard::new();
        standings.record_success(
            "serie-a",
            vec![StandingsRow {
                competition: "Serie A".to_string(),
                season: "2026/2027".to_string(),
                position: 1,
                team: "Internazionale".to_string(),
                played: 12,
                goal_difference: 15,
                points: 30,
            }],
            now,
        );

        let mut calendar = CalendarStore::new();
        calendar.record_success(
            vec![CalendarEvent {
                event_id: "evt".to_string(),
                title: "Tandläkare".to_string(),
                when: EventWhen::Timed {
                    start: now + Duration::hours(5),
                    end: now + Duration::hours(6),
                },
            }],
            now,
        );

        (weather, departures, standings, calendar)
    }

    #[test]
    fn save_and_load_cache_round_trips_all_four_snapshots() {
        let path = unique_cache_path("roundtrip");
        let now = base_time();
        let (weather, departures, standings, calendar) = populate_stores(now);

        let original = DashboardCache {
            weather: weather.export_snapshot(),
            departures: departures.export_snapshot(),
            standings: standings.export_snapshot(),
            calendar: calendar.export_snapshot(),
            ideas: Default::default(),
        };

        save_cache_atomic(&path, &original).expect("cache save must succeed");
        let loaded = load_cache(&path).expect("cache load must succeed");
        assert_eq!(loaded, original);

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_cache_written_before_the_calendar_panel_still_loads() {
        let path = unique_cache_path("legacy");
        let now = base_time();
        let (weather, departures, standings, _) = populate_stores(now);
        let cache = DashboardCache {
            weather: weather.export_snapshot(),
            departures: departures.export_snapshot(),
            standings: standings.export_snapshot(),
            calendar: Default::default(),
            ideas: Default::default(),
        };
        let mut json: serde_json::Value = serde_json::to_value(&cache).expect("serializes");
        json.as_object_mut().expect("object").remove("calendar");
        json.as_object_mut().expect("object").remove("ideas");
        std::fs::write(&path, serde_json::to_vec(&json).expect("serializes")).expect("writes");

        let loaded = load_cache(&path).expect("legacy cache must load");
        assert_eq!(loaded.calendar, Default::default());
        assert_eq!(loaded.ideas, Default::default());

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn cold_boot_hydration_preserves_fresh_and_stale_states_across_all_stores() {
        let path = unique_cache_path("hydration");
        let fetched_at = base_time();
        let (weather, departures, standings, calendar) = populate_stores(fetched_at);

        let cache = DashboardCache {
            weather: weather.export_snapshot(),
            departures: departures.export_snapshot(),
            standings: standings.export_snapshot(),
            calendar: calendar.export_snapshot(),
            ideas: Default::default(),
        };
        save_cache_atomic(&path, &cache).expect("cache save must succeed");

        let loaded = load_cache(&path).expect("cache load must succeed");

        let mut restored_weather = WeatherSnapshotStore::new();
        if let Some(snapshot) = loaded.weather {
            restored_weather.restore_snapshot(snapshot);
        }
        let mut restored_departures = DeparturesBoard::new();
        restored_departures.restore_snapshot(loaded.departures);
        let mut restored_standings = StandingsBoard::new();
        restored_standings.restore_snapshot(loaded.standings);
        let mut restored_calendar = CalendarStore::new();
        restored_calendar.restore_snapshot(loaded.calendar);

        let fresh_now = fetched_at + Duration::seconds(30);
        let station = sample_station();
        assert!(matches!(
            restored_weather.state(fresh_now),
            WeatherPanelState::Fresh { .. }
        ));
        assert!(matches!(
            restored_departures.station_state(&station, fresh_now),
            DeparturesPanelState::Fresh(_)
        ));
        assert!(matches!(
            restored_standings.competition_state("serie-a", fresh_now),
            StandingsPanelState::Fresh(_)
        ));

        assert!(matches!(
            restored_calendar.state(fresh_now),
            CalendarPanelState::Fresh(events) if events.len() == 1
        ));

        let weather_stale_now = fetched_at + WEATHER_STALE_AFTER + Duration::minutes(1);
        assert!(matches!(
            restored_weather.state(weather_stale_now),
            WeatherPanelState::Stale { .. }
        ));
        let departures_stale_now = fetched_at + DEPARTURES_STALE_AFTER + Duration::minutes(1);
        assert!(matches!(
            restored_departures.station_state(&station, departures_stale_now),
            DeparturesPanelState::Stale { .. }
        ));
        let standings_stale_now = fetched_at + STANDINGS_STALE_AFTER + Duration::minutes(1);
        assert!(matches!(
            restored_standings.competition_state("serie-a", standings_stale_now),
            StandingsPanelState::Stale { .. }
        ));

        let calendar_stale_now = fetched_at + CALENDAR_STALE_AFTER + Duration::minutes(1);
        assert!(matches!(
            restored_calendar.state(calendar_stale_now),
            CalendarPanelState::Stale { .. }
        ));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn load_cache_returns_none_for_missing_file() {
        let path = unique_cache_path("missing");
        assert!(load_cache(&path).is_none());
    }

    #[test]
    fn load_cache_returns_none_for_corrupt_json() {
        let path = unique_cache_path("corrupt");
        std::fs::write(&path, b"{not valid json").expect("fixture write must succeed");
        assert!(load_cache(&path).is_none());
        let _ = std::fs::remove_file(&path);
    }
}
