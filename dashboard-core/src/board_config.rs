use crate::lang::Language;
use crate::touch::TouchConfig;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::Path;
use time::Time;
use time::macros::format_description;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBoardConfig {
    language: Option<String>,
    location: RawLocation,
    #[serde(default)]
    stations: Vec<RawStation>,
    #[serde(default)]
    competitions: Vec<RawCompetition>,
    #[serde(default)]
    display_windows: Vec<RawDisplayWindow>,
    calendar: Option<RawCalendar>,
    ideas: Option<RawIdeas>,
    panel_rotation: Option<RawPanelRotation>,
    touch: Option<RawTouch>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLocation {
    time_zone: String,
    latitude: f64,
    longitude: f64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStation {
    site_id: u32,
    name: String,
    mode: String,
    walk_time_min: u32,
    direction: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCompetition {
    id: String,
    provider: String,
    competition_code: String,
    #[serde(default)]
    highlightly_league_id: Option<u32>,
    #[serde(default)]
    followed_team: Option<String>,
    #[serde(default)]
    season_start: Option<String>,
    #[serde(default)]
    season_end: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawDisplayWindow {
    day_type: String,
    start: String,
    end: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawCalendar {
    ical_url_ref: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawIdeas {
    spreadsheet_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPanelRotation {
    interval_seconds: u32,
    #[serde(default)]
    panels: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTouch {
    enabled: bool,
    #[serde(default)]
    wake_seconds: Option<u32>,
    #[serde(default)]
    idle_timeout_seconds: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransitMode {
    Metro,
    Train,
    Tram,
    Bus,
    Ferry,
    Ship,
}

impl TransitMode {
    /// `pub(crate)`, not private: the SL departures/deviations client in
    /// `departures.rs` parses the same `METRO`/`TRAIN`/... vocabulary from
    /// the live API and must map onto this one enum rather than duplicating
    /// it.
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "METRO" => Some(Self::Metro),
            "TRAIN" => Some(Self::Train),
            "TRAM" => Some(Self::Tram),
            "BUS" => Some(Self::Bus),
            "FERRY" => Some(Self::Ferry),
            "SHIP" => Some(Self::Ship),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayType {
    Weekday,
    Weekend,
}

impl DayType {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "weekday" => Some(Self::Weekday),
            "weekend" => Some(Self::Weekend),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FootballProvider {
    FootballDataOrg,
    Highlightly,
}

impl FootballProvider {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "football-data-org" => Some(Self::FootballDataOrg),
            "highlightly" => Some(Self::Highlightly),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Station {
    pub site_id: u32,
    pub name: String,
    pub mode: TransitMode,
    pub walk_time_min: u32,
    pub direction: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Competition {
    pub id: String,
    pub provider: FootballProvider,
    pub competition_code: String,
    /// Highlightly's numeric `leagueId` (resolved offline via their
    /// `/leagues?leagueName=...&countryCode=...` lookup - there is no
    /// alpha-code scheme like football-data.org's). Required only for
    /// `provider = "highlightly"` competitions; football-data.org uses
    /// `competition_code` directly instead.
    pub highlightly_league_id: Option<u32>,
    /// Team to highlight and always keep visible in this competition's
    /// table, matched against provider team names by whole words,
    /// case-insensitively (`"Milan"` matches "AC Milan" but not
    /// "FC Internazionale Milano").
    pub followed_team: Option<String>,
    /// Yearly season window (`MM-DD` .. `MM-DD`, wrapping over New Year when
    /// the start is after the end). `None` means always active.
    pub season: Option<SeasonWindow>,
}

/// Days before the season start and after its end during which a
/// competition's table is still shown.
pub const SEASON_GRACE_DAYS: i64 = 7;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeasonWindow {
    pub start: (i8, i8),
    pub end: (i8, i8),
}

/// `jiff::civil::Date::new(year, 2, 29)` in a non-leap year.
/// `jiff::civil::Date::new(year, month, day)` otherwise -- clamping Feb 29
/// to Feb 28 so a season boundary configured on Feb 29 doesn't vanish for
/// three years out of four.
fn date_in_year(year: i16, month: i8, day: i8) -> Result<jiff::civil::Date, jiff::Error> {
    if (month, day) == (2, 29) && !jiff::civil::Date::new(year, 1, 1)?.in_leap_year() {
        jiff::civil::Date::new(year, 2, 28)
    } else {
        jiff::civil::Date::new(year, month, day)
    }
}

impl SeasonWindow {
    /// True from `SEASON_GRACE_DAYS` before the season start until
    /// `SEASON_GRACE_DAYS` after its end, in any year.
    pub fn is_active_on(&self, date: jiff::civil::Date) -> bool {
        let grace = jiff::Span::new().days(SEASON_GRACE_DAYS);
        // `date.year()+1` matters too: a season starting in January needs
        // its pre-season grace window (days before the start, reaching
        // back into the *previous* December) to be found when `date` is
        // in December and the season in question starts the *following*
        // January -- a window of only [date.year()-1, date.year()] misses
        // that candidate start year entirely.
        (date.year() - 1..=date.year() + 1).any(|year| {
            let Ok(start) = date_in_year(year, self.start.0, self.start.1) else {
                return false;
            };
            let end_year = if self.end >= self.start {
                year
            } else {
                year + 1
            };
            let Ok(end) = date_in_year(end_year, self.end.0, self.end.1) else {
                return false;
            };
            match (start.checked_sub(grace), end.checked_add(grace)) {
                (Ok(from), Ok(until)) => (from..=until).contains(&date),
                _ => false,
            }
        })
    }
}

impl Competition {
    pub fn is_active_on(&self, date: jiff::civil::Date) -> bool {
        self.season.is_none_or(|season| season.is_active_on(date))
    }
}

/// Indices of the competitions whose table is shown on `today`. An unknown
/// date (`None`) keeps every competition.
pub fn active_competition_indices(
    competitions: &[Competition],
    today: Option<jiff::civil::Date>,
) -> Vec<usize> {
    competitions
        .iter()
        .enumerate()
        .filter(|(_, competition)| today.is_none_or(|date| competition.is_active_on(date)))
        .map(|(index, _)| index)
        .collect()
}

fn parse_month_day(value: &str) -> Option<(i8, i8)> {
    let (month, day) = value.trim().split_once('-')?;
    let (month, day) = (month.parse::<i8>().ok()?, day.parse::<i8>().ok()?);
    // 2024 is a leap year, so 02-29 is accepted.
    jiff::civil::Date::new(2024, month, day).ok()?;
    Some((month, day))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayWindow {
    pub day_type: DayType,
    pub start: Time,
    pub end: Time,
}

/// A calendar read from its secret iCal address, shown as a panel in the
/// football rotation. The address is a credential (anyone holding it can
/// read the calendar), so `ical_url_ref` names the environment variable
/// that holds it rather than the address itself.
#[derive(Debug, Clone, PartialEq)]
pub struct CalendarConfig {
    pub ical_url_ref: String,
}

/// A Google Sheet ("Idébank") shared as "Anyone with the link: Viewer",
/// read without credentials for the daily ideas panel.
#[derive(Debug, Clone, PartialEq)]
pub struct IdeasConfig {
    pub spreadsheet_id: String,
}

impl IdeasConfig {
    /// `field` names the setting in the error: `board.toml`'s, or the
    /// environment variable that replaces it on one device.
    pub fn parse(field: &str, spreadsheet_id: &str) -> Result<Self, BoardConfigError> {
        let spreadsheet_id = spreadsheet_id.trim();
        // Goes into the sheet's URL path: only the characters Google uses
        // in ids, so a pasted URL is rejected instead of mangled.
        if spreadsheet_id.is_empty()
            || !spreadsheet_id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(BoardConfigError::Invalid(format!(
                "{field}: '{spreadsheet_id}' is not a spreadsheet id (the part of the sheet's URL between /d/ and /edit)"
            )));
        }
        Ok(Self {
            spreadsheet_id: spreadsheet_id.to_string(),
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PanelRotation {
    pub interval_seconds: u32,
    pub panels: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BoardConfig {
    /// Language of the texts the dashboard draws; Swedish when not set.
    pub language: Language,
    pub time_zone: String,
    pub latitude: f64,
    pub longitude: f64,
    pub stations: Vec<Station>,
    pub competitions: Vec<Competition>,
    pub display_windows: Vec<DisplayWindow>,
    pub calendar: Option<CalendarConfig>,
    pub ideas: Option<IdeasConfig>,
    pub panel_rotation: Option<PanelRotation>,
    pub touch: Option<TouchConfig>,
}

#[derive(Debug)]
pub enum BoardConfigError {
    Toml(String),
    Schema(String),
    Invalid(String),
    Io(String),
}

impl fmt::Display for BoardConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Toml(message) => write!(f, "board.toml is not valid TOML: {message}"),
            Self::Schema(message) => {
                write!(
                    f,
                    "board.toml does not match the expected schema: {message}"
                )
            }
            Self::Invalid(message) => write!(f, "board.toml failed validation: {message}"),
            Self::Io(message) => write!(f, "board.toml could not be read: {message}"),
        }
    }
}

impl std::error::Error for BoardConfigError {}

fn parse_time(field: &str, value: &str) -> Result<Time, BoardConfigError> {
    let format = format_description!("[hour]:[minute]");
    Time::parse(value, &format).map_err(|_| {
        BoardConfigError::Invalid(format!("{field}: '{value}' is not a valid HH:MM time"))
    })
}

/// Must be settable as a POSIX environment variable name (it's read via
/// std::env::var): a value like "calendar-ical-url" looks plausible
/// but can't actually be exported via a shell or a systemd EnvironmentFile,
/// so std::env::var would always fail with a confusing "not set" error at
/// runtime.
fn validate_env_var_ref(field: &str, value: &str) -> Result<String, BoardConfigError> {
    let value = value.trim();
    if value.is_empty() {
        return Err(BoardConfigError::Invalid(format!(
            "{field}: must not be blank"
        )));
    }
    let is_valid_env_var_name = value
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && value.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !is_valid_env_var_name {
        return Err(BoardConfigError::Invalid(format!(
            "{field}: '{value}' is not a valid environment variable name"
        )));
    }
    Ok(value.to_string())
}

fn validate(raw: RawBoardConfig) -> Result<BoardConfig, BoardConfigError> {
    let language = match raw.language.as_deref() {
        None => Language::default(),
        Some(value) => Language::parse(value).ok_or_else(|| {
            BoardConfigError::Invalid(format!(
                "language: '{value}' is not a supported language (expected sv or en)"
            ))
        })?,
    };
    if raw.location.time_zone.trim().is_empty() {
        return Err(BoardConfigError::Invalid(
            "location.time_zone: must not be blank".to_string(),
        ));
    }
    if jiff::tz::TimeZone::get(&raw.location.time_zone).is_err() {
        return Err(BoardConfigError::Invalid(format!(
            "location.time_zone: '{}' is not a recognized IANA time zone",
            raw.location.time_zone
        )));
    }
    if !(-90.0..=90.0).contains(&raw.location.latitude) {
        return Err(BoardConfigError::Invalid(format!(
            "location.latitude: {} is out of range [-90, 90]",
            raw.location.latitude
        )));
    }
    if !(-180.0..=180.0).contains(&raw.location.longitude) {
        return Err(BoardConfigError::Invalid(format!(
            "location.longitude: {} is out of range [-180, 180]",
            raw.location.longitude
        )));
    }

    if raw.stations.is_empty() {
        return Err(BoardConfigError::Invalid(
            "stations: at least one station is required".to_string(),
        ));
    }
    let mut stations = Vec::with_capacity(raw.stations.len());
    for (index, station) in raw.stations.into_iter().enumerate() {
        let mode = TransitMode::parse(&station.mode).ok_or_else(|| {
            BoardConfigError::Invalid(format!(
                "stations[{index}].mode: '{}' is not a recognized mode (expected METRO, TRAIN, TRAM, BUS, FERRY or SHIP)",
                station.mode
            ))
        })?;
        stations.push(Station {
            site_id: station.site_id,
            name: station.name,
            mode,
            walk_time_min: station.walk_time_min,
            direction: station.direction,
        });
    }

    if raw.competitions.is_empty() {
        return Err(BoardConfigError::Invalid(
            "competitions: at least one competition is required".to_string(),
        ));
    }
    let mut competitions = Vec::with_capacity(raw.competitions.len());
    for (index, competition) in raw.competitions.into_iter().enumerate() {
        if competition.id.trim().is_empty() {
            return Err(BoardConfigError::Invalid(format!(
                "competitions[{index}].id: must not be blank"
            )));
        }
        if competition.competition_code.trim().is_empty() {
            return Err(BoardConfigError::Invalid(format!(
                "competitions[{index}].competition_code: must not be blank"
            )));
        }
        if let Some(earlier) = competitions
            .iter()
            .position(|other: &Competition| other.id == competition.id)
        {
            return Err(BoardConfigError::Invalid(format!(
                "competitions[{index}].id: '{}' duplicates competitions[{earlier}].id",
                competition.id
            )));
        }
        let provider = FootballProvider::parse(&competition.provider).ok_or_else(|| {
            BoardConfigError::Invalid(format!(
                "competitions[{index}].provider: '{}' is not a recognized provider (expected football-data-org or highlightly)",
                competition.provider
            ))
        })?;
        if provider == FootballProvider::Highlightly && competition.highlightly_league_id.is_none()
        {
            return Err(BoardConfigError::Invalid(format!(
                "competitions[{index}].highlightly_league_id: is required when provider is highlightly"
            )));
        }
        let followed_team = match competition.followed_team {
            Some(team) if team.trim().is_empty() => {
                return Err(BoardConfigError::Invalid(format!(
                    "competitions[{index}].followed_team: must not be empty when set"
                )));
            }
            Some(team) => Some(team.trim().to_string()),
            None => None,
        };
        let season = match (&competition.season_start, &competition.season_end) {
            (None, None) => None,
            (Some(start), Some(end)) => {
                let parse = |field: &str, value: &str| {
                    parse_month_day(value).ok_or_else(|| {
                        BoardConfigError::Invalid(format!(
                            "competitions[{index}].{field}: '{value}' is not a MM-DD date"
                        ))
                    })
                };
                Some(SeasonWindow {
                    start: parse("season_start", start)?,
                    end: parse("season_end", end)?,
                })
            }
            _ => {
                return Err(BoardConfigError::Invalid(format!(
                    "competitions[{index}]: season_start and season_end must be set together"
                )));
            }
        };
        competitions.push(Competition {
            id: competition.id,
            provider,
            competition_code: competition.competition_code,
            highlightly_league_id: competition.highlightly_league_id,
            followed_team,
            season,
        });
    }

    if raw.display_windows.is_empty() {
        return Err(BoardConfigError::Invalid(
            "display_windows: at least one display window is required".to_string(),
        ));
    }
    let mut display_windows = Vec::with_capacity(raw.display_windows.len());
    for (index, window) in raw.display_windows.into_iter().enumerate() {
        let day_type = DayType::parse(&window.day_type).ok_or_else(|| {
            BoardConfigError::Invalid(format!(
                "display_windows[{index}].day_type: '{}' is not a recognized day type (expected weekday or weekend)",
                window.day_type
            ))
        })?;
        let start = parse_time(&format!("display_windows[{index}].start"), &window.start)?;
        let end = parse_time(&format!("display_windows[{index}].end"), &window.end)?;
        if end <= start {
            return Err(BoardConfigError::Invalid(format!(
                "display_windows[{index}]: end ({}) must be after start ({})",
                window.end, window.start
            )));
        }
        display_windows.push(DisplayWindow {
            day_type,
            start,
            end,
        });
    }

    let calendar = match raw.calendar {
        Some(calendar) => {
            let ical_url_ref =
                validate_env_var_ref("calendar.ical_url_ref", &calendar.ical_url_ref)?;
            Some(CalendarConfig { ical_url_ref })
        }
        None => None,
    };

    let ideas = match raw.ideas {
        Some(ideas) => Some(IdeasConfig::parse(
            "ideas.spreadsheet_id",
            &ideas.spreadsheet_id,
        )?),
        None => None,
    };

    let panel_rotation = match raw.panel_rotation {
        Some(panel_rotation) => {
            if panel_rotation.interval_seconds == 0 {
                return Err(BoardConfigError::Invalid(
                    "panel_rotation.interval_seconds: must be greater than 0".to_string(),
                ));
            }
            if panel_rotation.panels.is_empty() {
                return Err(BoardConfigError::Invalid(
                    "panel_rotation.panels: at least one panel is required".to_string(),
                ));
            }
            Some(PanelRotation {
                interval_seconds: panel_rotation.interval_seconds,
                panels: panel_rotation.panels,
            })
        }
        None => None,
    };

    let touch = match raw.touch {
        Some(touch) => {
            let wake_seconds = touch
                .wake_seconds
                .unwrap_or(TouchConfig::DEFAULT_WAKE_SECONDS);
            let idle_timeout_seconds = touch
                .idle_timeout_seconds
                .unwrap_or(TouchConfig::DEFAULT_IDLE_TIMEOUT_SECONDS);
            if wake_seconds == 0 {
                return Err(BoardConfigError::Invalid(
                    "touch.wake_seconds: must be greater than 0".to_string(),
                ));
            }
            if idle_timeout_seconds == 0 {
                return Err(BoardConfigError::Invalid(
                    "touch.idle_timeout_seconds: must be greater than 0".to_string(),
                ));
            }
            Some(TouchConfig {
                enabled: touch.enabled,
                wake_seconds,
                idle_timeout_seconds,
            })
        }
        None => None,
    };

    Ok(BoardConfig {
        language,
        time_zone: raw.location.time_zone,
        latitude: raw.location.latitude,
        longitude: raw.location.longitude,
        stations,
        competitions,
        display_windows,
        calendar,
        ideas,
        panel_rotation,
        touch,
    })
}

pub fn parse_board_config(input: &str) -> Result<BoardConfig, BoardConfigError> {
    let value: toml::Value =
        toml::from_str(input).map_err(|error| BoardConfigError::Toml(error.to_string()))?;
    let raw: RawBoardConfig = value
        .try_into()
        .map_err(|error: toml::de::Error| BoardConfigError::Schema(error.to_string()))?;
    validate(raw)
}

pub fn load_board_config(path: &Path) -> Result<BoardConfig, BoardConfigError> {
    let input = std::fs::read_to_string(path)
        .map_err(|error| BoardConfigError::Io(format!("{}: {error}", path.display())))?;
    parse_board_config(&input)
}
