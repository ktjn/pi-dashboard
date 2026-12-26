//! Daily activity ideas from a shared Google Sheet ("Idébank"), shown as one
//! of the bottom panels. Read-only: the Pi reads the
//! sheet's `Idéer` and `Förhållanden` tabs and picks [`DAILY_PICKS`] ideas
//! per local day that fit the season, the date and today's forecast.
use crate::clock::LocalClock;
use crate::lang::Language;
use crate::weather::{RAIN_TODAY_THRESHOLD_PCT, WeatherPanelState, todays_rain};
use jiff::civil::{Date, Weekday};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fmt;
use time::{Duration, OffsetDateTime};

/// Id of the ideas panel among the bottom panels.
pub const IDEAS_PANEL_ID: &str = "ideas";
/// The poll runs every 30 minutes; this absorbs a few failed polls before
/// the stale note appears.
pub const IDEAS_STALE_AFTER: Duration = Duration::hours(2);
pub const DAILY_PICKS: usize = 3;
/// An idea marked done is skipped for this many days.
pub const RECENTLY_DONE_DAYS: i32 = 30;
/// Sheet tab names, as created in the user's Idébank.
pub const IDEAS_TAB: &str = "Idéer";
pub const CONDITIONS_TAB: &str = "Förhållanden";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Setting {
    Outdoor,
    Indoor,
    Either,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Needs {
    Snow,
    Ice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DayFilter {
    Any,
    Weekend,
    Weekday,
}

/// Inclusive `(month, day)` window that may wrap over new year, e.g.
/// 29 nov - 2 jan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DateWindow {
    pub start: (i8, i8),
    pub end: (i8, i8),
}

impl DateWindow {
    pub fn contains(self, date: Date) -> bool {
        let day = (date.month(), date.day());
        if self.start <= self.end {
            self.start <= day && day <= self.end
        } else {
            day >= self.start || day <= self.end
        }
    }

    /// Length in days, for preferring short (one-off) events over long ones.
    pub fn len_days(self) -> i32 {
        // 2024 is a leap year, so 29 feb is a valid endpoint.
        let start = Date::new(2024, self.start.0, self.start.1).ok();
        let end = Date::new(2024, self.end.0, self.end.1).ok();
        match (start, end) {
            (Some(start), Some(end)) => {
                let days = (end - start).get_days();
                if days >= 0 { days + 1 } else { days + 367 }
            }
            _ => 366,
        }
    }
}

/// One active row of the `Idéer` tab. Inactive rows are dropped when parsed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Idea {
    pub title: String,
    pub details: String,
    pub duration: String,
    /// Bit `m - 1` set for each month `m` the idea is in season; all twelve
    /// when the sheet leaves it blank.
    pub months: u16,
    pub window: Option<DateWindow>,
    pub setting: Setting,
    pub min_temp_c: Option<f64>,
    pub max_temp_c: Option<f64>,
    pub needs_dry: bool,
    pub needs: Option<Needs>,
    pub days: DayFilter,
    /// `YYYY-MM-DD`.
    pub last_done: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Conditions {
    pub snow_on_ground: bool,
    pub ice_safe: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct IdeaBank {
    pub ideas: Vec<Idea>,
    pub conditions: Conditions,
    /// Rows that were skipped because a cell could not be read; shown so a
    /// typo in the sheet is noticed instead of silently hiding the idea.
    pub skipped_rows: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub enum IdeasFetchError {
    Malformed(String),
    MissingData(String),
}

impl fmt::Display for IdeasFetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed(message) => write!(f, "ideas sheet is not valid CSV: {message}"),
            Self::MissingData(message) => {
                write!(f, "ideas response is missing usable data: {message}")
            }
        }
    }
}

impl std::error::Error for IdeasFetchError {}

pub trait IdeasSource {
    fn fetch_ideas(&mut self, spreadsheet_id: &str) -> Result<IdeaBank, IdeasFetchError>;
}

// --- Parsing ------------------------------------------------------------

/// A sheet cell that could not be read; the row it is on is skipped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidCell;

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "maj", "jun", "jul", "aug", "sep", "okt", "nov", "dec",
];

fn month_number(token: &str) -> Option<i8> {
    let token = token.trim().to_lowercase();
    if token.is_empty() {
        return None;
    }
    // Accept full names ("december", "maj") and English "may"/"oct".
    let token = match token.as_str() {
        "may" => "maj".to_string(),
        "oct" => "okt".to_string(),
        _ => token,
    };
    MONTHS
        .iter()
        .position(|month| token.starts_with(month))
        .map(|index| index as i8 + 1)
}

fn split_range(text: &str) -> Option<(&str, &str)> {
    ['–', '—', '-']
        .iter()
        .find_map(|dash| text.split_once(*dash))
}

/// `dec-mar`, `jun`, `maj, sep`, `nov-jan, mar`; blank means all year.
pub fn parse_months(text: &str) -> Option<u16> {
    let text = text.trim();
    if text.is_empty() {
        return Some(0x0FFF);
    }
    let mut mask = 0u16;
    for part in text.split([',', ';', '/']) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        match split_range(part) {
            Some((from, to)) => {
                let (from, to) = (month_number(from)?, month_number(to)?);
                let mut month = from;
                loop {
                    mask |= 1 << (month - 1);
                    if month == to {
                        break;
                    }
                    month = month % 12 + 1;
                }
            }
            None => mask |= 1 << (month_number(part)? - 1),
        }
    }
    (mask != 0).then_some(mask)
}

