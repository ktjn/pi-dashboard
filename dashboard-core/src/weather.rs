use serde::{Deserialize, Serialize};
use std::fmt;
use time::macros::format_description;
use time::{Date, Duration, OffsetDateTime, PrimitiveDateTime};

use crate::clock::LocalClock;

pub const WEATHER_STALE_AFTER: Duration = Duration::minutes(20);

/// A day whose peak precipitation probability reaches this is shown as a
/// rain day. Below it the day reads as dry; the percentage is always shown
/// next to the verdict so a 30% day is visibly not a 0% day.
pub const RAIN_TODAY_THRESHOLD_PCT: u8 = 50;

/// 2 m air temperature at or below which liquid-coded precipitation is
/// shown as snow. Over land the rain/snow split is about even near +1 °C.
pub const SNOW_AT_OR_BELOW_C: f64 = 1.0;

/// What falls: Open-Meteo's precipitation probability covers rain and snow
/// alike, so the kind comes from the forecast's WMO weather code. Rain is
/// the default when the response carries no usable code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrecipKind {
    #[default]
    Rain,
    Snow,
}

impl PrecipKind {
    /// WMO 4677 as used by Open-Meteo: 70-79 and 85-86 are solid
    /// precipitation (snow, snow grains, snow showers); 50-69 (drizzle,
    /// rain, freezing drizzle/rain), 80-82 (rain showers) and 95-99
    /// (thunderstorm) are liquid. Every other code is not precipitation.
    pub fn from_wmo_code(code: i64) -> Option<Self> {
        match code {
            70..=79 | 85 | 86 => Some(Self::Snow),
            50..=69 | 80..=82 | 95..=99 => Some(Self::Rain),
            _ => None,
        }
    }

    /// Like [`Self::from_wmo_code`], but a liquid code at or below
    /// [`SNOW_AT_OR_BELOW_C`] reads as snow. Near 0 °C some models (MET
    /// Nordic, Open-Meteo's default for Scandinavia) code wet snow as
    /// drizzle or rain. Freezing drizzle/rain (56, 57, 66, 67) stays rain:
    /// it is liquid by definition at sub-zero temperatures.
    pub fn from_wmo_code_at(code: i64, temp_c: Option<f64>) -> Option<Self> {
        let kind = Self::from_wmo_code(code)?;
        let freezing = matches!(code, 56 | 57 | 66 | 67);
        Some(match temp_c {
            Some(t) if kind == Self::Rain && !freezing && t <= SNOW_AT_OR_BELOW_C => Self::Snow,
            _ => kind,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Rain => "rain",
            Self::Snow => "snow",
        }
    }
}

/// Peak hourly precipitation probability for one local calendar day.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DayRain {
    pub date: Date,
    pub max_probability_pct: u8,
    /// Dominant kind over the day's precipitating hours.
    pub kind: PrecipKind,
    /// Precipitation probability per local hour of `date` (index = hour of
    /// day); `None` for an hour the response had no usable value for.
    pub hourly_pct: [Option<u8>; 24],
    /// Lowest and highest hourly 2 m temperature over the local daytime
    /// hours ([`DAYTIME_HOURS`]) of `date`; `None` when none of those hours
    /// had a value.
    pub daytime_temp_c: Option<(f64, f64)>,
}

/// Local hours (inclusive) whose temperatures make up
/// [`DayRain::daytime_temp_c`]: when a day's activities happen, so a cold
/// night does not rule out a mild afternoon.
pub const DAYTIME_HOURS: std::ops::RangeInclusive<u8> = 10..=18;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WeatherReading {
    pub temp_c: f64,
    pub precip_probability_pct: u8,
    /// Kind expected in the next hour.
    pub precip_kind: PrecipKind,
    /// `None` when the response carried no usable daily value; the
    /// temperature and next-hour reading are still shown in that case.
    pub day_rain: Option<DayRain>,
    /// Relative humidity at 2 m, whole percent; `None` when the response
    /// carried no usable value.
    pub humidity_pct: Option<u8>,
    pub observed_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RainOutlook {
    Wet(PrecipKind, u8),
    Dry(u8),
    Unknown,
}

/// Whether today (by the local `clock`) is a rain day. A reading is only
/// authoritative for the calendar day it was forecast for, so a stale
/// reading carried across midnight yields `Unknown` rather than yesterday's
/// verdict.
pub fn rain_outlook(state: &WeatherPanelState, clock: &LocalClock) -> RainOutlook {
    match todays_rain(state, clock) {
        None => RainOutlook::Unknown,
        Some(day) if day.max_probability_pct >= RAIN_TODAY_THRESHOLD_PCT => {
            RainOutlook::Wet(day.kind, day.max_probability_pct)
        }
        Some(day) => RainOutlook::Dry(day.max_probability_pct),
    }
}

/// The reading's day rain, only when it was forecast for the local day of
/// `clock`.
pub fn todays_rain(state: &WeatherPanelState, clock: &LocalClock) -> Option<DayRain> {
    let reading = match state {
        WeatherPanelState::Fresh { reading, .. } | WeatherPanelState::Stale { reading, .. } => {
            reading
        }
        WeatherPanelState::Unavailable => return None,
    };
    let day = reading.day_rain?;
    let is_today = day.date.year() == i32::from(clock.year)
        && u8::from(day.date.month()) == clock.month
        && day.date.day() == clock.day;
    is_today.then_some(day)
}

#[derive(Debug, Clone, PartialEq)]
pub enum WeatherFetchError {
    InvalidJson(String),
    MissingData(String),
}

impl fmt::Display for WeatherFetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson(message) => {
                write!(f, "weather response is not valid JSON: {message}")
            }
            Self::MissingData(message) => {
                write!(f, "weather response is missing usable data: {message}")
            }
        }
    }
}

