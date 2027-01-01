use crate::board_config::TransitMode;
use crate::calendar::CALENDAR_PANEL_ID;
use crate::clock::LocalClock;
use crate::daylight::DaylightWindow;
use crate::departures::{Departure, DeparturesPanelState};
use crate::ideas::IDEAS_PANEL_ID;
use crate::lang::Language;
use crate::standings::StandingsPanelState;
use crate::touch::TouchTarget;
use crate::weather::WeatherPanelState;

/// Spec floor for touch targets (`req-touch-performance`). On the 224 PPI
/// Touch Display 2 this is only ~5.4 mm, so every glance-view target is
/// sized well above it; the constant stays the verified minimum.
pub const MIN_TOUCH_TARGET_PX: f32 = 48.0;

// Glance-view geometry, in logical pixels of the 1200×1920 portrait panel
// (~0.113 mm per pixel). Sizes are chosen for reading at 2–3 m: the leave-in
// hero figure is ~13 mm tall, secondary text ~4 mm.
pub const SCREEN_MARGIN_X: f32 = 24.0;
pub const HEADER_HEIGHT: f32 = 236.0;
pub const STATION_HEADER_HEIGHT: f32 = 64.0;
pub const STATION_CARD_PADDING_Y: f32 = 20.0;
pub const HERO_ROW_HEIGHT: f32 = 148.0;
pub const SECONDARY_ROW_HEIGHT: f32 = 72.0;
/// Further line/destination groups shown under the hero row.
pub const MAX_SECONDARY_GROUPS: usize = 2;
/// Countdowns listed after a group's first one ("sedan 3 · 11 · 19 min").
pub const MAX_FOLLOWING_COUNTDOWNS: usize = 3;
pub const DISRUPTION_LINE_HEIGHT: f32 = 40.0;
pub const DISRUPTION_MAX_LINES: usize = 2;
const DISRUPTION_PADDING: f32 = 12.0;
const DISRUPTION_WRAP_CHARS: usize = 60;
pub const STATION_PANEL_GAP: f32 = 20.0;
pub const DAYLIGHT_STRIP_HEIGHT: f32 = 150.0;
const EXPANDED_DETAIL_LINE_HEIGHT: f32 = 40.0;
const EXPANDED_DETAIL_PADDING: f32 = 16.0;
const EXPANDED_DISRUPTION_WRAP_CHARS: usize = 60;
pub const STANDINGS_HEADER_HEIGHT: f32 = 72.0;
pub const STANDINGS_COL_HEADER_HEIGHT: f32 = 40.0;
pub const STANDINGS_ROW_HEIGHT: f32 = 52.0;
const STANDINGS_BODY_HEIGHT: f32 = 680.0;
const MAX_INLINE_DISRUPTION_CHARS: usize = 40;