fn parse_day_month(text: &str) -> Option<(i8, i8)> {
    let mut parts = text.split_whitespace();
    let day: i8 = parts.next()?.trim_end_matches('.').parse().ok()?;
    let month = month_number(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Date::new(2024, month, day).ok()?;
    Some((month, day))
}

/// `30 apr` or `29 nov - 23 dec`; blank means no window.
pub fn parse_window(text: &str) -> Result<Option<DateWindow>, InvalidCell> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let window = match split_range(text) {
        Some((from, to)) => DateWindow {
            start: parse_day_month(from).ok_or(InvalidCell)?,
            end: parse_day_month(to).ok_or(InvalidCell)?,
        },
        None => {
            let day = parse_day_month(text).ok_or(InvalidCell)?;
            DateWindow {
                start: day,
                end: day,
            }
        }
    };
    Ok(Some(window))
}

fn cell_text(row: &[Value], column: Option<usize>) -> String {
    match column.and_then(|index| row.get(index)) {
        Some(Value::String(text)) => text.trim().to_string(),
        Some(Value::Number(number)) => number.to_string(),
        Some(Value::Bool(flag)) => flag.to_string(),
        _ => String::new(),
    }
}

/// Numbers arrive as the sheet formats them, so the Swedish locale's `−`
/// and decimal comma are accepted.
fn cell_number(row: &[Value], column: Option<usize>) -> Result<Option<f64>, InvalidCell> {
    match column.and_then(|index| row.get(index)) {
        Some(Value::Number(number)) => number.as_f64().map(Some).ok_or(InvalidCell),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(None),
        Some(Value::String(text)) => text
            .trim()
            .replace('−', "-")
            .replace(',', ".")
            .parse::<f64>()
            .map(Some)
            .map_err(|_| InvalidCell),
        None | Some(Value::Null) => Ok(None),
        Some(_) => Err(InvalidCell),
    }
}

fn is_yes(text: &str) -> Option<bool> {
    match text.trim().to_lowercase().as_str() {
        "ja" | "j" | "x" | "true" | "sant" | "yes" | "1" => Some(true),
        "nej" | "n" | "false" | "falskt" | "no" | "0" => Some(false),
        "" => None,
        _ => None,
    }
}

struct Columns {
    title: usize,
    details: Option<usize>,
    months: Option<usize>,
    dates: Option<usize>,
    setting: Option<usize>,
    min_temp: Option<usize>,
    max_temp: Option<usize>,
    rain: Option<usize>,
    needs: Option<usize>,
    duration: Option<usize>,
    days: Option<usize>,
    last_done: Option<usize>,
    active: Option<usize>,
}

impl Columns {
    fn from_header(header: &[Value]) -> Option<Self> {
        let names: Vec<String> = header
            .iter()
            .map(|cell| cell.as_str().unwrap_or("").trim().to_lowercase())
            .collect();
        let find = |wanted: &[&str]| {
            names
                .iter()
                .position(|name| wanted.contains(&name.as_str()))
        };
        Some(Self {
            title: find(&["idé", "ide", "idea"])?,
            details: find(&["detaljer", "details"]),
            months: find(&["månader", "months"]),
            dates: find(&["datum", "dates"]),
            setting: find(&["miljö", "setting"]),
            min_temp: find(&["min °c", "min", "min c"]),
            max_temp: find(&["max °c", "max", "max c"]),
            rain: find(&["regn", "rain"]),
            needs: find(&["kräver", "needs"]),
            duration: find(&["tid", "duration"]),
            days: find(&["dagar", "days"]),
            last_done: find(&["senast gjort", "last done"]),
            active: find(&["aktiv", "active"]),
        })
    }
}

/// `None`: the row is not an idea (blank title or inactive).
/// `Some(Err)`: a cell could not be read.
fn parse_idea_row(row: &[Value], columns: &Columns) -> Option<Result<Idea, InvalidCell>> {
    let title = cell_text(row, Some(columns.title));
    if title.is_empty() {
        return None;
    }
    if is_yes(&cell_text(row, columns.active)) == Some(false) {
        return None;
    }
    Some((|| {
        let setting = match cell_text(row, columns.setting).to_lowercase().as_str() {
            "ute" | "outdoor" => Setting::Outdoor,
            "inne" | "indoor" => Setting::Indoor,
            "båda" | "bada" | "either" | "" => Setting::Either,
            _ => return Err(InvalidCell),
        };
        let needs_dry = match cell_text(row, columns.rain).to_lowercase().as_str() {
            "torrt" | "dry" => true,
            "alla" | "any" | "" => false,
            _ => return Err(InvalidCell),
        };
        let needs = match cell_text(row, columns.needs).to_lowercase().as_str() {
            "snö" | "sno" | "snow" => Some(Needs::Snow),
            "is" | "ice" => Some(Needs::Ice),
            "" => None,
            _ => return Err(InvalidCell),
        };
        let days = match cell_text(row, columns.days).to_lowercase().as_str() {
            "alla" | "any" | "" => DayFilter::Any,
            "helg" | "weekend" => DayFilter::Weekend,
            "vardag" | "weekday" => DayFilter::Weekday,
            _ => return Err(InvalidCell),
        };
        let last_done = cell_text(row, columns.last_done);
        let last_done = if last_done.is_empty() {
            None
        } else {
            Some(
                last_done
                    .parse::<Date>()
                    .map_err(|_| InvalidCell)?
                    .to_string(),
            )
        };
        Ok(Idea {
            title: title.clone(),
            details: cell_text(row, columns.details),
            duration: cell_text(row, columns.duration),
            months: parse_months(&cell_text(row, columns.months)).ok_or(InvalidCell)?,
            window: parse_window(&cell_text(row, columns.dates))?,
            setting,
            min_temp_c: cell_number(row, columns.min_temp)?,
            max_temp_c: cell_number(row, columns.max_temp)?,
            needs_dry,
            needs,
            days,
            last_done,
        })
    })())
}