impl std::error::Error for WeatherFetchError {}

pub trait WeatherSource {
    fn fetch(&mut self) -> Result<WeatherReading, WeatherFetchError>;
}

#[cfg(feature = "fixtures")]
pub struct FixtureWeatherSource {
    responses: Vec<Result<WeatherReading, WeatherFetchError>>,
    index: usize,
}

#[cfg(feature = "fixtures")]
impl FixtureWeatherSource {
    pub fn new(responses: Vec<Result<WeatherReading, WeatherFetchError>>) -> Self {
        Self {
            responses,
            index: 0,
        }
    }
}

#[cfg(feature = "fixtures")]
impl WeatherSource for FixtureWeatherSource {
    fn fetch(&mut self) -> Result<WeatherReading, WeatherFetchError> {
        let last_index = self.responses.len().saturating_sub(1);
        let response = self
            .responses
            .get(self.index.min(last_index))
            .cloned()
            .ok_or_else(|| {
                WeatherFetchError::MissingData("no fixture responses configured".to_string())
            })?;
        if self.index < last_index {
            self.index += 1;
        }
        response
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct WeatherCacheSnapshot {
    pub temp_c: f64,
    pub precip_probability_pct: u8,
    pub observed_at_unix: i64,
    /// Added after the first cache format; older cache files lack both.
    #[serde(default)]
    pub day_rain_julian_day: Option<i32>,
    #[serde(default)]
    pub day_rain_max_pct: Option<u8>,
    #[serde(default)]
    pub humidity_pct: Option<u8>,
    #[serde(default)]
    pub day_rain_hourly_pct: [Option<u8>; 24],
    #[serde(default)]
    pub precip_kind: PrecipKind,
    #[serde(default)]
    pub day_rain_kind: PrecipKind,
    #[serde(default)]
    pub day_temp_min_c: Option<f64>,
    #[serde(default)]
    pub day_temp_max_c: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WeatherPanelState {
    Fresh {
        reading: WeatherReading,
        age: Duration,
    },
    Stale {
        reading: WeatherReading,
        age: Duration,
    },
    Unavailable,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct WeatherSnapshotStore {
    last_successful: Option<WeatherReading>,
}

impl WeatherSnapshotStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Unlike the other three stores' `record_success`, this takes no
    /// separate `fetched_at`: a reading's age is always measured from its
    /// own `observed_at` (Open-Meteo's own reading timestamp), which is
    /// the authoritative one when the two differ.
    pub fn record_success(&mut self, reading: WeatherReading) {
        self.last_successful = Some(reading);
    }

    pub fn export_snapshot(&self) -> Option<WeatherCacheSnapshot> {
        self.last_successful.map(|reading| WeatherCacheSnapshot {
            temp_c: reading.temp_c,
            precip_probability_pct: reading.precip_probability_pct,
            observed_at_unix: reading.observed_at.unix_timestamp(),
            day_rain_julian_day: reading.day_rain.map(|day| day.date.to_julian_day()),
            day_rain_max_pct: reading.day_rain.map(|day| day.max_probability_pct),
            humidity_pct: reading.humidity_pct,
            day_rain_hourly_pct: reading.day_rain.map_or([None; 24], |day| day.hourly_pct),
            precip_kind: reading.precip_kind,
            day_rain_kind: reading
                .day_rain
                .map_or_else(PrecipKind::default, |day| day.kind),
            day_temp_min_c: reading
                .day_rain
                .and_then(|day| day.daytime_temp_c)
                .map(|(min, _)| min),
            day_temp_max_c: reading
                .day_rain
                .and_then(|day| day.daytime_temp_c)
                .map(|(_, max)| max),
        })
    }

    pub fn restore_snapshot(&mut self, snapshot: WeatherCacheSnapshot) {
        if let Ok(observed_at) = OffsetDateTime::from_unix_timestamp(snapshot.observed_at_unix) {
            let day_rain = snapshot
                .day_rain_julian_day
                .zip(snapshot.day_rain_max_pct)
                .and_then(|(julian, max_probability_pct)| {
                    Some(DayRain {
                        date: Date::from_julian_day(julian).ok()?,
                        max_probability_pct,
                        kind: snapshot.day_rain_kind,
                        hourly_pct: snapshot.day_rain_hourly_pct,
                        daytime_temp_c: snapshot.day_temp_min_c.zip(snapshot.day_temp_max_c),
                    })
                });
            self.last_successful = Some(WeatherReading {
                temp_c: snapshot.temp_c,
                precip_probability_pct: snapshot.precip_probability_pct,
                precip_kind: snapshot.precip_kind,
                day_rain,
                humidity_pct: snapshot.humidity_pct,
                observed_at,
            });
        }
    }

    pub fn state(&self, now: OffsetDateTime) -> WeatherPanelState {
        match self.last_successful {
            None => WeatherPanelState::Unavailable,
            Some(reading) => {
                // A backward clock step (e.g. an NTP correction) must not
                // surface as a negative age in the UI.
                let age = (now - reading.observed_at).max(Duration::ZERO);
                if age <= WEATHER_STALE_AFTER {
                    WeatherPanelState::Fresh { reading, age }
                } else {
                    WeatherPanelState::Stale { reading, age }
                }
            }
        }
    }
}

#[derive(Debug, Deserialize)]
struct OpenMeteoResponse {
    // Present with `timezone=auto`; every timestamp in the response is
    // local wall-clock time at this offset from UTC.
    #[serde(default)]
    utc_offset_seconds: i64,
    current: OpenMeteoCurrent,
    hourly: OpenMeteoHourly,
    #[serde(default)]
    daily: Option<OpenMeteoDaily>,
}

#[derive(Debug, Deserialize)]
struct OpenMeteoDaily {
    time: Vec<String>,
    precipitation_probability_max: Vec<Option<i64>>,
}

#[derive(Debug, Deserialize)]
struct OpenMeteoCurrent {
    time: String,
    temperature_2m: f64,
    // Optional so a response without it still yields a reading; parsed as
    // a float because Open-Meteo may send either 80 or 80.0.
    #[serde(default)]
    relative_humidity_2m: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct OpenMeteoHourly {
    time: Vec<String>,
    // Open-Meteo can send `null` for a slot near the edge of its forecast
    // window; a plain `Vec<i64>` would fail the whole response's parse on
    // one missing hour instead of just skipping that hour.
    precipitation_probability: Vec<Option<i64>>,
    // WMO code per hour, index-aligned with `time`. Optional so a response
    // without it still parses; every hour then reads as rain.
    #[serde(default)]
    weather_code: Vec<Option<i64>>,
    // Index-aligned with `time`; optional, used only to classify the kind.
    #[serde(default)]
    temperature_2m: Vec<Option<f64>>,
}

fn parse_open_meteo_local(value: &str) -> Result<PrimitiveDateTime, WeatherFetchError> {
    let format = format_description!("[year]-[month]-[day]T[hour]:[minute]");
    PrimitiveDateTime::parse(value, &format)
        .map_err(|error| WeatherFetchError::InvalidJson(format!("current.time: '{value}' {error}")))
}

fn local_to_utc(local: PrimitiveDateTime, utc_offset: Duration) -> OffsetDateTime {
    (local - utc_offset).assume_utc()
}

/// Parses an Open-Meteo `/v1/forecast` response fetched with
/// `current=temperature_2m,relative_humidity_2m&hourly=precipitation_probability,weather_code,temperature_2m&daily=precipitation_probability_max&forecast_days=2&timezone=auto`.
/// With `timezone=auto` the `time` values are local wall-clock timestamps
/// at `utc_offset_seconds` (absent means UTC); they are converted to UTC
/// instants here, and the daily value is attributed to the local calendar
/// day of `current.time`.
pub fn parse_open_meteo_response(json: &str) -> Result<WeatherReading, WeatherFetchError> {
    let parsed: OpenMeteoResponse = serde_json::from_str(json)
        .map_err(|error| WeatherFetchError::InvalidJson(error.to_string()))?;

    let utc_offset = Duration::seconds(parsed.utc_offset_seconds);
    let observed_local = parse_open_meteo_local(&parsed.current.time)?;
    let observed_at = local_to_utc(observed_local, utc_offset);

    // Compares actual instants, not the raw time strings: those happen to
    // sort the same way Open-Meteo's own fixed-width zero-padded format
    // does today, but that's an implicit coupling to an exact string
    // shape rather than the chronological order this is actually after.
    let hour_kind = |index: usize| {
        parsed
            .hourly
            .weather_code
            .get(index)
            .copied()
            .flatten()
            .and_then(|code| {
                let temp_c = parsed.hourly.temperature_2m.get(index).copied().flatten();
                PrecipKind::from_wmo_code_at(code, temp_c)
            })
    };
    let (next_hour_index, next_hour_probability) = parsed
        .hourly
        .time
        .iter()
        .zip(parsed.hourly.precipitation_probability.iter())
        .enumerate()
        .filter_map(|(index, (time, probability))| {
            Some((
                index,
                local_to_utc(parse_open_meteo_local(time).ok()?, utc_offset),
                (*probability)?,
            ))
        })
        .find(|(_, time, _)| *time > observed_at)
        .map(|(index, _, probability)| (index, probability))
        .or_else(|| {
            parsed
                .hourly
                .precipitation_probability
                .iter()
                .enumerate()
                .rev()
                .find_map(|(index, probability)| Some((index, (*probability)?)))
        })
        .ok_or_else(|| {
            WeatherFetchError::MissingData("hourly.precipitation_probability is empty".to_string())
        })?;

    if !(0..=100).contains(&next_hour_probability) {
        return Err(WeatherFetchError::MissingData(format!(
            "hourly.precipitation_probability value {next_hour_probability} is out of the expected 0-100 range"
        )));
    }
    let precip_probability_pct = next_hour_probability as u8;

    // The daily value is optional: a missing, null or out-of-range value
    // drops only the rain-today indicator, never the temperature reading.
    let today = observed_local.date();
    // Slot per local hour of today. A DST fall-back day repeats an hour;
    // the later entry wins, which only matters for that one hour.
    let mut today_hourly_pct = [None; 24];
    // Probability-weighted vote over today's precipitating hours, so a
    // likely snowy afternoon outweighs an unlikely wet morning.
    let (mut rain_weight, mut snow_weight) = (0u32, 0u32);
    let mut daytime_temp_c: Option<(f64, f64)> = None;
    for (index, time) in parsed.hourly.time.iter().enumerate() {
        let Ok(local) = parse_open_meteo_local(time) else {
            continue;
        };
        if local.date() != today || !DAYTIME_HOURS.contains(&local.hour()) {
            continue;
        }
        if let Some(temp) = parsed
            .hourly
            .temperature_2m
            .get(index)
            .copied()
            .flatten()
            .filter(|temp| temp.is_finite())
        {
            daytime_temp_c = Some(match daytime_temp_c {
                Some((min, max)) => (min.min(temp), max.max(temp)),
                None => (temp, temp),
            });
        }
    }
    for (index, (time, probability)) in parsed
        .hourly
        .time
        .iter()
        .zip(parsed.hourly.precipitation_probability.iter())
        .enumerate()
    {
        let (Ok(local), Some(probability)) = (parse_open_meteo_local(time), probability) else {
            continue;
        };
        if local.date() == today
            && let Ok(pct) = u8::try_from(*probability)
            && pct <= 100
        {
            today_hourly_pct[usize::from(local.hour())] = Some(pct);
            match hour_kind(index) {
                Some(PrecipKind::Rain) => rain_weight += u32::from(pct),
                Some(PrecipKind::Snow) => snow_weight += u32::from(pct),
                None => {}
            }
        }
    }
    let today_kind = if snow_weight > rain_weight {
        PrecipKind::Snow
    } else {
        PrecipKind::Rain
    };
    // A dry-coded next hour (common when the probability is low) still
    // needs a word; today's dominant kind is the best guess for it.
    let precip_kind = hour_kind(next_hour_index).unwrap_or(today_kind);
    let day_rain = parsed.daily.as_ref().and_then(|daily| {
        daily
            .time
            .iter()
            .zip(daily.precipitation_probability_max.iter())
            .find_map(|(day, probability)| {
                let date = Date::parse(day, format_description!("[year]-[month]-[day]")).ok()?;
                let pct = u8::try_from((*probability)?)
                    .ok()
                    .filter(|pct| *pct <= 100)?;
                (date == today).then_some(DayRain {
                    date,
                    max_probability_pct: pct,
                    kind: today_kind,
                    hourly_pct: today_hourly_pct,
                    daytime_temp_c,
                })
            })
    });

    let humidity_pct = parsed
        .current
        .relative_humidity_2m
        .filter(|humidity| (0.0..=100.0).contains(humidity))
        .map(|humidity| humidity.round() as u8);

    Ok(WeatherReading {
        temp_c: parsed.current.temperature_2m,
        precip_probability_pct,
        precip_kind,
        day_rain,
        humidity_pct,
        observed_at,
    })
}