pub fn format_local_date(clock: &LocalClock, lang: Language) -> String {
    let parsed = i8::try_from(clock.month)
        .ok()
        .zip(i8::try_from(clock.day).ok())
        .and_then(|(month, day)| jiff::civil::Date::new(clock.year, month, day).ok());

    let Some(date) = parsed else {
        return format!("{:04}-{:02}-{:02}", clock.year, clock.month, clock.day);
    };

    format!(
        "{} {} {}",
        lang.weekday_short(date.weekday()),
        date.day(),
        lang.month_short(date.month())
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClockWeatherDisplay {
    pub time_text: String,
    pub weather_text: String,
}

pub fn format_clock_weather_header(
    clock: &LocalClock,
    weather_state: &WeatherPanelState,
) -> ClockWeatherDisplay {
    let time_text = format!("{:02}:{:02}:{:02}", clock.hour, clock.minute, clock.second);

    let weather_text = match weather_state {
        WeatherPanelState::Fresh { reading, age } => format!(
            "{:.0}°C  {}% {} ({}m)",
            reading.temp_c,
            reading.precip_probability_pct,
            reading.precip_kind.label(),
            age.whole_minutes()
        ),
        WeatherPanelState::Stale { reading, age } => format!(
            "{:.0}°C  {}% {} (stale, {}m old)",
            reading.temp_c,
            reading.precip_probability_pct,
            reading.precip_kind.label(),
            age.whole_minutes()
        ),
        WeatherPanelState::Unavailable => "weather unavailable".to_string(),
    };

    ClockWeatherDisplay {
        time_text,
        weather_text,
    }
}

pub fn weather_precip_probability(state: &WeatherPanelState) -> u8 {
    match state {
        WeatherPanelState::Fresh { reading, .. } | WeatherPanelState::Stale { reading, .. } => {
            reading.precip_probability_pct
        }
        WeatherPanelState::Unavailable => 0,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DaylightStripDisplay {
    pub civil_dawn_text: String,
    pub sunrise_text: String,
    pub sunset_text: String,
    pub civil_dusk_text: String,
    pub duration_text: String,
    pub trend: Option<DaylightTrend>,
    pub sunrise_trend: Option<DaylightTrend>,
    pub sunset_trend: Option<DaylightTrend>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaylightTrendDirection {
    Longer,
    Shorter,
    Unchanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaylightTrend {
    pub direction: DaylightTrendDirection,
    pub text: String,
}

pub fn format_daylight_trend(change: jiff::SignedDuration) -> DaylightTrend {
    let minutes = (change.as_secs_f64() / 60.0).round() as i64;
    let (direction, sign) = match minutes.signum() {
        1 => (DaylightTrendDirection::Longer, "+"),
        -1 => (DaylightTrendDirection::Shorter, ""),
        _ => (DaylightTrendDirection::Unchanged, ""),
    };
    DaylightTrend {
        direction,
        text: format!("{sign}{minutes} min"),
    }
}

fn format_hhmm(datetime: jiff::civil::DateTime) -> String {
    format!("{:02}:{:02}", datetime.hour(), datetime.minute())
}

pub fn format_daylight_strip(window: &DaylightWindow, lang: Language) -> DaylightStripDisplay {
    let duration_text = match window.daylight_duration() {
        Ok(span) => lang.daylight_duration(i64::from(span.get_hours()) * 60 + span.get_minutes()),
        Err(_) => lang.daylight_unavailable().to_string(),
    };

    DaylightStripDisplay {
        civil_dawn_text: format_hhmm(window.civil_dawn),
        sunrise_text: format_hhmm(window.sunrise),
        sunset_text: format_hhmm(window.sunset),
        civil_dusk_text: format_hhmm(window.civil_dusk),
        duration_text,
        trend: window
            .change_since_yesterday
            .map(|change| format_daylight_trend(change.total())),
        sunrise_trend: window
            .change_since_yesterday
            .map(|change| format_daylight_trend(change.sunrise)),
        sunset_trend: window
            .change_since_yesterday
            .map(|change| format_daylight_trend(change.sunset)),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeparturesPanelDisplay {
    pub lines: Vec<String>,
    pub stale_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpandedDepartureDetail {
    pub full_disruption: Option<String>,
    /// Countdowns in minutes of the next departures.
    pub upcoming: Vec<i64>,
}

pub const MAX_DEPARTURES_PER_PANEL: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountdownUrgency {
    Comfortable,
    LeaveNow,
    TooLate,
}

pub fn classify_countdown_urgency(countdown_min: i64) -> CountdownUrgency {
    if countdown_min < -1 {
        CountdownUrgency::TooLate
    } else if countdown_min <= 0 {
        CountdownUrgency::LeaveNow
    } else {
        CountdownUrgency::Comfortable
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StationHeaderMeta<'a> {
    pub name: &'a str,
    pub site_id: u32,
    pub mode: TransitMode,
    pub walk_time_min: u32,
}

pub fn format_countdown(countdown_min: i64, lang: Language) -> String {
    if countdown_min < -1 {
        lang.too_late().to_string()
    } else if countdown_min <= 0 {
        lang.leave_now().to_string()
    } else {
        format!("{} {countdown_min} min", lang.leave_in())
    }
}

fn truncate_inline_disruption(text: &str) -> String {
    if text.chars().count() <= MAX_INLINE_DISRUPTION_CHARS {
        return text.to_string();
    }
    let prefix: String = text.chars().take(MAX_INLINE_DISRUPTION_CHARS).collect();
    format!("{}…", prefix.trim_end())
}

fn format_departure_line(departure: &Departure) -> String {
    let countdown = format_countdown(departure.countdown_min, Language::Swedish);
    let disruption = departure
        .disruption
        .as_deref()
        .map(|text| format!("  ⚠ {}", truncate_inline_disruption(text)))
        .unwrap_or_default();
    format!(
        "{} {}  {}{}",
        departure.line, departure.destination, countdown, disruption
    )
}

pub fn departure_row_id(site_id: u32, line: &str, destination: &str) -> String {
    format!("{site_id}:{line}:{destination}")
}

pub fn format_expanded_departure_detail(
    state: &DeparturesPanelState,
    departure_id: &str,
) -> Option<ExpandedDepartureDetail> {
    let departures = match state {
        DeparturesPanelState::Fresh(departures)
        | DeparturesPanelState::Stale { departures, .. } => departures.as_slice(),
        DeparturesPanelState::Unavailable => return None,
    };
    if departures.is_empty() {
        return None;
    }

    let matching: Vec<&Departure> = departures
        .iter()
        .filter(|departure| {
            departure_row_id(departure.site_id, &departure.line, &departure.destination)
                == departure_id
        })
        .collect();

    let selected: Vec<&Departure> = if matching.is_empty() {
        departures.iter().collect()
    } else {
        matching
    };

    let full_disruption = selected
        .iter()
        .find_map(|departure| departure.disruption.clone());

    // Matches `group_departures`: a rider expanding this row wants to see
    // what they can still catch, not departures already gone. Falls back
    // to the raw list if every match is `TooLate`, same as there.
    let catchable: Vec<&&Departure> = selected
        .iter()
        .filter(|departure| countdown_tone(departure.countdown_min) != CountdownTone::TooLate)
        .collect();
    let upcoming_source: Vec<&Departure> = if catchable.is_empty() {
        selected.clone()
    } else {
        catchable.into_iter().copied().collect()
    };
    let upcoming = upcoming_source
        .iter()
        .take(3)
        .map(|departure| departure.countdown_min)
        .collect();

    Some(ExpandedDepartureDetail {
        full_disruption,
        upcoming,
    })
}

fn wrap_text(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        let word_len = word.chars().count();
        let current_len = current.chars().count();
        if !current.is_empty() && current_len + 1 + word_len > max_chars {
            lines.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

fn expanded_disruption_lines(detail: &ExpandedDepartureDetail) -> Vec<String> {
    detail
        .full_disruption
        .as_deref()
        .map(|disruption| wrap_text(disruption, EXPANDED_DISRUPTION_WRAP_CHARS))
        .unwrap_or_default()
}

fn expanded_detail_height(line_count: usize) -> f32 {
    if line_count == 0 {
        0.0
    } else {
        line_count as f32 * EXPANDED_DETAIL_LINE_HEIGHT + EXPANDED_DETAIL_PADDING
    }
}

/// How urgently the rider must act on a countdown; drives the glance view's
/// color coding (filled amber for "now", amber text when soon).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CountdownTone {
    Now,
    Soon,
    Later,
    TooLate,
}

pub const SOON_THRESHOLD_MIN: i64 = 5;

pub fn countdown_tone(countdown_min: i64) -> CountdownTone {
    match classify_countdown_urgency(countdown_min) {
        CountdownUrgency::TooLate => CountdownTone::TooLate,
        CountdownUrgency::LeaveNow => CountdownTone::Now,
        CountdownUrgency::Comfortable if countdown_min <= SOON_THRESHOLD_MIN => CountdownTone::Soon,
        CountdownUrgency::Comfortable => CountdownTone::Later,
    }
}

/// The large leave-in figure, split so the number can be drawn larger than
/// its lead and unit: `Gå om` `4` `min`, or a single `Gå nu` / `För sent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeroCountdown {
    pub lead: &'static str,
    pub value: String,
    pub unit: &'static str,
}

pub fn hero_countdown(countdown_min: i64, lang: Language) -> HeroCountdown {
    match classify_countdown_urgency(countdown_min) {
        CountdownUrgency::Comfortable => HeroCountdown {
            lead: lang.leave_in(),
            value: countdown_min.to_string(),
            unit: "min",
        },
        _ => HeroCountdown {
            lead: "",
            value: format_countdown(countdown_min, lang),
            unit: "",
        },
    }
}

/// "sedan 3 · 11 · 19 min" for the countdowns after a group's first one.
pub fn format_following_countdowns(following: &[i64], lang: Language) -> Option<String> {
    if following.is_empty() {
        return None;
    }
    let values: Vec<String> = following
        .iter()
        .take(MAX_FOLLOWING_COUNTDOWNS)
        .map(|countdown| (*countdown).max(0).to_string())
        .collect();
    Some(lang.then_in(&values.join(" · ")))
}

/// Departures of one line towards one destination, in time order.
#[derive(Debug, Clone, PartialEq)]
pub struct DepartureGroup {
    pub departure_id: String,
    pub line: String,
    pub destination: String,
    pub countdown_min: i64,
    pub following: Vec<i64>,
}

/// Groups a station's departures by line and destination, keeping the order
/// of each group's first departure. Departures the rider can no longer reach
/// ("För sent") are dropped unless nothing else is left, so the hero row is
/// always the next catchable departure.
pub fn group_departures(departures: &[Departure], site_id: u32) -> Vec<DepartureGroup> {
    let catchable: Vec<&Departure> = departures
        .iter()
        .filter(|departure| countdown_tone(departure.countdown_min) != CountdownTone::TooLate)
        .collect();
    let source: Vec<&Departure> = if catchable.is_empty() {
        departures.iter().collect()
    } else {
        catchable
    };

    let mut groups: Vec<DepartureGroup> = Vec::new();
    for departure in source {
        let departure_id = departure_row_id(site_id, &departure.line, &departure.destination);
        match groups
            .iter_mut()
            .find(|group| group.departure_id == departure_id)
        {
            Some(group) => group.following.push(departure.countdown_min),
            None => groups.push(DepartureGroup {
                departure_id,
                line: departure.line.clone(),
                destination: departure.destination.clone(),
                countdown_min: departure.countdown_min,
                following: Vec::new(),
            }),
        }
    }
    groups
}

/// The first distinct disruption text of a station, shown once per card
/// instead of on every row.
pub fn station_disruption(departures: &[Departure]) -> Option<&str> {
    departures
        .iter()
        .find_map(|departure| departure.disruption.as_deref())
}

fn clamp_disruption_lines(text: &str) -> Vec<String> {
    let mut lines = wrap_text(text, DISRUPTION_WRAP_CHARS);
    if lines.len() > DISRUPTION_MAX_LINES {
        lines.truncate(DISRUPTION_MAX_LINES);
        if let Some(last) = lines.last_mut() {
            last.push('…');
        }
    }
    lines
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExpandedDetailLayout {
    pub y: f32,
    pub height: f32,
    pub disruption_lines: Vec<String>,
    pub upcoming: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DepartureRowLayout {
    pub y: f32,
    pub height: f32,
    pub is_hero: bool,
    pub group: DepartureGroup,
    pub expanded: Option<ExpandedDetailLayout>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DisruptionLayout {
    pub y: f32,
    pub lines: Vec<String>,
}

/// Why a station card has no departure rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmptyDepartures {
    NoneScheduled,
    FeedUnavailable,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StationCardLayout {
    pub top: f32,
    pub bottom: f32,
    /// Age of the departures, only once they are stale.
    pub stale_age_min: Option<i64>,
    pub rows: Vec<DepartureRowLayout>,
    pub empty: Option<EmptyDepartures>,
    pub disruption: Option<DisruptionLayout>,
}

pub fn compute_station_layout(
    site_id: u32,
    state: &DeparturesPanelState,
    top: f32,
    expanded_departure: Option<&str>,
) -> StationCardLayout {
    let none_scheduled = |departures: &[Departure]| {
        departures
            .is_empty()
            .then_some(EmptyDepartures::NoneScheduled)
    };
    let (departures, stale_age_min, empty) = match state {
        DeparturesPanelState::Fresh(departures) => {
            (departures.as_slice(), None, none_scheduled(departures))
        }
        DeparturesPanelState::Stale { departures, age } => (
            departures.as_slice(),
            Some(age.whole_minutes()),
            none_scheduled(departures),
        ),
        DeparturesPanelState::Unavailable => {
            (&[][..], None, Some(EmptyDepartures::FeedUnavailable))
        }
    };

    let mut y = top + STATION_CARD_PADDING_Y + STATION_HEADER_HEIGHT;
    let mut rows = Vec::new();
    let mut expanded_disruption: Option<String> = None;

    if departures.is_empty() {
        y += SECONDARY_ROW_HEIGHT;
    } else {
        let groups = group_departures(departures, site_id);
        for (index, group) in groups
            .into_iter()
            .take(1 + MAX_SECONDARY_GROUPS)
            .enumerate()
        {
            let is_hero = index == 0;
            let height = if is_hero {
                HERO_ROW_HEIGHT
            } else {
                SECONDARY_ROW_HEIGHT
            };
            let row_y = y;
            y += height;

            let expanded = if expanded_departure == Some(group.departure_id.as_str()) {
                format_expanded_departure_detail(state, &group.departure_id).map(|detail| {
                    expanded_disruption = detail.full_disruption.clone();
                    let disruption_lines = expanded_disruption_lines(&detail);
                    let line_count =
                        disruption_lines.len() + usize::from(!detail.upcoming.is_empty());
                    let detail_height = expanded_detail_height(line_count);
                    let detail_y = y;
                    y += detail_height;
                    ExpandedDetailLayout {
                        y: detail_y,
                        height: detail_height,
                        disruption_lines,
                        upcoming: detail.upcoming,
                    }
                })
            } else {
                None
            };

            rows.push(DepartureRowLayout {
                y: row_y,
                height,
                is_hero,
                group,
                expanded,
            });
        }
    }

    // The expanded detail already carries its own disruption text; show the
    // first other one so a different group's disruption is not hidden.
    let disruption = departures
        .iter()
        .filter_map(|departure| departure.disruption.as_deref())
        .find(|text| expanded_disruption.as_deref() != Some(*text))
        .map(|text| {
            let lines = clamp_disruption_lines(text);
            let block_y = y + DISRUPTION_PADDING;
            y = block_y + lines.len() as f32 * DISRUPTION_LINE_HEIGHT;
            DisruptionLayout { y: block_y, lines }
        });

    let bottom = y + STATION_CARD_PADDING_Y;
    StationCardLayout {
        top,
        bottom,
        stale_age_min,
        rows,
        empty,
        disruption,
    }
}

pub fn format_departures_panel(state: &DeparturesPanelState) -> DeparturesPanelDisplay {
    let (departures, stale_note) = match state {
        DeparturesPanelState::Fresh(departures) => (departures.as_slice(), None),
        DeparturesPanelState::Stale { departures, age } => (
            departures.as_slice(),
            Some(format!("stale, {}m old", age.whole_minutes())),
        ),
        DeparturesPanelState::Unavailable => {
            return DeparturesPanelDisplay {
                lines: vec!["departures unavailable".to_string()],
                stale_note: None,
            };
        }
    };

    let mut lines: Vec<String> = departures
        .iter()
        .take(MAX_DEPARTURES_PER_PANEL)
        .map(format_departure_line)
        .collect();

    if lines.is_empty() {
        lines.push("no departures".to_string());
    }

    DeparturesPanelDisplay { lines, stale_note }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StandingsPanelDisplay {
    pub header: String,
    pub lines: Vec<String>,
    pub stale_note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandingsZone {
    Leader,
    European,
    MidTable,
    Relegation,
}

pub fn classify_standings_zone(position: u32, total_rows: usize) -> StandingsZone {
    if position == 1 {
        StandingsZone::Leader
    } else if (2..=4).contains(&position) {
        StandingsZone::European
    } else if total_rows >= 6 && (position as usize) > total_rows - 2 {
        StandingsZone::Relegation
    } else {
        StandingsZone::MidTable
    }
}

#[derive(Debug, Clone, Copy)]
pub struct StandingsRenderContext<'a> {
    pub competition_label: &'a str,
    pub panel_count: usize,
    pub active_index: usize,
    pub followed_team: Option<&'a str>,
}

/// Ids of the bottom panels in tap order. The first one is what the area
/// shows until someone taps it, so the calendar leads whenever there is one.
pub fn bottom_panel_ids<'a>(
    has_calendar: bool,
    competition_ids: impl IntoIterator<Item = &'a str>,
    has_ideas: bool,
) -> Vec<&'a str> {
    has_calendar
        .then_some(CALENDAR_PANEL_ID)
        .into_iter()
        .chain(competition_ids)
        .chain(has_ideas.then_some(IDEAS_PANEL_ID))
        .collect()
}

/// The panel picked by tapping, or the first one when none is picked or the
/// picked one is gone (e.g. a league whose season just ended).
pub fn selected_panel_index(tapped_index: Option<usize>, panel_count: usize) -> usize {
    tapped_index
        .filter(|&index| index < panel_count)
        .unwrap_or(0)
}

pub const MAX_STANDINGS_ROWS_PER_PANEL: usize = 24;

fn name_words(name: &str) -> Vec<String> {
    name.split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Whole-word, case-insensitive match of a configured team against a
/// provider team name: "Milan" matches "AC Milan" but not
/// "FC Internazionale Milano"; "Hammarby" matches "Hammarby IF".
pub fn team_matches(followed: &str, team: &str) -> bool {
    let wanted = name_words(followed);
    if wanted.is_empty() {
        return false;
    }
    name_words(team)
        .windows(wanted.len())
        .any(|window| window == wanted.as_slice())
}

/// One visible line of the standings table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StandingsLine {
    /// Index into the provider's rows, and whether it is the followed team.
    Row { index: usize, followed: bool },
    /// Rows omitted between the top of the table and the followed team.
    Gap,
}

/// Picks `visible` lines from a table: the top of the table, unless the
/// followed team falls below it, in which case the bottom lines become a
/// gap followed by the team and its neighbours. Provider order is kept.
pub fn select_standings_lines(
    teams: &[&str],
    visible: usize,
    followed_team: Option<&str>,
) -> Vec<StandingsLine> {
    let followed_index = followed_team
        .and_then(|followed| teams.iter().position(|team| team_matches(followed, team)));
    let row = |index: usize| StandingsLine::Row {
        index,
        followed: Some(index) == followed_index,
    };
    let visible = visible.min(teams.len());

    match followed_index {
        Some(target) if target >= visible && visible >= 3 => {
            // Keep at least one top row: drop the following, then the
            // preceding neighbour when the tail would not fit.
            let max_tail = visible - 2;
            let mut tail_start = target - 1;
            let mut tail_end = (target + 1).min(teams.len() - 1);
            if tail_end - tail_start + 1 > max_tail {
                tail_end = target;
            }
            if tail_end - tail_start + 1 > max_tail {
                tail_start = target;
            }
            let tail_len = tail_end - tail_start + 1;
            let top_len = visible - 1 - tail_len;
            let mut lines: Vec<StandingsLine> = (0..top_len).map(row).collect();
            if tail_start > top_len {
                lines.push(StandingsLine::Gap);
            }
            lines.extend((tail_start..=tail_end).map(row));
            lines
        }
        Some(target) if target >= visible && visible > 0 => {
            (target + 1 - visible..=target).map(row).collect()
        }
        _ => (0..visible).map(row).collect(),
    }
}

pub fn format_standings_panel(
    competition_label: &str,
    state: &StandingsPanelState,
) -> StandingsPanelDisplay {
    let (rows, stale_note) = match state {
        StandingsPanelState::Fresh(rows) => (rows.as_slice(), None),
        StandingsPanelState::Stale { rows, age } => (
            rows.as_slice(),
            Some(format!("stale, {}m old", age.whole_minutes())),
        ),
        StandingsPanelState::Unavailable => {
            return StandingsPanelDisplay {
                header: competition_label.to_string(),
                lines: vec!["standings unavailable".to_string()],
                stale_note: None,
            };
        }
    };

    let header = rows
        .first()
        .map(|row| format!("{}  {}", row.competition, row.season))
        .unwrap_or_else(|| competition_label.to_string());

    let mut lines: Vec<String> = rows
        .iter()
        .take(MAX_STANDINGS_ROWS_PER_PANEL)
        .map(|row| {
            format!(
                "{}. {}  P{} GD{:+} {}pts",
                row.position, row.team, row.played, row.goal_difference, row.points
            )
        })
        .collect();

    if lines.is_empty() {
        lines.push("no standings".to_string());
    }

    StandingsPanelDisplay {
        header,
        lines,
        stale_note,
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HitRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl HitRect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.width && y >= self.y && y < self.y + self.height
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DashboardHitRegion {
    pub rect: HitRect,
    pub target: TouchTarget,
}

#[derive(Debug, Clone, Copy)]
pub struct StationLayoutInput<'a> {
    pub site_id: u32,
    pub state: &'a DeparturesPanelState,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DashboardLayout {
    pub station_tops: Vec<f32>,
    pub stations: Vec<StationCardLayout>,
    pub daylight_top: f32,
    pub standings_top: f32,
    pub hit_regions: Vec<DashboardHitRegion>,
}

/// x where the header's weather block (and its stale-refetch target) starts.
pub fn weather_header_x(screen_width: f32) -> f32 {
    screen_width / 2.0
}

#[allow(clippy::too_many_arguments)]
pub fn compute_dashboard_layout(
    screen_width: f32,
    weather_is_stale: bool,
    stations: &[StationLayoutInput<'_>],
    expanded_departure: Option<&str>,
    standings_is_stale: bool,
    standings_panel_count: usize,
    standings_current_index: usize,
    active_competition_id: &str,
) -> DashboardLayout {
    let mut hit_regions = Vec::new();
    let weather_x = weather_header_x(screen_width);

    hit_regions.push(DashboardHitRegion {
        rect: HitRect {
            x: 0.0,
            y: 0.0,
            width: weather_x,
            height: HEADER_HEIGHT,
        },
        target: TouchTarget::Header,
    });
    hit_regions.push(DashboardHitRegion {
        rect: HitRect {
            x: weather_x,
            y: 0.0,
            width: screen_width - weather_x,
            height: HEADER_HEIGHT,
        },
        target: if weather_is_stale {
            TouchTarget::StalePanel {
                provider: "weather".to_string(),
            }
        } else {
            TouchTarget::Header
        },
    });

    let mut y = HEADER_HEIGHT + STATION_PANEL_GAP;
    let mut station_tops = Vec::with_capacity(stations.len());
    let mut station_layouts = Vec::with_capacity(stations.len());

    for station in stations {
        station_tops.push(y);
        let card = compute_station_layout(station.site_id, station.state, y, expanded_departure);

        if matches!(station.state, DeparturesPanelState::Stale { .. }) {
            hit_regions.push(DashboardHitRegion {
                rect: HitRect {
                    x: 0.0,
                    y,
                    width: screen_width,
                    height: STATION_CARD_PADDING_Y + STATION_HEADER_HEIGHT,
                },
                target: TouchTarget::StalePanel {
                    provider: format!("departures:{}", station.site_id),
                },
            });
        }

        for row in &card.rows {
            hit_regions.push(DashboardHitRegion {
                rect: HitRect {
                    x: 0.0,
                    y: row.y,
                    width: screen_width,
                    height: row.height,
                },
                target: TouchTarget::DepartureRow {
                    departure_id: row.group.departure_id.clone(),
                },
            });
        }

        y = card.bottom + STATION_PANEL_GAP;
        station_layouts.push(card);
    }

    let daylight_top = y;
    let standings_top = daylight_top + DAYLIGHT_STRIP_HEIGHT;

    let football_target = TouchTarget::FootballPanel {
        panel_count: standings_panel_count,
        current_index: standings_current_index,
    };
    // `standings_panel_count == 0` means neither a competition nor the
    // calendar has a panel to show, so `render_flat_dashboard` draws
    // nothing in this area at all - no hit region belongs over blank space.
    if standings_panel_count > 0 {
        if standings_is_stale {
            hit_regions.push(DashboardHitRegion {
                rect: HitRect {
                    x: 0.0,
                    y: standings_top,
                    width: screen_width,
                    height: STANDINGS_HEADER_HEIGHT,
                },
                target: TouchTarget::StalePanel {
                    provider: if active_competition_id == CALENDAR_PANEL_ID
                        || active_competition_id == IDEAS_PANEL_ID
                    {
                        active_competition_id.to_string()
                    } else {
                        format!("standings:{active_competition_id}")
                    },
                },
            });
            hit_regions.push(DashboardHitRegion {
                rect: HitRect {
                    x: 0.0,
                    y: standings_top + STANDINGS_HEADER_HEIGHT,
                    width: screen_width,
                    height: STANDINGS_BODY_HEIGHT,
                },
                target: football_target,
            });
        } else {
            hit_regions.push(DashboardHitRegion {
                rect: HitRect {
                    x: 0.0,
                    y: standings_top,
                    width: screen_width,
                    height: STANDINGS_HEADER_HEIGHT + STANDINGS_BODY_HEIGHT,
                },
                target: football_target,
            });
        }
    }

    DashboardLayout {
        station_tops,
        stations: station_layouts,
        daylight_top,
        standings_top,
        hit_regions,
    }
}

/// Height of one collapsed pick in the ideas panel (title + subtitle).
pub const IDEA_ROW_HEIGHT: f32 = 120.0;
/// Height of the pick whose details are shown. Two collapsed rows plus
/// this fit in the standings body.
pub const IDEA_EXPANDED_ROW_HEIGHT: f32 = 300.0;
const _: () = assert!(IDEA_ROW_HEIGHT * 2.0 + IDEA_EXPANDED_ROW_HEIGHT <= STANDINGS_BODY_HEIGHT);
const _: () = assert!(IDEA_ROW_HEIGHT >= MIN_TOUCH_TARGET_PX);

/// `(top, height)` of each pick in the ideas panel whose header starts at
/// `panel_top`, in display order.
pub fn idea_row_spans(panel_top: f32, titles: &[&str], expanded: Option<&str>) -> Vec<(f32, f32)> {
    let mut y = panel_top + STANDINGS_HEADER_HEIGHT;
    titles
        .iter()
        .map(|title| {
            let height = if expanded == Some(*title) {
                IDEA_EXPANDED_ROW_HEIGHT
            } else {
                IDEA_ROW_HEIGHT
            };
            let span = (y, height);
            y += height;
            span
        })
        .collect()
}

/// Makes each pick of the ideas panel its own tap target, ahead of the
/// panel-wide "next panel" target, so a tap on a pick opens its details and
/// a tap on the header or below the picks still shows the next panel.
pub fn add_idea_hit_regions(
    layout: &mut DashboardLayout,
    screen_width: f32,
    titles: &[&str],
    expanded: Option<&str>,
    panel_count: usize,
    current_index: usize,
) {
    let rows = idea_row_spans(layout.standings_top, titles, expanded)
        .into_iter()
        .zip(titles)
        .map(|((y, height), title)| DashboardHitRegion {
            rect: HitRect {
                x: 0.0,
                y,
                width: screen_width,
                height,
            },
            target: TouchTarget::IdeaRow {
                title: (*title).to_string(),
                panel_count,
                current_index,
            },
        });
    layout.hit_regions.splice(0..0, rows);
}

pub fn hit_test(layout: &DashboardLayout, x: f32, y: f32) -> Option<TouchTarget> {
    layout
        .hit_regions
        .iter()
        .find(|region| region.rect.contains(x, y))
        .map(|region| region.target.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather::{PrecipKind, WeatherReading};
    use time::Duration;
    use time::macros::datetime;

    fn clock() -> LocalClock {
        LocalClock {
            year: 2026,
            month: 11,
            day: 24,
            hour: 21,
            minute: 30,
            second: 15,
        }
    }

    #[test]
    fn formats_the_time_as_hh_mm_ss() {
        let display = format_clock_weather_header(&clock(), &WeatherPanelState::Unavailable);
        assert_eq!(display.time_text, "21:30:15");
    }

    #[test]
    fn formats_a_fresh_reading_with_temperature_and_precipitation() {
        let reading = WeatherReading {
            temp_c: 3.4,
            precip_probability_pct: 20,
            precip_kind: PrecipKind::Rain,
            day_rain: None,
            humidity_pct: None,
            observed_at: datetime!(2026-11-24 20:00:00 UTC),
        };
        let state = WeatherPanelState::Fresh {
            reading,
            age: Duration::minutes(2),
        };

        let display = format_clock_weather_header(&clock(), &state);
        assert_eq!(display.weather_text, "3°C  20% rain (2m)");
        assert!(!display.weather_text.contains("stale"));
    }

    #[test]
    fn formats_a_stale_reading_with_its_age_distinct_from_fresh() {
        let reading = WeatherReading {
            temp_c: -1.0,
            precip_probability_pct: 5,
            precip_kind: PrecipKind::Rain,
            day_rain: None,
            humidity_pct: None,
            observed_at: datetime!(2026-11-24 20:00:00 UTC),
        };
        let state = WeatherPanelState::Stale {
            reading,
            age: Duration::minutes(45),
        };

        let display = format_clock_weather_header(&clock(), &state);
        assert_eq!(display.weather_text, "-1°C  5% rain (stale, 45m old)");
    }

    #[test]
    fn formats_unavailable_as_unavailable_not_stale_garbage() {
        let display = format_clock_weather_header(&clock(), &WeatherPanelState::Unavailable);
        assert_eq!(display.weather_text, "weather unavailable");
    }

    #[test]
    fn formats_daylight_times_as_hh_mm_with_duration() {
        use jiff::civil::date;

        // Hand-constructed rather than driven through the real solar
        // engine, so this test only exercises formatting and doesn't flake
        // on future engine-precision changes.
        let sunrise = date(2026, 6, 21).at(3, 31, 0, 0);
        let sunset = date(2026, 6, 21).at(22, 9, 0, 0);
        let window = DaylightWindow {
            date: date(2026, 6, 21),
            civil_dawn: date(2026, 6, 21).at(1, 58, 0, 0),
            sunrise,
            sunset,
            civil_dusk: date(2026, 6, 21).at(23, 41, 0, 0),
            sunrise_utc: sunrise.in_tz("UTC").unwrap().timestamp(),
            sunset_utc: sunset.in_tz("UTC").unwrap().timestamp(),
            change_since_yesterday: None,
        };

        let display = format_daylight_strip(&window, Language::Swedish);

        assert_eq!(display.civil_dawn_text, "01:58");
        assert_eq!(display.sunrise_text, "03:31");
        assert_eq!(display.sunset_text, "22:09");
        assert_eq!(display.civil_dusk_text, "23:41");
        assert_eq!(display.duration_text, "1118 min dagsljus");
        assert_eq!(
            format_daylight_strip(&window, Language::English).duration_text,
            "1118 min daylight"
        );
    }

    #[test]
    fn formats_daylight_trend_with_signed_rounded_minutes() {
        use jiff::SignedDuration;

        let trend = |millis| format_daylight_trend(SignedDuration::from_millis(millis));

        let longer = trend(133_400);
        assert_eq!(longer.direction, DaylightTrendDirection::Longer);
        assert_eq!(longer.text, "+2 min");

        let shorter = trend(-41_400);
        assert_eq!(shorter.direction, DaylightTrendDirection::Shorter);
        assert_eq!(shorter.text, "-1 min");

        assert_eq!(trend(-60_000).text, "-1 min");
        assert_eq!(trend(-30_000).text, "-1 min");
        assert_eq!(trend(30_000).text, "+1 min");

        let flat = trend(400);
        assert_eq!(flat.direction, DaylightTrendDirection::Unchanged);
        assert_eq!(flat.text, "0 min");
        assert_eq!(trend(-29_999), flat);
    }

    #[test]
    fn daylight_strip_shows_a_trend_only_when_yesterday_is_known() {
        use jiff::civil::date;

        let day = date(2026, 12, 18);
        let sunrise = day.at(8, 43, 0, 0);
        let sunset = day.at(14, 48, 0, 0);
        let mut window = DaylightWindow {
            date: day,
            civil_dawn: day.at(7, 56, 0, 0),
            sunrise,
            sunset,
            civil_dusk: day.at(15, 35, 0, 0),
            sunrise_utc: sunrise.in_tz("UTC").unwrap().timestamp(),
            sunset_utc: sunset.in_tz("UTC").unwrap().timestamp(),
            change_since_yesterday: None,
        };
        let unknown = format_daylight_strip(&window, Language::Swedish);
        assert_eq!(unknown.trend, None);
        assert_eq!(unknown.sunrise_trend, None);
        assert_eq!(unknown.sunset_trend, None);

        window.change_since_yesterday = Some(crate::daylight::DaylightChange {
            sunrise: jiff::SignedDuration::from_secs(-123),
            sunset: jiff::SignedDuration::from_secs(82),
        });
        for language in [Language::Swedish, Language::English] {
            let display = format_daylight_strip(&window, language);
            assert_eq!(display.trend.unwrap().text, "-1 min");
            assert_eq!(display.sunrise_trend.unwrap().text, "-2 min");
            assert_eq!(display.sunset_trend.unwrap().text, "+1 min");
        }
    }

    #[test]
    fn formats_a_departure_line_with_countdown_and_disruption() {
        use crate::departures::Departure;

        let state = DeparturesPanelState::Fresh(vec![Departure {
            site_id: 9324,
            line: "10".to_string(),
            destination: "Kungsträdgården".to_string(),
            countdown_min: 4,
            walk_time_min: 10,
            disruption: Some("Driftstörning".to_string()),
        }]);

        let display = format_departures_panel(&state);
        assert_eq!(display.stale_note, None);
        assert_eq!(
            display.lines,
            vec!["10 Kungsträdgården  Gå om 4 min  ⚠ Driftstörning".to_string()]
        );
    }

    #[test]
    fn formats_a_due_departure_as_leave_now_rather_than_a_negative_countdown() {
        use crate::departures::Departure;

        let state = DeparturesPanelState::Fresh(vec![Departure {
            site_id: 9324,
            line: "10".to_string(),
            destination: "Hjulsta".to_string(),
            countdown_min: 0,
            walk_time_min: 10,
            disruption: None,
        }]);

        let display = format_departures_panel(&state);
        assert_eq!(display.lines, vec!["10 Hjulsta  Gå nu".to_string()]);
    }

    #[test]
    fn formats_unavailable_departures_distinctly() {
        let display = format_departures_panel(&DeparturesPanelState::Unavailable);
        assert_eq!(display.lines, vec!["departures unavailable".to_string()]);
    }

    #[test]
    fn formats_a_successful_empty_result_distinctly_from_unavailable() {
        let display = format_departures_panel(&DeparturesPanelState::Fresh(Vec::new()));
        assert_eq!(display.lines, vec!["no departures".to_string()]);
        assert_ne!(display.lines, vec!["departures unavailable".to_string()]);
    }

    #[test]
    fn formats_a_meaningfully_negative_countdown_as_too_late_rather_than_leave_now() {
        use crate::departures::Departure;

        let state = DeparturesPanelState::Fresh(vec![Departure {
            site_id: 9324,
            line: "10".to_string(),
            destination: "Hjulsta".to_string(),
            countdown_min: -5,
            walk_time_min: 10,
            disruption: None,
        }]);

        let display = format_departures_panel(&state);
        assert_eq!(display.lines, vec!["10 Hjulsta  För sent".to_string()]);
    }

    #[test]
    fn a_countdown_of_exactly_minus_one_still_reads_as_leave_now() {
        use crate::departures::Departure;

        let state = DeparturesPanelState::Fresh(vec![Departure {
            site_id: 9324,
            line: "10".to_string(),
            destination: "Hjulsta".to_string(),
            countdown_min: -1,
            walk_time_min: 10,
            disruption: None,
        }]);

        let display = format_departures_panel(&state);
        assert_eq!(display.lines, vec!["10 Hjulsta  Gå nu".to_string()]);
    }

    #[test]
    fn caps_rendered_departures_at_six_keeping_the_nearest() {
        use crate::departures::Departure;

        let departures: Vec<Departure> = (0..10)
            .map(|i| Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: format!("Stop {i}"),
                countdown_min: i,
                walk_time_min: 10,
                disruption: None,
            })
            .collect();

        let display = format_departures_panel(&DeparturesPanelState::Fresh(departures));
        assert_eq!(display.lines.len(), MAX_DEPARTURES_PER_PANEL);
        assert!(display.lines[0].contains("Stop 0"));
        assert!(display.lines[5].contains("Stop 5"));
    }

    fn standings_row(position: u32, team: &str, points: i32) -> crate::standings::StandingsRow {
        crate::standings::StandingsRow {
            competition: "Serie A".to_string(),
            season: "2025/2026".to_string(),
            position,
            team: team.to_string(),
            played: 13,
            goal_difference: 10,
            points,
        }
    }

    #[test]
    fn formats_a_fresh_standings_panel_header_with_competition_and_season() {
        let state = StandingsPanelState::Fresh(vec![standings_row(1, "Internazionale", 32)]);
        let display = format_standings_panel("serie-a", &state);
        assert_eq!(display.header, "Serie A  2025/2026");
        assert_eq!(display.stale_note, None);
    }

    #[test]
    fn preserves_provider_order_including_tied_points_when_rendering() {
        let state = StandingsPanelState::Fresh(vec![
            standings_row(2, "Napoli", 30),
            standings_row(3, "Juventus", 30),
        ]);
        let display = format_standings_panel("serie-a", &state);
        assert!(display.lines[0].contains("Napoli"));
        assert!(display.lines[1].contains("Juventus"));
    }

    #[test]
    fn formats_a_stale_standings_panel_distinctly_from_fresh() {
        let state = StandingsPanelState::Stale {
            rows: vec![standings_row(1, "Internazionale", 32)],
            age: Duration::hours(3),
        };
        let display = format_standings_panel("serie-a", &state);
        assert_eq!(display.stale_note, Some("stale, 180m old".to_string()));
    }

    #[test]
    fn caps_rendered_standings_rows_keeping_the_top_of_the_table() {
        let rows: Vec<crate::standings::StandingsRow> = (1..=30)
            .map(|position| {
                standings_row(position, &format!("Team {position}"), 100 - position as i32)
            })
            .collect();

        let state = StandingsPanelState::Fresh(rows);
        let display = format_standings_panel("serie-a", &state);

        assert_eq!(display.lines.len(), MAX_STANDINGS_ROWS_PER_PANEL);
        assert!(display.lines[0].contains("Team 1"));
        assert!(
            display.lines[MAX_STANDINGS_ROWS_PER_PANEL - 1]
                .contains(&format!("Team {MAX_STANDINGS_ROWS_PER_PANEL}"))
        );
    }

    #[test]
    fn formats_unavailable_standings_using_the_configured_competition_label() {
        let display = format_standings_panel("allsvenskan", &StandingsPanelState::Unavailable);
        assert_eq!(display.header, "allsvenskan");
        assert_eq!(display.lines, vec!["standings unavailable".to_string()]);
    }

    #[test]
    fn truncates_long_inline_disruption_text_on_collapsed_departure_rows() {
        use crate::departures::Departure;

        let long_disruption = "Inställda avgångar på blå linjen mellan Kungsträdgården och Hjulsta på grund av signalfel";
        let state = DeparturesPanelState::Fresh(vec![Departure {
            site_id: 9324,
            line: "10".to_string(),
            destination: "Kungsträdgården".to_string(),
            countdown_min: 4,
            walk_time_min: 10,
            disruption: Some(long_disruption.to_string()),
        }]);

        let display = format_departures_panel(&state);
        assert_eq!(display.lines.len(), 1);
        let line = &display.lines[0];
        assert!(line.ends_with('…'));
        assert!(!line.contains(long_disruption));
        let warning_part = line.split("⚠ ").nth(1).expect("disruption marker present");
        assert!(warning_part.chars().count() <= 41);
    }

    #[test]
    fn departure_row_id_combines_site_line_and_destination() {
        assert_eq!(
            departure_row_id(9324, "10", "Kungsträdgården"),
            "9324:10:Kungsträdgården"
        );
    }

    #[test]
    fn expanded_departure_detail_returns_full_disruption_and_next_three_matching_departures() {
        use crate::departures::Departure;

        let long_disruption = "Inställda avgångar på blå linjen mellan Kungsträdgården och Hjulsta på grund av signalfel";
        let state = DeparturesPanelState::Fresh(vec![
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Hjulsta".to_string(),
                countdown_min: 2,
                walk_time_min: 10,
                disruption: Some(long_disruption.to_string()),
            },
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Kungsträdgården".to_string(),
                countdown_min: 4,
                walk_time_min: 10,
                disruption: Some(long_disruption.to_string()),
            },
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Kungsträdgården".to_string(),
                countdown_min: 14,
                walk_time_min: 10,
                disruption: Some(long_disruption.to_string()),
            },
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Kungsträdgården".to_string(),
                countdown_min: 24,
                walk_time_min: 10,
                disruption: Some(long_disruption.to_string()),
            },
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Kungsträdgården".to_string(),
                countdown_min: 34,
                walk_time_min: 10,
                disruption: Some(long_disruption.to_string()),
            },
        ]);

        let detail = format_expanded_departure_detail(&state, "9324:10:Kungsträdgården")
            .expect("detail present");
        assert_eq!(detail.full_disruption, Some(long_disruption.to_string()));
        assert_eq!(detail.upcoming, vec![4, 14, 24]);
    }

    #[test]
    fn expanded_departure_detail_upcoming_skips_already_missed_departures() {
        use crate::departures::Departure;

        let state = DeparturesPanelState::Fresh(vec![
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Kungsträdgården".to_string(),
                countdown_min: -5,
                walk_time_min: 10,
                disruption: None,
            },
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Kungsträdgården".to_string(),
                countdown_min: 4,
                walk_time_min: 10,
                disruption: None,
            },
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Kungsträdgården".to_string(),
                countdown_min: 14,
                walk_time_min: 10,
                disruption: None,
            },
        ]);

        let detail = format_expanded_departure_detail(&state, "9324:10:Kungsträdgården")
            .expect("detail present");
        assert_eq!(detail.upcoming, vec![4, 14]);
    }

    #[test]
    fn expanded_departure_detail_upcoming_falls_back_to_too_late_entries_if_none_are_catchable() {
        use crate::departures::Departure;

        let state = DeparturesPanelState::Fresh(vec![Departure {
            site_id: 9324,
            line: "10".to_string(),
            destination: "Kungsträdgården".to_string(),
            countdown_min: -5,
            walk_time_min: 10,
            disruption: None,
        }]);

        let detail = format_expanded_departure_detail(&state, "9324:10:Kungsträdgården")
            .expect("detail present");
        assert_eq!(detail.upcoming, vec![-5]);
    }

    #[test]
    fn expanded_departure_detail_falls_back_to_station_departures_and_handles_unavailable() {
        use crate::departures::Departure;

        let state = DeparturesPanelState::Fresh(vec![
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Hjulsta".to_string(),
                countdown_min: 0,
                walk_time_min: 10,
                disruption: None,
            },
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Kungsträdgården".to_string(),
                countdown_min: 6,
                walk_time_min: 10,
                disruption: None,
            },
        ]);

        let fallback = format_expanded_departure_detail(&state, "9324:10:Other")
            .expect("fallback detail present");
        assert_eq!(fallback.full_disruption, None);
        assert_eq!(fallback.upcoming, vec![0, 6]);

        assert_eq!(
            format_expanded_departure_detail(&DeparturesPanelState::Unavailable, "9324:10:Other"),
            None
        );
        assert_eq!(
            format_expanded_departure_detail(
                &DeparturesPanelState::Fresh(Vec::new()),
                "9324:10:Other"
            ),
            None
        );
    }

    #[test]
    fn hit_rect_contains_uses_half_open_bounds() {
        let rect = HitRect {
            x: 10.0,
            y: 20.0,
            width: 100.0,
            height: 48.0,
        };
        assert!(rect.contains(10.0, 20.0));
        assert!(rect.contains(50.0, 40.0));
        assert!(!rect.contains(110.0, 20.0));
        assert!(!rect.contains(10.0, 68.0));
        assert!(!rect.contains(9.9, 20.0));
        assert!(!rect.contains(10.0, 19.9));
    }

    fn sample_station_states() -> (DeparturesPanelState, DeparturesPanelState) {
        use crate::departures::Departure;

        let duvbo = DeparturesPanelState::Fresh(vec![
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Kungsträdgården".to_string(),
                countdown_min: 4,
                walk_time_min: 10,
                disruption: Some("Signalfel vid Fridhemsplan".to_string()),
            },
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Hjulsta".to_string(),
                countdown_min: 9,
                walk_time_min: 10,
                disruption: None,
            },
        ]);
        let sundbyberg = DeparturesPanelState::Fresh(vec![Departure {
            site_id: 9325,
            line: "40".to_string(),
            destination: "Stockholm Central".to_string(),
            countdown_min: 6,
            walk_time_min: 15,
            disruption: None,
        }]);
        (duvbo, sundbyberg)
    }

    #[test]
    fn dashboard_layout_orders_header_departures_daylight_then_standings() {
        let (duvbo, sundbyberg) = sample_station_states();
        let stations = [
            StationLayoutInput {
                site_id: 9324,
                state: &duvbo,
            },
            StationLayoutInput {
                site_id: 9325,
                state: &sundbyberg,
            },
        ];

        let layout =
            compute_dashboard_layout(1200.0, false, &stations, None, false, 2, 0, "allsvenskan");

        assert_eq!(layout.station_tops.len(), 2);
        assert!(layout.station_tops[0] >= HEADER_HEIGHT);
        assert!(layout.station_tops[1] > layout.station_tops[0]);
        assert!(layout.daylight_top > layout.station_tops[1]);
        assert!(layout.standings_top >= layout.daylight_top + DAYLIGHT_STRIP_HEIGHT);
    }

    #[test]
    fn dashboard_layout_all_touch_targets_meet_minimum_48px_height() {
        let (duvbo, sundbyberg) = sample_station_states();
        let stale_duvbo = match duvbo {
            DeparturesPanelState::Fresh(departures) => DeparturesPanelState::Stale {
                departures,
                age: Duration::minutes(5),
            },
            other => other,
        };
        let stations = [
            StationLayoutInput {
                site_id: 9324,
                state: &stale_duvbo,
            },
            StationLayoutInput {
                site_id: 9325,
                state: &sundbyberg,
            },
        ];

        let layout = compute_dashboard_layout(
            1200.0,
            true,
            &stations,
            Some("9324:10:Kungsträdgården"),
            true,
            2,
            0,
            "serie-a",
        );

        assert!(!layout.hit_regions.is_empty());
        for region in &layout.hit_regions {
            assert!(
                region.rect.height >= MIN_TOUCH_TARGET_PX,
                "target {:?} height {} < {}",
                region.target,
                region.rect.height,
                MIN_TOUCH_TARGET_PX
            );
            assert!(
                region.rect.width >= MIN_TOUCH_TARGET_PX,
                "target {:?} width {} < {}",
                region.target,
                region.rect.width,
                MIN_TOUCH_TARGET_PX
            );
        }
    }

    #[test]
    fn hit_test_maps_header_departures_and_standings_when_fresh() {
        use crate::touch::TouchTarget;

        let (duvbo, sundbyberg) = sample_station_states();
        let stations = [
            StationLayoutInput {
                site_id: 9324,
                state: &duvbo,
            },
            StationLayoutInput {
                site_id: 9325,
                state: &sundbyberg,
            },
        ];

        let layout =
            compute_dashboard_layout(1200.0, false, &stations, None, false, 2, 1, "serie-a");

        assert_eq!(hit_test(&layout, 100.0, 40.0), Some(TouchTarget::Header));
        assert_eq!(hit_test(&layout, 900.0, 40.0), Some(TouchTarget::Header));

        let first_row_offset = STATION_CARD_PADDING_Y + STATION_HEADER_HEIGHT;
        let duvbo_row_0_y = layout.station_tops[0] + first_row_offset + 10.0;
        assert_eq!(
            hit_test(&layout, 100.0, duvbo_row_0_y),
            Some(TouchTarget::DepartureRow {
                departure_id: "9324:10:Kungsträdgården".to_string(),
            })
        );

        let duvbo_row_1_y = duvbo_row_0_y + HERO_ROW_HEIGHT;
        assert_eq!(
            hit_test(&layout, 100.0, duvbo_row_1_y),
            Some(TouchTarget::DepartureRow {
                departure_id: "9324:10:Hjulsta".to_string(),
            })
        );

        let sundbyberg_row_0_y = layout.station_tops[1] + first_row_offset + 10.0;
        assert_eq!(
            hit_test(&layout, 100.0, sundbyberg_row_0_y),
            Some(TouchTarget::DepartureRow {
                departure_id: "9325:40:Stockholm Central".to_string(),
            })
        );

        assert_eq!(hit_test(&layout, 100.0, layout.daylight_top + 20.0), None);

        assert_eq!(
            hit_test(&layout, 100.0, layout.standings_top + 20.0),
            Some(TouchTarget::FootballPanel {
                panel_count: 2,
                current_index: 1,
            })
        );
        assert_eq!(hit_test(&layout, -5.0, 10.0), None);
    }

    #[test]
    fn hit_test_maps_stale_panels_to_refetch_targets_while_preserving_row_and_body_targets() {
        use crate::touch::TouchTarget;

        let (duvbo, sundbyberg) = sample_station_states();
        let stale_duvbo = match duvbo {
            DeparturesPanelState::Fresh(departures) => DeparturesPanelState::Stale {
                departures,
                age: Duration::minutes(4),
            },
            other => other,
        };
        let stations = [
            StationLayoutInput {
                site_id: 9324,
                state: &stale_duvbo,
            },
            StationLayoutInput {
                site_id: 9325,
                state: &sundbyberg,
            },
        ];

        let layout = compute_dashboard_layout(1200.0, true, &stations, None, true, 2, 0, "serie-a");

        assert_eq!(hit_test(&layout, 100.0, 40.0), Some(TouchTarget::Header));
        assert_eq!(
            hit_test(&layout, 900.0, 40.0),
            Some(TouchTarget::StalePanel {
                provider: "weather".to_string(),
            })
        );

        assert_eq!(
            hit_test(&layout, 100.0, layout.station_tops[0] + 10.0),
            Some(TouchTarget::StalePanel {
                provider: "departures:9324".to_string(),
            })
        );
        assert_eq!(
            hit_test(
                &layout,
                100.0,
                layout.station_tops[0] + STATION_CARD_PADDING_Y + STATION_HEADER_HEIGHT + 10.0
            ),
            Some(TouchTarget::DepartureRow {
                departure_id: "9324:10:Kungsträdgården".to_string(),
            })
        );

        assert_eq!(
            hit_test(&layout, 100.0, layout.standings_top + 10.0),
            Some(TouchTarget::StalePanel {
                provider: "standings:serie-a".to_string(),
            })
        );
        assert_eq!(
            hit_test(&layout, 100.0, layout.standings_top + 100.0),
            Some(TouchTarget::FootballPanel {
                panel_count: 2,
                current_index: 0,
            })
        );
    }

    #[test]
    fn hit_test_maps_a_stale_calendar_panel_to_the_calendar_provider_not_standings_calendar() {
        use crate::touch::TouchTarget;

        let (duvbo, sundbyberg) = sample_station_states();
        let stations = [
            StationLayoutInput {
                site_id: 9324,
                state: &duvbo,
            },
            StationLayoutInput {
                site_id: 9325,
                state: &sundbyberg,
            },
        ];

        let layout = compute_dashboard_layout(
            1200.0,
            false,
            &stations,
            None,
            true,
            2,
            0,
            CALENDAR_PANEL_ID,
        );

        assert_eq!(
            hit_test(&layout, 100.0, layout.standings_top + 10.0),
            Some(TouchTarget::StalePanel {
                provider: CALENDAR_PANEL_ID.to_string(),
            })
        );
    }

    #[test]
    fn weather_precip_probability_extracts_reading_or_defaults_to_zero() {
        let fresh = WeatherPanelState::Fresh {
            reading: WeatherReading {
                temp_c: 3.4,
                precip_probability_pct: 45,
                precip_kind: PrecipKind::Rain,
                day_rain: None,
                humidity_pct: None,
                observed_at: datetime!(2026-11-24 20:00:00 UTC),
            },
            age: Duration::minutes(2),
        };
        let stale = WeatherPanelState::Stale {
            reading: WeatherReading {
                temp_c: -1.0,
                precip_probability_pct: 70,
                precip_kind: PrecipKind::Rain,
                day_rain: None,
                humidity_pct: None,
                observed_at: datetime!(2026-11-24 20:00:00 UTC),
            },
            age: Duration::minutes(45),
        };

        assert_eq!(weather_precip_probability(&fresh), 45);
        assert_eq!(weather_precip_probability(&stale), 70);
        assert_eq!(
            weather_precip_probability(&WeatherPanelState::Unavailable),
            0
        );
    }

    #[test]
    fn hit_test_maps_stale_weather_to_right_half_of_header_and_header_when_fresh() {
        use crate::touch::TouchTarget;

        let (duvbo, sundbyberg) = sample_station_states();
        let stations = [
            StationLayoutInput {
                site_id: 9324,
                state: &duvbo,
            },
            StationLayoutInput {
                site_id: 9325,
                state: &sundbyberg,
            },
        ];

        assert_eq!(weather_header_x(1200.0), 600.0);

        let stale_layout =
            compute_dashboard_layout(1200.0, true, &stations, None, false, 2, 0, "serie-a");
        for (x, y) in [(620.0, 48.0), (1190.0, HEADER_HEIGHT - 1.0)] {
            assert_eq!(
                hit_test(&stale_layout, x, y),
                Some(TouchTarget::StalePanel {
                    provider: "weather".to_string(),
                })
            );
        }
        assert_eq!(
            hit_test(&stale_layout, 580.0, 48.0),
            Some(TouchTarget::Header)
        );

        let fresh_layout =
            compute_dashboard_layout(1200.0, false, &stations, None, false, 2, 0, "serie-a");
        assert_eq!(
            hit_test(&fresh_layout, 620.0, 48.0),
            Some(TouchTarget::Header)
        );
    }

    #[test]
    fn expanding_a_departure_row_shifts_subsequent_rows_and_panels_down() {
        use crate::touch::TouchTarget;

        let (duvbo, sundbyberg) = sample_station_states();
        let stations = [
            StationLayoutInput {
                site_id: 9324,
                state: &duvbo,
            },
            StationLayoutInput {
                site_id: 9325,
                state: &sundbyberg,
            },
        ];

        let collapsed =
            compute_dashboard_layout(1200.0, false, &stations, None, false, 2, 0, "allsvenskan");
        let expanded = compute_dashboard_layout(
            1200.0,
            false,
            &stations,
            Some("9324:10:Kungsträdgården"),
            false,
            2,
            0,
            "allsvenskan",
        );

        assert_eq!(expanded.station_tops[0], collapsed.station_tops[0]);
        let delta = expanded.station_tops[1] - collapsed.station_tops[1];
        assert!(delta > 0.0);
        assert_eq!(expanded.daylight_top - collapsed.daylight_top, delta);
        assert_eq!(expanded.standings_top - collapsed.standings_top, delta);

        let shifted_row_1_y = expanded.station_tops[0]
            + STATION_CARD_PADDING_Y
            + STATION_HEADER_HEIGHT
            + HERO_ROW_HEIGHT
            + expanded_detail_height(2)
            + 10.0;
        assert_eq!(
            hit_test(&expanded, 100.0, shifted_row_1_y),
            Some(TouchTarget::DepartureRow {
                departure_id: "9324:10:Hjulsta".to_string(),
            })
        );
    }

    #[test]
    fn duplicate_departure_ids_only_expand_once_per_station() {
        use crate::departures::Departure;

        let duvbo = DeparturesPanelState::Fresh(vec![
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Kungsträdgården".to_string(),
                countdown_min: 4,
                walk_time_min: 10,
                disruption: Some("Signalfel".to_string()),
            },
            Departure {
                site_id: 9324,
                line: "10".to_string(),
                destination: "Kungsträdgården".to_string(),
                countdown_min: 14,
                walk_time_min: 10,
                disruption: Some("Signalfel".to_string()),
            },
        ]);
        let stations = [StationLayoutInput {
            site_id: 9324,
            state: &duvbo,
        }];

        let collapsed =
            compute_dashboard_layout(1200.0, false, &stations, None, false, 1, 0, "allsvenskan");
        let expanded = compute_dashboard_layout(
            1200.0,
            false,
            &stations,
            Some("9324:10:Kungsträdgården"),
            false,
            1,
            0,
            "allsvenskan",
        );

        // The expanded detail replaces the card's one-line disruption block.
        let expected_delta =
            expanded_detail_height(2) - (DISRUPTION_PADDING + DISRUPTION_LINE_HEIGHT);
        assert_eq!(
            expanded.daylight_top - collapsed.daylight_top,
            expected_delta
        );
    }

    #[test]
    fn empty_and_unavailable_stations_produce_no_departure_row_hit_targets() {
        use crate::touch::TouchTarget;

        let empty = DeparturesPanelState::Fresh(Vec::new());
        let unavailable = DeparturesPanelState::Unavailable;
        let stations = [
            StationLayoutInput {
                site_id: 9324,
                state: &empty,
            },
            StationLayoutInput {
                site_id: 9325,
                state: &unavailable,
            },
        ];

        let layout =
            compute_dashboard_layout(1200.0, false, &stations, None, false, 2, 0, "allsvenskan");

        assert!(
            !layout
                .hit_regions
                .iter()
                .any(|region| matches!(region.target, TouchTarget::DepartureRow { .. }))
        );
        assert!(layout.station_tops[1] > layout.station_tops[0]);
        assert!(layout.daylight_top > layout.station_tops[1]);
        assert_eq!(
            layout.standings_top,
            layout.daylight_top + DAYLIGHT_STRIP_HEIGHT
        );
    }

    #[test]
    fn daylight_strip_reserves_its_height_without_hit_target() {
        let (duvbo, sundbyberg) = sample_station_states();
        let stations = [
            StationLayoutInput {
                site_id: 9324,
                state: &duvbo,
            },
            StationLayoutInput {
                site_id: 9325,
                state: &sundbyberg,
            },
        ];

        let layout =
            compute_dashboard_layout(1200.0, false, &stations, None, false, 2, 0, "allsvenskan");
        assert_eq!(
            layout.standings_top - layout.daylight_top,
            DAYLIGHT_STRIP_HEIGHT
        );
        assert_eq!(hit_test(&layout, 100.0, layout.daylight_top + 100.0), None);
    }

    #[test]
    fn format_local_date_formats_weekday_day_and_short_month() {
        let cases = [
            ((2026, 11, 28), "Lör 28 nov"),
            ((2026, 1, 5), "Mån 5 jan"),
            ((2024, 2, 29), "Tor 29 feb"),
            ((2026, 7, 1), "Ons 1 jul"),
            ((2026, 12, 31), "Tor 31 dec"),
            ((2026, 5, 10), "Sön 10 maj"),
        ];
        for ((year, month, day), expected) in cases {
            let local = LocalClock {
                year,
                month,
                day,
                hour: 12,
                minute: 0,
                second: 0,
            };
            assert_eq!(format_local_date(&local, Language::Swedish), expected);
        }
        let may = LocalClock {
            year: 2026,
            month: 5,
            day: 10,
            hour: 12,
            minute: 0,
            second: 0,
        };
        assert_eq!(format_local_date(&may, Language::English), "Sun 10 May");
    }

    #[test]
    fn format_local_date_falls_back_to_iso_for_invalid_dates() {
        let invalid_month = LocalClock {
            year: 2026,
            month: 13,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
        };
        assert_eq!(
            format_local_date(&invalid_month, Language::Swedish),
            "2026-13-01"
        );

        let invalid_day = LocalClock {
            year: 2026,
            month: 2,
            day: 30,
            hour: 0,
            minute: 0,
            second: 0,
        };
        assert_eq!(
            format_local_date(&invalid_day, Language::Swedish),
            "2026-02-30"
        );

        let out_of_i8 = LocalClock {
            year: 2026,
            month: 200,
            day: 99,
            hour: 0,
            minute: 0,
            second: 0,
        };
        assert_eq!(
            format_local_date(&out_of_i8, Language::Swedish),
            "2026-200-99"
        );
    }

    #[test]
    fn classify_countdown_urgency_maps_too_late_leave_now_and_comfortable() {
        assert_eq!(classify_countdown_urgency(-5), CountdownUrgency::TooLate);
        assert_eq!(classify_countdown_urgency(-2), CountdownUrgency::TooLate);
        assert_eq!(classify_countdown_urgency(-1), CountdownUrgency::LeaveNow);
        assert_eq!(classify_countdown_urgency(0), CountdownUrgency::LeaveNow);
        assert_eq!(classify_countdown_urgency(1), CountdownUrgency::Comfortable);
        assert_eq!(
            classify_countdown_urgency(12),
            CountdownUrgency::Comfortable
        );
    }

    #[test]
    fn classify_standings_zone_maps_leader_european_midtable_and_relegation() {
        assert_eq!(classify_standings_zone(1, 20), StandingsZone::Leader);
        assert_eq!(classify_standings_zone(2, 20), StandingsZone::European);
        assert_eq!(classify_standings_zone(4, 20), StandingsZone::European);
        assert_eq!(classify_standings_zone(5, 20), StandingsZone::MidTable);
        assert_eq!(classify_standings_zone(18, 20), StandingsZone::MidTable);
        assert_eq!(classify_standings_zone(19, 20), StandingsZone::Relegation);
        assert_eq!(classify_standings_zone(20, 20), StandingsZone::Relegation);

        assert_eq!(classify_standings_zone(1, 6), StandingsZone::Leader);
        assert_eq!(classify_standings_zone(4, 6), StandingsZone::European);
        assert_eq!(classify_standings_zone(5, 6), StandingsZone::Relegation);
        assert_eq!(classify_standings_zone(6, 6), StandingsZone::Relegation);

        assert_eq!(classify_standings_zone(5, 5), StandingsZone::MidTable);
    }

    #[test]
    fn stale_standings_hit_region_matches_header_bar_height_exactly() {
        use crate::touch::TouchTarget;

        let (duvbo, sundbyberg) = sample_station_states();
        let stations = [
            StationLayoutInput {
                site_id: 9324,
                state: &duvbo,
            },
            StationLayoutInput {
                site_id: 9325,
                state: &sundbyberg,
            },
        ];

        let layout =
            compute_dashboard_layout(1200.0, false, &stations, None, true, 2, 0, "serie-a");
        let stale_region = layout
            .hit_regions
            .iter()
            .find(|region| matches!(region.target, TouchTarget::StalePanel { .. }))
            .expect("stale standings hit region present");

        assert_eq!(stale_region.rect.y, layout.standings_top);
        assert_eq!(stale_region.rect.height, STANDINGS_HEADER_HEIGHT);
        assert_eq!(
            hit_test(
                &layout,
                100.0,
                layout.standings_top + STANDINGS_HEADER_HEIGHT - 0.5
            ),
            Some(TouchTarget::StalePanel {
                provider: "standings:serie-a".to_string(),
            })
        );
        assert_eq!(
            hit_test(
                &layout,
                100.0,
                layout.standings_top + STANDINGS_HEADER_HEIGHT
            ),
            Some(TouchTarget::FootballPanel {
                panel_count: 2,
                current_index: 0,
            })
        );
    }

    fn departure(line: &str, destination: &str, countdown_min: i64) -> Departure {
        Departure {
            site_id: 9325,
            line: line.to_string(),
            destination: destination.to_string(),
            countdown_min,
            walk_time_min: 15,
            disruption: None,
        }
    }

    #[test]
    fn countdown_tone_marks_now_soon_later_and_too_late() {
        assert_eq!(countdown_tone(-2), CountdownTone::TooLate);
        assert_eq!(countdown_tone(-1), CountdownTone::Now);
        assert_eq!(countdown_tone(0), CountdownTone::Now);
        assert_eq!(countdown_tone(1), CountdownTone::Soon);
        assert_eq!(countdown_tone(SOON_THRESHOLD_MIN), CountdownTone::Soon);
        assert_eq!(countdown_tone(SOON_THRESHOLD_MIN + 1), CountdownTone::Later);
    }

    #[test]
    fn hero_countdown_splits_number_from_lead_and_unit() {
        assert_eq!(
            hero_countdown(4, Language::Swedish),
            HeroCountdown {
                lead: "Gå om",
                value: "4".to_string(),
                unit: "min",
            }
        );
        assert_eq!(hero_countdown(0, Language::Swedish).value, "Gå nu");
        assert_eq!(hero_countdown(0, Language::Swedish).lead, "");
        assert_eq!(hero_countdown(-5, Language::Swedish).value, "För sent");
        assert_eq!(hero_countdown(4, Language::English).lead, "Go in");
        assert_eq!(hero_countdown(0, Language::English).value, "Go now");
    }

    #[test]
    fn following_countdowns_list_at_most_three_and_never_negative() {
        assert_eq!(format_following_countdowns(&[], Language::Swedish), None);
        assert_eq!(
            format_following_countdowns(&[-1, 3, 11, 19], Language::Swedish).as_deref(),
            Some("sedan 0 · 3 · 11 min")
        );
    }

    #[test]
    fn groups_departures_by_line_and_destination_in_first_departure_order() {
        let departures = vec![
            departure("40", "Stockholm C", 2),
            departure("41", "Stockholm C", 8),
            departure("40", "Stockholm C", 12),
            departure("40", "Nynäshamn", 17),
            departure("41", "Stockholm C", 23),
        ];
        let groups = group_departures(&departures, 9325);
        let summary: Vec<(&str, &str, i64, &[i64])> = groups
            .iter()
            .map(|group| {
                (
                    group.line.as_str(),
                    group.destination.as_str(),
                    group.countdown_min,
                    group.following.as_slice(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            vec![
                ("40", "Stockholm C", 2, &[12][..]),
                ("41", "Stockholm C", 8, &[23][..]),
                ("40", "Nynäshamn", 17, &[][..]),
            ]
        );
        assert_eq!(groups[0].departure_id, "9325:40:Stockholm C");
    }

    #[test]
    fn grouping_drops_unreachable_departures_unless_nothing_else_is_left() {
        let mixed = vec![
            departure("40", "Stockholm C", -4),
            departure("40", "Stockholm C", 6),
        ];
        let groups = group_departures(&mixed, 9325);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].countdown_min, 6);
        assert!(groups[0].following.is_empty());

        let all_late = vec![departure("40", "Stockholm C", -4)];
        let groups = group_departures(&all_late, 9325);
        assert_eq!(groups[0].countdown_min, -4);
    }

    #[test]
    fn station_card_shows_hero_plus_capped_secondary_rows_and_one_disruption_block() {
        let mut departures = vec![
            departure("40", "Stockholm C", 2),
            departure("41", "Stockholm C", 8),
            departure("40", "Nynäshamn", 17),
            departure("43", "Bålsta", 20),
        ];
        let long = "Signalfel vid Västra skogen, räkna med förseningar och inställda avgångar under hela eftermiddagen och kvällen, ersättningsbussar avgår från hållplatsen vid stationens norra entré";
        departures[1].disruption = Some(long.to_string());
        departures[2].disruption = Some(long.to_string());
        let state = DeparturesPanelState::Fresh(departures);

        let card = compute_station_layout(9325, &state, 100.0, None);
        assert_eq!(card.rows.len(), 1 + MAX_SECONDARY_GROUPS);
        assert!(card.rows[0].is_hero);
        assert_eq!(card.rows[0].height, HERO_ROW_HEIGHT);
        assert_eq!(card.rows[1].y, card.rows[0].y + HERO_ROW_HEIGHT);
        assert!(card.rows[1..].iter().all(|row| !row.is_hero
            && row.height == SECONDARY_ROW_HEIGHT
            && row.height >= MIN_TOUCH_TARGET_PX));

        let disruption = card.disruption.expect("one disruption block per card");
        assert_eq!(disruption.lines.len(), DISRUPTION_MAX_LINES);
        assert!(disruption.lines.last().unwrap().ends_with('…'));
        assert_eq!(
            card.bottom,
            disruption.y
                + DISRUPTION_MAX_LINES as f32 * DISRUPTION_LINE_HEIGHT
                + STATION_CARD_PADDING_Y
        );
    }

    #[test]
    fn stale_station_card_reports_its_age() {
        let state = DeparturesPanelState::Stale {
            departures: vec![departure("40", "Stockholm C", 6)],
            age: Duration::minutes(4),
        };
        let card = compute_station_layout(9325, &state, 0.0, None);
        assert_eq!(card.stale_age_min, Some(4));
    }
    #[test]
    fn team_matching_is_whole_word_and_case_insensitive() {
        assert!(team_matches("Milan", "AC Milan"));
        assert!(team_matches("milan", "Milan"));
        assert!(!team_matches("Milan", "FC Internazionale Milano"));
        assert!(team_matches("Hammarby", "Hammarby IF"));
        assert!(team_matches("Hammarby IF", "Hammarby IF"));
        assert!(!team_matches("", "Hammarby IF"));
    }

    fn lines(selected: &[StandingsLine]) -> Vec<String> {
        selected
            .iter()
            .map(|line| match line {
                StandingsLine::Row {
                    index,
                    followed: true,
                } => format!("*{index}"),
                StandingsLine::Row { index, .. } => index.to_string(),
                StandingsLine::Gap => "…".to_string(),
            })
            .collect()
    }

    #[test]
    fn standings_lines_keep_top_of_table_and_highlight_a_visible_followed_team() {
        let teams = [
            "Inter", "Napoli", "Atalanta", "Juventus", "Lazio", "AC Milan", "Como",
        ];
        assert_eq!(
            lines(&select_standings_lines(&teams, 6, Some("Milan"))),
            vec!["0", "1", "2", "3", "4", "*5"]
        );
        assert_eq!(
            lines(&select_standings_lines(&teams, 6, None)),
            vec!["0", "1", "2", "3", "4", "5"]
        );
        assert_eq!(
            lines(&select_standings_lines(&teams, 6, Some("Bologna"))),
            vec!["0", "1", "2", "3", "4", "5"]
        );
    }

    #[test]
    fn standings_lines_pull_a_followed_team_below_the_fold_into_view_in_order() {
        let teams: Vec<String> = (0..16).map(|i| format!("Team {i}")).collect();
        let mut names: Vec<&str> = teams.iter().map(String::as_str).collect();
        names[11] = "Hammarby IF";
        assert_eq!(
            lines(&select_standings_lines(&names, 6, Some("Hammarby"))),
            vec!["0", "1", "…", "10", "*11", "12"]
        );

        names[11] = "Team 11";
        names[15] = "Hammarby IF";
        assert_eq!(
            lines(&select_standings_lines(&names, 6, Some("Hammarby"))),
            vec!["0", "1", "2", "…", "14", "*15"]
        );

        names[15] = "Team 15";
        names[5] = "Hammarby IF";
        assert_eq!(
            lines(&select_standings_lines(&names, 5, Some("Hammarby"))),
            vec!["0", "…", "4", "*5", "6"]
        );

        assert_eq!(
            lines(&select_standings_lines(&names, 2, Some("Hammarby"))),
            vec!["4", "*5"]
        );
        assert!(select_standings_lines(&names, 0, Some("Hammarby")).is_empty());
    }

    #[test]
    fn standings_lines_never_underflow_with_three_visible_rows() {
        let names = ["A", "B", "C", "Milan", "E"];
        assert_eq!(
            lines(&select_standings_lines(&names, 3, Some("Milan"))),
            vec!["0", "…", "*3"]
        );
        let names = ["A", "B", "C", "D", "Milan", "F"];
        assert_eq!(
            lines(&select_standings_lines(&names, 4, Some("Milan"))),
            vec!["0", "…", "3", "*4"]
        );
        for visible in 0..=8 {
            for target in 0..8 {
                let teams: Vec<String> = (0..8).map(|i| format!("T{i}")).collect();
                let refs: Vec<&str> = teams.iter().map(String::as_str).collect();
                let out = select_standings_lines(&refs, visible, Some(&format!("T{target}")));
                assert!(out.len() <= visible.min(8));
            }
        }
    }

    #[test]
    fn expanding_a_group_keeps_other_groups_disruption_visible() {
        let mut a = departure("10", "Hjulsta", 4);
        let b = {
            let mut d = departure("11", "Akalla", 6);
            d.disruption = Some("Signalfel på blå linjen".to_string());
            d
        };
        let state = DeparturesPanelState::Fresh(vec![a.clone(), b.clone()]);
        let id = departure_row_id(9325, "10", "Hjulsta");
        let card = compute_station_layout(9325, &state, 0.0, Some(&id));
        assert!(card.rows[0].expanded.is_some());
        assert!(card.disruption.is_some());

        a.disruption = b.disruption.clone();
        let state = DeparturesPanelState::Fresh(vec![a, b]);
        let card = compute_station_layout(9325, &state, 0.0, Some(&id));
        assert!(card.rows[0].expanded.is_some());
        assert!(card.disruption.is_none());
    }

    #[test]
    fn the_calendar_is_the_default_bottom_panel_and_leads_the_tap_order() {
        let leagues = ["allsvenskan", "serie-a"];
        let ids = bottom_panel_ids(true, leagues, true);
        assert_eq!(ids, ["calendar", "allsvenskan", "serie-a", "ideas"]);
        assert_eq!(ids[selected_panel_index(None, ids.len())], "calendar");
        assert_eq!(ids[selected_panel_index(Some(2), ids.len())], "serie-a");
        assert_eq!(ids[selected_panel_index(Some(4), ids.len())], "calendar");
    }

    #[test]
    fn without_a_calendar_the_first_available_panel_is_the_default() {
        assert_eq!(
            bottom_panel_ids(false, ["serie-a"], true),
            ["serie-a", "ideas"]
        );
        assert_eq!(bottom_panel_ids(false, [], true), ["ideas"]);
        assert!(bottom_panel_ids(false, [], false).is_empty());
        assert_eq!(selected_panel_index(None, 0), 0);
    }

    #[test]
    fn every_bottom_panel_is_reachable_by_tapping_and_the_last_wraps_to_the_calendar() {
        use crate::touch::{DisplayContext, TouchConfig, TouchState, apply_touch};

        let ids = bottom_panel_ids(true, ["allsvenskan", "serie-a"], true);
        let config = TouchConfig {
            enabled: true,
            wake_seconds: 120,
            idle_timeout_seconds: 45,
        };
        let now = datetime!(2026-12-26 08:00:00 UTC);
        let mut state = TouchState::new();
        let mut seen = Vec::new();
        for _ in &ids {
            let current_index = selected_panel_index(state.football_index, ids.len());
            seen.push(ids[current_index]);
            let target = TouchTarget::FootballPanel {
                panel_count: ids.len(),
                current_index,
            };
            state = apply_touch(&state, DisplayContext::Dashboard, target, now, &config).0;
        }
        assert_eq!(seen, ids);
        assert_eq!(selected_panel_index(state.football_index, ids.len()), 0);
    }

    #[test]
    fn idea_rows_are_tap_targets_and_the_rest_of_the_panel_still_shows_the_next_one() {
        use crate::touch::TouchTarget;

        let (duvbo, sundbyberg) = sample_station_states();
        let stations = [
            StationLayoutInput {
                site_id: 9324,
                state: &duvbo,
            },
            StationLayoutInput {
                site_id: 9325,
                state: &sundbyberg,
            },
        ];
        let mut layout =
            compute_dashboard_layout(1200.0, false, &stations, None, false, 3, 2, "ideas");
        let titles = ["Bio", "Pulka", "Museum"];
        add_idea_hit_regions(&mut layout, 1200.0, &titles, Some("Pulka"), 3, 2);

        let spans = idea_row_spans(layout.standings_top, &titles, Some("Pulka"));
        assert_eq!(spans[1].1, IDEA_EXPANDED_ROW_HEIGHT);
        assert_eq!(spans[2].0, spans[1].0 + IDEA_EXPANDED_ROW_HEIGHT);

        for (title, (y, height)) in titles.iter().zip(&spans) {
            assert_eq!(
                hit_test(&layout, 600.0, y + height / 2.0),
                Some(TouchTarget::IdeaRow {
                    title: title.to_string(),
                    panel_count: 3,
                    current_index: 2,
                })
            );
        }
        let football = Some(TouchTarget::FootballPanel {
            panel_count: 3,
            current_index: 2,
        });
        assert_eq!(
            hit_test(&layout, 600.0, layout.standings_top + 20.0),
            football
        );
        let below = spans[2].0 + spans[2].1 + 10.0;
        assert_eq!(hit_test(&layout, 600.0, below), football);
    }

    /// Taps like a finger would: same spot, while the layout changes under it.
    fn tap_idea_repeatedly(
        titles: &[&str],
        expanded: Option<&str>,
        tapped: usize,
        gaps_ms: &[i64],
    ) -> (crate::touch::TouchState, Vec<crate::touch::TouchEffect>) {
        use crate::touch::{TouchConfig, TouchState, apply_tap};

        let (duvbo, _) = sample_station_states();
        let stations = [StationLayoutInput {
            site_id: 9324,
            state: &duvbo,
        }];
        let config = TouchConfig {
            enabled: true,
            wake_seconds: 120,
            idle_timeout_seconds: 45,
        };
        let mut state = TouchState {
            expanded_idea: expanded.map(str::to_string),
            football_index: Some(2),
            ..TouchState::new()
        };
        let layout_for = |state: &TouchState| {
            let mut layout =
                compute_dashboard_layout(1200.0, false, &stations, None, false, 3, 2, "ideas");
            let expanded = state.expanded_idea.as_deref();
            add_idea_hit_regions(&mut layout, 1200.0, titles, expanded, 3, 2);
            layout
        };
        let top = layout_for(&state).standings_top;
        let (row_top, height) = idea_row_spans(top, titles, expanded)[tapped];
        // Low in the row, where a layout change is most likely to move it away.
        let position = (600.0, row_top + height - 10.0);
        let mut now = datetime!(2026-12-26 12:00:00 UTC);
        let mut effects = Vec::new();
        for gap in std::iter::once(&0).chain(gaps_ms) {
            now += Duration::milliseconds(*gap);
            let target = hit_test(&layout_for(&state), position.0, position.1);
            let (next, new_effects) = apply_tap(&state, target, position, now, &config);
            state = next;
            effects.extend(new_effects);
        }
        (state, effects)
    }

    #[test]
    fn three_quick_taps_replace_the_tapped_idea_whatever_row_is_open() {
        use crate::touch::TouchEffect;

        let titles = ["Bio", "Pulka", "Museum"];
        for expanded in [None, Some("Bio"), Some("Pulka"), Some("Museum")] {
            for (tapped, title) in titles.iter().enumerate() {
                // More taps than three still replace it only once.
                for gaps in [&[200, 200][..], &[450, 450], &[150, 150, 150, 150, 150]] {
                    let (state, effects) = tap_idea_repeatedly(&titles, expanded, tapped, gaps);
                    assert_eq!(
                        effects,
                        [TouchEffect::ReplaceIdea {
                            title: title.to_string()
                        }],
                        "{title} with {expanded:?} open"
                    );
                    assert_eq!(state.football_index, Some(2), "left the ideas panel");
                    assert_eq!(state.expanded_idea, None);
                }
            }
        }
    }

    #[test]
    fn one_two_or_slow_taps_on_an_idea_never_replace_it() {
        let titles = ["Bio", "Pulka", "Museum"];
        let open = |gaps: &[i64]| {
            let (state, effects) = tap_idea_repeatedly(&titles, None, 0, gaps);
            assert!(effects.is_empty());
            state.expanded_idea
        };
        assert_eq!(open(&[]).as_deref(), Some("Bio"));
        assert_eq!(open(&[200]).as_deref(), Some("Bio"));
        let (closed, _) = tap_idea_repeatedly(&titles, Some("Bio"), 0, &[]);
        assert_eq!(closed.expanded_idea, None);
        let (_, effects) = tap_idea_repeatedly(&titles, Some("Bio"), 0, &[600, 600]);
        assert!(effects.is_empty());
    }
}