fn parse_conditions(rows: &[Vec<Value>]) -> Conditions {
    let mut conditions = Conditions::default();
    for row in rows {
        let name = cell_text(row, Some(0)).to_lowercase();
        let value = is_yes(&cell_text(row, Some(1))).unwrap_or(false);
        if name.starts_with("snö") || name.starts_with("snow") {
            conditions.snow_on_ground = value;
        } else if name.starts_with("is") || name.starts_with("ice") {
            conditions.ice_safe = value;
        }
    }
    conditions
}

/// Parses RFC 4180 CSV (quoted fields, `""` escapes, quoted line breaks;
/// LF or CRLF line ends) into rows of cells.
pub fn parse_csv(text: &str) -> Result<Vec<Vec<String>>, String> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            match c {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => in_quotes = false,
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => in_quotes = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(c),
        }
    }
    if in_quotes {
        return Err("unterminated quoted field".to_string());
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    Ok(rows)
}

fn csv_rows(text: &str, tab: &str) -> Result<Vec<Vec<Value>>, IdeasFetchError> {
    let rows =
        parse_csv(text).map_err(|error| IdeasFetchError::Malformed(format!("'{tab}': {error}")))?;
    Ok(rows
        .into_iter()
        .map(|row| row.into_iter().map(Value::String).collect())
        .collect())
}

/// Parses the `Idéer` tab and, when given, the `Förhållanden` tab, each as
/// CSV with a header row first.
pub fn parse_idea_sheets(
    ideas_csv: &str,
    conditions_csv: Option<&str>,
) -> Result<IdeaBank, IdeasFetchError> {
    let ideas = csv_rows(ideas_csv, IDEAS_TAB)?;
    let (header, rows) = ideas
        .split_first()
        .ok_or_else(|| IdeasFetchError::MissingData(format!("'{IDEAS_TAB}' is empty")))?;
    let columns = Columns::from_header(header)
        .ok_or_else(|| IdeasFetchError::MissingData("no 'Idé' column".to_string()))?;
    let mut bank = IdeaBank::default();
    for row in rows {
        match parse_idea_row(row, &columns) {
            Some(Ok(idea)) => bank.ideas.push(idea),
            Some(Err(InvalidCell)) => bank.skipped_rows += 1,
            None => {}
        }
    }
    if let Some(conditions_csv) = conditions_csv {
        bank.conditions = parse_conditions(&csv_rows(conditions_csv, CONDITIONS_TAB)?);
    }
    Ok(bank)
}

// --- Selection ----------------------------------------------------------

/// What today's forecast says, for the local day the picks are for. `None`
/// fields mean unknown, and unknown never rules an idea out.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct DayWeather {
    /// `Some(true)` when the day's peak precipitation probability is below
    /// the rain-day threshold.
    pub dry: Option<bool>,
    /// Daytime (min, max) 2 m temperature.
    pub temp_c: Option<(f64, f64)>,
}

/// Today's forecast from the weather panel. A reading forecast for another
/// local day (stale across midnight) counts as unknown.
pub fn day_weather(state: &WeatherPanelState, clock: &LocalClock) -> DayWeather {
    match todays_rain(state, clock) {
        Some(day) => DayWeather {
            dry: Some(day.max_probability_pct < RAIN_TODAY_THRESHOLD_PCT),
            temp_c: day.daytime_temp_c,
        },
        None => DayWeather::default(),
    }
}

fn weather_fits(idea: &Idea, weather: &DayWeather) -> bool {
    if idea.setting == Setting::Indoor {
        return true;
    }
    if idea.needs_dry && weather.dry == Some(false) {
        return false;
    }
    if let Some((day_min, day_max)) = weather.temp_c {
        if idea.min_temp_c.is_some_and(|min| day_min < min) {
            return false;
        }
        if idea.max_temp_c.is_some_and(|max| day_max > max) {
            return false;
        }
    }
    true
}

fn is_eligible(idea: &Idea, conditions: Conditions, date: Date, weather: &DayWeather) -> bool {
    let in_season = idea.months & (1 << (date.month() - 1)) != 0;
    let in_window = idea.window.is_none_or(|window| window.contains(date));
    let weekend = matches!(date.weekday(), Weekday::Saturday | Weekday::Sunday);
    let day_ok = match idea.days {
        DayFilter::Any => true,
        DayFilter::Weekend => weekend,
        DayFilter::Weekday => !weekend,
    };
    let needs_ok = match idea.needs {
        None => true,
        Some(Needs::Snow) => conditions.snow_on_ground,
        Some(Needs::Ice) => conditions.ice_safe,
    };
    let rested = idea
        .last_done
        .as_deref()
        .and_then(|text| text.parse::<Date>().ok())
        .is_none_or(|done| {
            let since = (date - done).get_days();
            !(0..RECENTLY_DONE_DAYS).contains(&since)
        });
    in_season && in_window && day_ok && needs_ok && rested && weather_fits(idea, weather)
}

/// FNV-1a: stable across builds and platforms, unlike `std`'s hasher.
fn rank(date: Date, title: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in date.to_string().bytes().chain([0]).chain(title.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// Up to [`DAILY_PICKS`] ideas for `date`, the same for the same inputs.
///
/// Each eligible idea gets a pseudo-random rank seeded by the date, so the
/// picks change every day but not within one. At most one dated event is
/// picked, and it comes first, shortest window first. When any eligible
/// idea is indoor or either, at least one pick is.
pub fn daily_picks<'a>(bank: &'a IdeaBank, date: Date, weather: &DayWeather) -> Vec<&'a Idea> {
    let eligible: Vec<&Idea> = bank
        .ideas
        .iter()
        .filter(|idea| is_eligible(idea, bank.conditions, date, weather))
        .collect();
    let mut dated: Vec<&Idea> = eligible
        .iter()
        .copied()
        .filter(|idea| idea.window.is_some())
        .collect();
    dated.sort_by_key(|idea| {
        (
            idea.window.map_or(366, DateWindow::len_days),
            rank(date, &idea.title),
        )
    });
    let mut undated: Vec<&Idea> = eligible
        .iter()
        .copied()
        .filter(|idea| idea.window.is_none())
        .collect();
    undated.sort_by_key(|idea| rank(date, &idea.title));

    let mut picks: Vec<&Idea> = dated.into_iter().take(1).collect();
    let indoor_ok = |idea: &Idea| idea.setting != Setting::Outdoor;
    let any_indoor = eligible.iter().any(|idea| indoor_ok(idea));
    let mut skipped = Vec::new();
    for idea in undated {
        if picks.len() == DAILY_PICKS {
            break;
        }
        let needs_indoor = any_indoor
            && picks.len() == DAILY_PICKS - 1
            && !picks.iter().any(|pick| indoor_ok(pick));
        if needs_indoor && !indoor_ok(idea) {
            skipped.push(idea);
            continue;
        }
        picks.push(idea);
    }
    // Only reached when the indoor slot could not be filled from undated
    // ideas (the only indoor one was a dated event already taken or none
    // left): fill up rather than show fewer picks.
    for idea in skipped {
        if picks.len() == DAILY_PICKS {
            break;
        }
        picks.push(idea);
    }
    picks
}

/// [`daily_picks`] with the ideas in `replaced` (titles, oldest first)
/// swapped for others.
///
/// Each replacement takes the slot of the idea it replaces and leaves the
/// other picks alone. It is the eligible idea with the best rank for the date
/// that is not on show, preferring ideas not replaced today and then keeping
/// an indoor pick; once every idea has been replaced they come around again.
/// At most one pick is a dated event here too. An idea with no alternative
/// stays.
pub fn picks_with_replacements<'a>(
    bank: &'a IdeaBank,
    date: Date,
    weather: &DayWeather,
    replaced: &[String],
) -> Vec<&'a Idea> {
    let mut picks = daily_picks(bank, date, weather);
    for (index, title) in replaced.iter().enumerate() {
        // The forecast or the sheet may have changed the picks since.
        let Some(slot) = picks.iter().position(|pick| pick.title == *title) else {
            continue;
        };
        let others = || {
            picks
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != slot)
                .map(|(_, pick)| *pick)
        };
        let has_dated = others().any(|pick| pick.window.is_some());
        let has_indoor = others().any(|pick| pick.setting != Setting::Outdoor);
        let replacement = bank
            .ideas
            .iter()
            .filter(|idea| is_eligible(idea, bank.conditions, date, weather))
            .filter(|idea| !picks.iter().any(|pick| pick.title == idea.title))
            .filter(|idea| !(has_dated && idea.window.is_some()))
            .min_by_key(|idea| {
                (
                    // `None`, not replaced yet, sorts first.
                    replaced[..index].iter().rposition(|t| *t == idea.title),
                    !has_indoor && idea.setting == Setting::Outdoor,
                    rank(date, &idea.title),
                )
            });
        if let Some(replacement) = replacement {
            picks[slot] = replacement;
        }
    }
    picks
}

// --- Store and cache ------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum IdeasPanelState {
    Fresh(IdeaBank),
    Stale { bank: IdeaBank, age: Duration },
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct IdeasCacheSnapshot {
    pub bank: Option<IdeaBank>,
    pub fetched_at_unix: Option<i64>,
    /// Absent in caches written before ideas could be replaced.
    #[serde(default)]
    pub replaced: ReplacedIdeas,
}

/// Titles of the ideas replaced on one local date, oldest first.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ReplacedIdeas {
    /// `YYYY-MM-DD`; blank before the first replacement.
    pub date: String,
    pub titles: Vec<String>,
}

#[derive(Debug, Default)]
pub struct IdeasStore {
    bank: Option<IdeaBank>,
    fetched_at: Option<OffsetDateTime>,
    replaced: ReplacedIdeas,
}

impl IdeasStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_success(&mut self, bank: IdeaBank, now: OffsetDateTime) {
        self.bank = Some(bank);
        self.fetched_at = Some(now);
    }

    /// Replaces the pick `title` for the rest of `date`.
    pub fn replace_pick(&mut self, title: String, date: Date) {
        let date = date.to_string();
        if self.replaced.date != date {
            self.replaced = ReplacedIdeas {
                date,
                titles: Vec::new(),
            };
        }
        self.replaced.titles.push(title);
    }

    /// Ideas replaced on `date`, for [`picks_with_replacements`].
    pub fn replaced_on(&self, date: Date) -> &[String] {
        if self.replaced.date == date.to_string() {
            &self.replaced.titles
        } else {
            &[]
        }
    }

    pub fn state(&self, now: OffsetDateTime) -> IdeasPanelState {
        match (&self.bank, self.fetched_at) {
            (Some(bank), Some(fetched_at)) => {
                let age = (now - fetched_at).max(Duration::ZERO);
                if age <= IDEAS_STALE_AFTER {
                    IdeasPanelState::Fresh(bank.clone())
                } else {
                    IdeasPanelState::Stale {
                        bank: bank.clone(),
                        age,
                    }
                }
            }
            _ => IdeasPanelState::Unavailable,
        }
    }

    pub fn export_snapshot(&self) -> IdeasCacheSnapshot {
        IdeasCacheSnapshot {
            bank: self.bank.clone(),
            fetched_at_unix: self.fetched_at.map(OffsetDateTime::unix_timestamp),
            replaced: self.replaced.clone(),
        }
    }

    pub fn restore_snapshot(&mut self, snapshot: IdeasCacheSnapshot) {
        self.replaced = snapshot.replaced;
        let fetched_at = snapshot
            .fetched_at_unix
            .and_then(|unix| OffsetDateTime::from_unix_timestamp(unix).ok());
        if let (Some(bank), Some(fetched_at)) = (snapshot.bank, fetched_at) {
            self.bank = Some(bank);
            self.fetched_at = Some(fetched_at);
        }
    }
}

pub fn pick_titles<'a>(picks: Option<&[&'a Idea]>) -> Vec<&'a str> {
    picks
        .unwrap_or_default()
        .iter()
        .map(|idea| idea.title.as_str())
        .collect()
}

/// Second line of a pick: duration and setting, e.g. `2 h · ute`.
pub fn idea_subtitle(idea: &Idea, lang: Language) -> String {
    if idea.duration.is_empty() {
        lang.setting(idea.setting).to_string()
    } else {
        format!("{} · {}", idea.duration, lang.setting(idea.setting))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;

    fn idea(title: &str) -> Idea {
        Idea {
            title: title.to_string(),
            details: String::new(),
            duration: String::new(),
            months: 0x0FFF,
            window: None,
            setting: Setting::Indoor,
            min_temp_c: None,
            max_temp_c: None,
            needs_dry: false,
            needs: None,
            days: DayFilter::Any,
            last_done: None,
        }
    }

    fn bank(ideas: Vec<Idea>) -> IdeaBank {
        IdeaBank {
            ideas,
            ..IdeaBank::default()
        }
    }

    fn titles(picks: &[&Idea]) -> Vec<String> {
        picks.iter().map(|idea| idea.title.clone()).collect()
    }

    #[test]
    fn parses_month_lists_and_ranges_that_wrap_over_new_year() {
        assert_eq!(parse_months(""), Some(0x0FFF));
        assert_eq!(parse_months("dec-mar"), Some(0b1000_0000_0111));
        assert_eq!(parse_months("jun–aug"), Some(0b0000_1110_0000));
        assert_eq!(parse_months("maj, sep"), Some(0b0001_0001_0000));
        assert_eq!(parse_months("December"), Some(0b1000_0000_0000));
        assert_eq!(parse_months("dec"), Some(1 << 11));
        assert_eq!(parse_months("vinter"), None);
    }

    #[test]
    fn parses_single_days_and_windows_and_rejects_impossible_dates() {
        assert_eq!(parse_window(""), Ok(None));
        assert_eq!(
            parse_window("30 apr"),
            Ok(Some(DateWindow {
                start: (4, 30),
                end: (4, 30)
            }))
        );
        let window = parse_window("29 nov - 2 jan").unwrap().unwrap();
        assert!(window.contains(date(2026, 12, 20)));
        assert!(window.contains(date(2027, 1, 2)));
        assert!(!window.contains(date(2027, 1, 3)));
        assert!(!window.contains(date(2026, 11, 28)));
        assert_eq!(window.len_days(), 35);
        assert_eq!(parse_window("31 apr"), Err(InvalidCell));
        assert_eq!(parse_window("snart"), Err(InvalidCell));
    }

    const IDEAS_CSV: &str = "\
\"Idé\",\"Detaljer\",\"Länk\",\"Månader\",\"Datum\",\"Miljö\",\"Min °C\",\"Max °C\",\"Regn\",\"Kräver\",\"Tid\",\"Dagar\",\"Senast gjort\",\"Aktiv\"\r
\"Skridsko\",\"Kolla isen, \"\"säker\"\"\nis.\",\"\",\"dec-mar\",\"\",\"Ute\",\"-15\",\"3\",\"Torrt\",\"Is\",\"Halvdag\",\"Helg\",\"\",\"Ja\"\r
\"Bio\",\"\",\"\",\"\",\"\",\"Inne\",\"\",\"\",\"Alla\",\"\",\"2 h\",\"Alla\",\"2026-12-01\",\"Ja\"
\"Gammal idé\",\"\",\"\",\"\",\"\",\"Inne\",\"\",\"\",\"Alla\",\"\",\"\",\"\",\"\",\"Nej\"
\"Trasig\",\"\",\"\",\"vinter\",\"\",\"Inne\"
Kort rad
,tom titel
\"Text-minus\",\"\",\"\",\"\",\"\",\"Ute\",\"−5,5\",\"10\"
";

    const CONDITIONS_CSV: &str =
        "\"Förhållande\",\"Värde\"\n\"Snö på marken\",\"Nej\"\n\"Isen är säker\",\"Ja\"\n";

    #[test]
    fn parses_the_sheet_skipping_inactive_blank_and_unreadable_rows() {
        let bank = parse_idea_sheets(IDEAS_CSV, Some(CONDITIONS_CSV)).expect("valid sheet");
        assert_eq!(
            bank.ideas
                .iter()
                .map(|i| i.title.as_str())
                .collect::<Vec<_>>(),
            ["Skridsko", "Bio", "Kort rad", "Text-minus"]
        );
        assert_eq!(bank.skipped_rows, 1);
        assert_eq!(
            bank.conditions,
            Conditions {
                snow_on_ground: false,
                ice_safe: true
            }
        );
        let skate = &bank.ideas[0];
        assert_eq!(skate.setting, Setting::Outdoor);
        assert_eq!(
            (skate.min_temp_c, skate.max_temp_c),
            (Some(-15.0), Some(3.0))
        );
        assert_eq!(skate.details, "Kolla isen, \"säker\"\nis.");
        assert!(skate.needs_dry);
        assert_eq!(skate.needs, Some(Needs::Ice));
        assert_eq!(skate.days, DayFilter::Weekend);
        assert_eq!(bank.ideas[1].last_done.as_deref(), Some("2026-12-01"));
        assert_eq!(bank.ideas[2].setting, Setting::Either);
        assert_eq!(bank.ideas[3].min_temp_c, Some(-5.5));
    }

    #[test]
    fn a_response_without_the_ideas_tab_or_title_column_is_an_error() {
        assert!(matches!(
            parse_idea_sheets("", None),
            Err(IdeasFetchError::MissingData(_))
        ));
        assert!(matches!(
            parse_idea_sheets("\"Namn\"\n\"Bio\"\n", None),
            Err(IdeasFetchError::MissingData(_))
        ));
        assert!(matches!(
            parse_idea_sheets("\"Idé\"\n\"Bio", None),
            Err(IdeasFetchError::Malformed(_))
        ));
        let without_conditions = parse_idea_sheets(IDEAS_CSV, None).expect("valid sheet");
        assert_eq!(without_conditions.conditions, Conditions::default());
    }

    #[test]
    fn picks_three_and_the_same_three_for_the_same_date() {
        let bank = bank((0..20).map(|n| idea(&format!("idé {n}"))).collect());
        let day = date(2026, 12, 20);
        let first = daily_picks(&bank, day, &DayWeather::default());
        assert_eq!(first.len(), DAILY_PICKS);
        assert_eq!(first, daily_picks(&bank, day, &DayWeather::default()));
        let other_days: Vec<_> = (1..=10)
            .map(|offset| {
                titles(&daily_picks(
                    &bank,
                    day + jiff::Span::new().days(offset),
                    &DayWeather::default(),
                ))
            })
            .collect();
        assert!(other_days.iter().any(|picks| *picks != titles(&first)));
    }

    #[test]
    fn adding_an_idea_changes_at_most_one_pick() {
        let mut ideas: Vec<Idea> = (0..20).map(|n| idea(&format!("idé {n}"))).collect();
        let day = date(2026, 12, 20);
        let before = titles(&daily_picks(
            &bank(ideas.clone()),
            day,
            &DayWeather::default(),
        ));
        ideas.push(idea("ny idé"));
        let after = titles(&daily_picks(&bank(ideas), day, &DayWeather::default()));
        let kept = before.iter().filter(|title| after.contains(title)).count();
        assert!(kept >= DAILY_PICKS - 1);
    }

    #[test]
    fn season_window_weekday_needs_and_recently_done_filter_ideas() {
        let day = date(2026, 12, 21); // Monday
        let mut summer = idea("sommar");
        summer.months = parse_months("jun-aug").unwrap();
        let mut easter = idea("valborg");
        easter.window = parse_window("30 apr").unwrap();
        let mut weekend = idea("helg");
        weekend.days = DayFilter::Weekend;
        let mut snow = idea("pulka");
        snow.needs = Some(Needs::Snow);
        let mut done = idea("nyss gjort");
        done.last_done = Some("2026-12-01".to_string());
        let mut done_long_ago = idea("länge sedan");
        done_long_ago.last_done = Some("2026-11-01".to_string());
        let bank = bank(vec![
            summer,
            easter,
            weekend,
            snow,
            done,
            done_long_ago,
            idea("bio"),
        ]);
        let mut picks = titles(&daily_picks(&bank, day, &DayWeather::default()));
        picks.sort();
        assert_eq!(picks, ["bio", "länge sedan"]);

        let mut with_snow = bank.clone();
        with_snow.conditions.snow_on_ground = true;
        assert!(
            titles(&daily_picks(&with_snow, day, &DayWeather::default()))
                .contains(&"pulka".to_string())
        );
        assert!(
            titles(&daily_picks(
                &bank,
                date(2026, 12, 19),
                &DayWeather::default()
            ))
            .contains(&"helg".to_string())
        );
    }

    #[test]
    fn outdoor_ideas_follow_rain_and_daytime_temperature_but_indoor_ones_do_not() {
        let day = date(2026, 12, 20);
        let mut dry_walk = idea("promenad");
        dry_walk.setting = Setting::Outdoor;
        dry_walk.needs_dry = true;
        let mut skating = idea("skridsko");
        skating.setting = Setting::Outdoor;
        skating.min_temp_c = Some(-15.0);
        skating.max_temp_c = Some(3.0);
        let mut indoor = idea("museum");
        indoor.needs_dry = true;
        indoor.max_temp_c = Some(0.0);
        let bank = bank(vec![dry_walk, skating, indoor]);

        let wet_and_mild = DayWeather {
            dry: Some(false),
            temp_c: Some((4.0, 7.0)),
        };
        assert_eq!(titles(&daily_picks(&bank, day, &wet_and_mild)), ["museum"]);
        let dry_and_cold = DayWeather {
            dry: Some(true),
            temp_c: Some((-6.0, -1.0)),
        };
        assert_eq!(daily_picks(&bank, day, &dry_and_cold).len(), 3);
        let too_cold = DayWeather {
            dry: Some(true),
            temp_c: Some((-20.0, -12.0)),
        };
        assert!(!titles(&daily_picks(&bank, day, &too_cold)).contains(&"skridsko".to_string()));
        // Unknown weather never rules an idea out.
        assert_eq!(daily_picks(&bank, day, &DayWeather::default()).len(), 3);
    }

    #[test]
    fn at_most_one_dated_event_is_picked_first_and_the_shortest_window_wins() {
        let day = date(2026, 12, 13);
        let mut market = idea("julmarknad");
        market.window = parse_window("29 nov - 23 dec").unwrap();
        let mut lucia = idea("lucia");
        lucia.window = parse_window("13 dec").unwrap();
        let mut ideas = vec![market, lucia];
        ideas.extend((0..10).map(|n| idea(&format!("idé {n}"))));
        let picks = titles(&daily_picks(&bank(ideas), day, &DayWeather::default()));
        assert_eq!(picks[0], "lucia");
        assert!(!picks.contains(&"julmarknad".to_string()));
        assert_eq!(picks.len(), 3);
    }

    #[test]
    fn at_least_one_pick_is_indoor_when_any_eligible_idea_is() {
        let mut ideas: Vec<Idea> = (0..30)
            .map(|n| {
                let mut outdoor = idea(&format!("ute {n}"));
                outdoor.setting = Setting::Outdoor;
                outdoor
            })
            .collect();
        ideas.push(idea("enda inne"));
        let bank = bank(ideas);
        for offset in 0..60 {
            let day = date(2026, 1, 1) + jiff::Span::new().days(offset);
            let picks = daily_picks(&bank, day, &DayWeather::default());
            assert_eq!(picks.len(), 3);
            assert!(
                picks.iter().any(|pick| pick.setting != Setting::Outdoor),
                "{day}"
            );
        }
    }

    #[test]
    fn a_failed_poll_keeps_the_last_bank_and_marks_it_stale_and_the_cache_round_trips() {
        let now = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
        let mut store = IdeasStore::new();
        assert_eq!(store.state(now), IdeasPanelState::Unavailable);
        store.record_success(bank(vec![idea("bio")]), now);
        assert!(matches!(
            store.state(now + Duration::minutes(30)),
            IdeasPanelState::Fresh(_)
        ));
        assert!(matches!(
            store.state(now + IDEAS_STALE_AFTER + Duration::minutes(1)),
            IdeasPanelState::Stale { .. }
        ));
        let mut restored = IdeasStore::new();
        restored.restore_snapshot(store.export_snapshot());
        assert_eq!(restored.state(now), store.state(now));
    }

    fn replaced(titles: &[&str]) -> Vec<String> {
        titles.iter().map(|title| title.to_string()).collect()
    }

    #[test]
    fn a_replaced_pick_gets_a_new_idea_in_its_slot_and_the_others_stay() {
        let bank = bank((0..20).map(|n| idea(&format!("idé {n}"))).collect());
        let day = date(2026, 12, 26);
        let weather = DayWeather::default();
        let mut shown = titles(&daily_picks(&bank, day, &weather));
        let mut seen = shown.clone();
        let mut dismissed = Vec::new();
        // 17 replacements use up all 20 ideas without repeating one.
        for step in 0..17 {
            let slot = step % DAILY_PICKS;
            dismissed.push(shown[slot].clone());
            let next = titles(&picks_with_replacements(&bank, day, &weather, &dismissed));
            for other in (0..DAILY_PICKS).filter(|other| *other != slot) {
                assert_eq!(next[other], shown[other]);
            }
            assert!(!seen.contains(&next[slot]), "{} came back", next[slot]);
            seen.push(next[slot].clone());
            shown = next;
        }
        // Then the one replaced longest ago returns.
        dismissed.push(shown[0].clone());
        let next = titles(&picks_with_replacements(&bank, day, &weather, &dismissed));
        assert_eq!(next[0], dismissed[0]);
    }

    #[test]
    fn a_replacement_fits_the_day_and_a_pick_without_alternatives_stays() {
        let day = date(2026, 12, 26);
        let weather = DayWeather::default();
        let mut summer = idea("sommar");
        summer.months = parse_months("jun-aug").unwrap();
        let mut ideas = vec![idea("a"), idea("b"), idea("c"), summer];
        let dismissed = replaced(&["a"]);
        let picks = |ideas: &[Idea], dismissed: &[String]| {
            titles(&picks_with_replacements(
                &bank(ideas.to_vec()),
                day,
                &weather,
                dismissed,
            ))
        };
        assert_eq!(picks(&ideas, &dismissed), picks(&ideas, &[]));
        ideas.push(idea("d"));
        let before = picks(&ideas, &[]);
        let after = picks(&ideas, &before[..1]);
        assert!(!before.contains(&after[0]));
        assert_ne!(after[0], "sommar");
        // An idea that is no longer among the picks is not replaced.
        assert_eq!(picks(&ideas, &replaced(&["borttagen"])), before);
    }

    #[test]
    fn replacements_keep_one_indoor_pick_and_at_most_one_dated_event() {
        let day = date(2026, 12, 26);
        let weather = DayWeather::default();
        let mut ideas: Vec<Idea> = (0..12).map(|n| idea(&format!("ute {n}"))).collect();
        for idea in &mut ideas {
            idea.setting = Setting::Outdoor;
        }
        ideas.push(idea("inne 1"));
        ideas.push(idea("inne 2"));
        for n in 0..3 {
            let mut event = idea(&format!("marknad {n}"));
            event.setting = Setting::Outdoor;
            event.window = parse_window("20 dec - 30 dec").unwrap();
            ideas.push(event);
        }
        let bank = bank(ideas);
        let indoor = |picks: &[&Idea]| {
            picks
                .iter()
                .find(|pick| pick.setting != Setting::Outdoor)
                .map(|pick| pick.title.clone())
        };
        let first = indoor(&daily_picks(&bank, day, &weather)).expect("an indoor pick");
        let picks = picks_with_replacements(&bank, day, &weather, std::slice::from_ref(&first));
        let second = indoor(&picks).expect("the other indoor idea");
        assert_ne!(first, second);

        let mut dismissed = Vec::new();
        for step in 0..30 {
            let picks = picks_with_replacements(&bank, day, &weather, &dismissed);
            assert_eq!(picks.len(), DAILY_PICKS);
            assert!(picks.iter().filter(|pick| pick.window.is_some()).count() <= 1);
            dismissed.push(picks[step % DAILY_PICKS].title.clone());
        }
    }

    #[test]
    fn replacements_last_for_their_date_and_survive_a_restart() {
        let day = date(2026, 12, 26);
        let mut store = IdeasStore::new();
        store.replace_pick("bio".to_string(), day);
        store.replace_pick("museum".to_string(), day);
        store.record_success(bank(vec![idea("bio")]), OffsetDateTime::UNIX_EPOCH);
        let mut restored = IdeasStore::new();
        restored.restore_snapshot(store.export_snapshot());
        assert_eq!(restored.replaced_on(day), ["bio", "museum"]);

        let tomorrow = date(2026, 12, 27);
        assert!(restored.replaced_on(tomorrow).is_empty());
        restored.replace_pick("fika".to_string(), tomorrow);
        assert_eq!(restored.replaced_on(tomorrow), ["fika"]);
        assert!(restored.replaced_on(day).is_empty());

        let old: IdeasCacheSnapshot =
            serde_json::from_str(r#"{"bank":null,"fetched_at_unix":null}"#).expect("old cache");
        assert_eq!(old.replaced, ReplacedIdeas::default());
    }

    #[test]
    fn day_weather_uses_todays_rain_peak_and_daytime_temperatures_only() {
        use crate::weather::{DayRain, PrecipKind, WeatherReading};
        let clock = LocalClock {
            year: 2026,
            month: 12,
            day: 20,
            hour: 9,
            minute: 0,
            second: 0,
        };
        let reading = |date: time::Date, pct: u8| WeatherPanelState::Fresh {
            reading: WeatherReading {
                temp_c: 1.0,
                precip_probability_pct: 0,
                precip_kind: PrecipKind::Rain,
                day_rain: Some(DayRain {
                    date,
                    max_probability_pct: pct,
                    kind: PrecipKind::Snow,
                    hourly_pct: [None; 24],
                    daytime_temp_c: Some((-3.0, 1.5)),
                }),
                humidity_pct: None,
                observed_at: time::macros::datetime!(2026-12-20 08:00:00 UTC),
            },
            age: Duration::minutes(1),
        };
        let today = time::macros::date!(2026 - 12 - 20);
        assert_eq!(
            day_weather(&reading(today, 60), &clock),
            DayWeather {
                dry: Some(false),
                temp_c: Some((-3.0, 1.5))
            }
        );
        assert_eq!(day_weather(&reading(today, 49), &clock).dry, Some(true));
        let yesterday = time::macros::date!(2026 - 12 - 19);
        assert_eq!(
            day_weather(&reading(yesterday, 60), &clock),
            DayWeather::default()
        );
        assert_eq!(
            day_weather(&WeatherPanelState::Unavailable, &clock),
            DayWeather::default()
        );
    }
}
