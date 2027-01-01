//! Flat, glanceable main view for the 1200×1920 Touch Display 2.
//!
//! Layout geometry and grouping live in `render.rs` (pure, tested); this
//! module turns them into opaque 2D draws with no 3D passes, so the main
//! view stays legible across a room and cheap to render.
use crate::calendar::{CalendarPanelState, MAX_CALENDAR_ROWS, upcoming_calendar_rows};
use crate::clock::LocalClock;
use crate::daylight::DaylightWindow;
use crate::ideas::{Idea, idea_subtitle};
use crate::lang::Language;
use crate::render::{
    CountdownTone, DISRUPTION_LINE_HEIGHT, DashboardLayout, DaylightTrend, DaylightTrendDirection,
    DepartureRowLayout, EmptyDepartures, HEADER_HEIGHT, IDEA_EXPANDED_ROW_HEIGHT, IDEA_ROW_HEIGHT,
    MAX_STANDINGS_ROWS_PER_PANEL, SCREEN_MARGIN_X, STANDINGS_COL_HEADER_HEIGHT,
    STANDINGS_HEADER_HEIGHT, STANDINGS_ROW_HEIGHT, STATION_CARD_PADDING_Y, STATION_HEADER_HEIGHT,
    StandingsLine, StandingsRenderContext, StandingsZone, StationCardLayout, StationHeaderMeta,
    classify_standings_zone, countdown_tone, format_countdown, format_daylight_strip,
    format_following_countdowns, format_local_date, hero_countdown, idea_row_spans,
    select_standings_lines,
};
use crate::standings::{StandingsPanelState, StandingsRow};
use crate::theme::{GlancePalette, Theme, badge_text_color, glance_mode_color};
use crate::weather::{
    RAIN_TODAY_THRESHOLD_PCT, RainOutlook, WeatherPanelState, rain_outlook, todays_rain,
};
use macroquad::color::Color;
use macroquad::text::Font;
use time::OffsetDateTime;

const CARD_RADIUS: f32 = 20.0;
const CARD_PADDING_X: f32 = 32.0;
const HERO_BLOCK_WIDTH: f32 = 400.0;
const STANDINGS_BOTTOM_MARGIN: f32 = 56.0;
const CALENDAR_ROW_HEIGHT: f32 = 84.0;

/// Night palette between civil dusk and civil dawn.
pub fn use_night_palette(
    window: Option<&DaylightWindow>,
    now: Option<jiff::civil::DateTime>,
) -> bool {
    match (window, now) {
        (Some(window), Some(now)) => now < window.civil_dawn || now > window.civil_dusk,
        _ => false,
    }
}

pub fn format_header_time(clock: &LocalClock) -> String {
    format!("{:02}:{:02}", clock.hour, clock.minute)
}

/// Height of one bar of the hourly rain strip. Every hour with data keeps a
/// visible stub so a dry hour reads as "0%", not as missing; an hour with no
/// data leaves a gap.
pub fn rain_bar_height(pct: Option<u8>, max_height: f32) -> f32 {
    const DRY_STUB: f32 = 3.0;
    match pct {
        None => 0.0,
        Some(pct) => DRY_STUB + (max_height - DRY_STUB) * f32::from(pct.min(100)) / 100.0,
    }
}

/// Text of the rain-today badge; `None` when today's outlook is unknown
/// (no data, feed unavailable, or a reading forecast for another day).
pub fn format_rain_today(outlook: RainOutlook, lang: Language) -> Option<String> {
    match outlook {
        RainOutlook::Wet(kind, pct) => Some(lang.wet_today(pct, kind)),
        RainOutlook::Dry(pct) => Some(lang.dry_today(pct)),
        RainOutlook::Unknown => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WeatherHeaderText {
    pub temperature: Option<String>,
    /// e.g. `82 %`; `None` when the reading carried no humidity.
    pub humidity: Option<String>,
    pub detail: String,
    pub age: Option<String>,
    pub age_is_warning: bool,
}

/// Header weather text. The age of the reading is always shown
/// (`req-clock-weather-func`), muted while fresh and in the warning color
/// once stale.
pub fn format_weather_header(state: &WeatherPanelState, lang: Language) -> WeatherHeaderText {
    match state {
        WeatherPanelState::Fresh { reading, age } | WeatherPanelState::Stale { reading, age } => {
            let stale = matches!(state, WeatherPanelState::Stale { .. });
            let temp = reading.temp_c.round();
            let temp = if temp == 0.0 { 0.0 } else { temp };
            WeatherHeaderText {
                temperature: Some(format!("{temp:.0}°")),
                humidity: reading.humidity_pct.map(|pct| lang.percent(pct)),
                detail: lang
                    .precipitation_next_hour(reading.precip_probability_pct, reading.precip_kind),
                age: Some(if stale {
                    lang.stale_reading(age.whole_minutes())
                } else {
                    lang.reading_age(age.whole_minutes())
                }),
                age_is_warning: stale,
            }
        }
        WeatherPanelState::Unavailable => WeatherHeaderText {
            temperature: None,
            humidity: None,
            detail: lang.weather_unavailable().to_string(),
            age: None,
            age_is_warning: true,
        },
    }
}

/// Positions along a bar spanning civil dawn (0.0) to civil dusk (1.0).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DaylightBar {
    pub sunrise: f32,
    pub sunset: f32,
    pub now: Option<f32>,
}

fn fraction_between(
    start: jiff::civil::DateTime,
    end: jiff::civil::DateTime,
    at: jiff::civil::DateTime,
) -> Option<f32> {
    let span = end.duration_since(start).as_secs_f64();
    if !span.is_finite() || span <= 0.0 {
        return None;
    }
    Some((at.duration_since(start).as_secs_f64() / span) as f32)
}

pub fn daylight_bar(window: &DaylightWindow, now: jiff::civil::DateTime) -> Option<DaylightBar> {
    let sunrise =
        fraction_between(window.civil_dawn, window.civil_dusk, window.sunrise)?.clamp(0.0, 1.0);
    let sunset =
        fraction_between(window.civil_dawn, window.civil_dusk, window.sunset)?.clamp(0.0, 1.0);
    // An out-of-order solar event pairing shouldn't be possible, but
    // `draw_daylight` clamps `now` into `sunrise..=sunset`, which panics if
    // `sunrise > sunset`. Rather than silently swap the two (which would
    // draw a bar lit in the wrong place), treat it the same as any other
    // unusable window: no bar at all.
    if sunrise > sunset {
        return None;
    }
    let now = fraction_between(window.civil_dawn, window.civil_dusk, now)
        .filter(|fraction| (0.0..=1.0).contains(fraction));
    Some(DaylightBar {
        sunrise,
        sunset,
        now,
    })
}

pub fn local_civil_now(clock: &LocalClock) -> Option<jiff::civil::DateTime> {
    jiff::civil::DateTime::new(
        clock.year,
        clock.month as i8,
        clock.day as i8,
        clock.hour as i8,
        clock.minute as i8,
        clock.second as i8,
        0,
    )
    .ok()
}

/// Rows of the standings table that fit between `table_top` and the bottom
/// margin; the table keeps the top of the provider's ranking.
pub fn standings_rows_that_fit(table_top: f32, screen_height: f32) -> usize {
    let available = screen_height
        - STANDINGS_BOTTOM_MARGIN
        - table_top
        - STANDINGS_HEADER_HEIGHT
        - STANDINGS_COL_HEADER_HEIGHT;
    if !available.is_finite() || available <= 0.0 {
        return 0;
    }
    ((available / STANDINGS_ROW_HEIGHT).floor() as usize).min(MAX_STANDINGS_ROWS_PER_PANEL)
}

/// Width the glance view is designed for: one fixed 1200 px column that is
/// scaled uniformly to the window, so the panel's 1200×1920 layout stays
/// identical on any resolution or aspect ratio.
pub const DESIGN_WIDTH: f32 = 1200.0;
/// Height at which the layout is complete: three station cards, the daylight
/// bar and a standings table. Windows with a wider aspect than 1200:1920 are
/// scaled to this height and the column is centered; taller windows extend
/// the layout downward and show more standings rows.
pub const DESIGN_HEIGHT: f32 = 1920.0;

/// Mapping between window pixels and the glance view's logical coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Viewport {
    /// Window pixels per logical pixel.
    pub scale: f32,
    /// Logical size of the whole window (at least the design size).
    pub logical_width: f32,
    pub logical_height: f32,
    /// Logical x of the 1200 px column's left edge.
    pub column_x: f32,
}

impl Viewport {
    pub fn new(window_width: f32, window_height: f32) -> Self {
        let valid = |value: f32| value.is_finite() && value > 0.0;
        let (width, height) = if valid(window_width) && valid(window_height) {
            (window_width, window_height)
        } else {
            (DESIGN_WIDTH, DESIGN_HEIGHT)
        };
        let scale = (width / DESIGN_WIDTH).min(height / DESIGN_HEIGHT);
        let logical_width = width / scale;
        Viewport {
            scale,
            logical_width,
            logical_height: height / scale,
            column_x: (logical_width - DESIGN_WIDTH) / 2.0,
        }
    }

    pub fn from_screen() -> Self {
        Self::new(
            macroquad::window::screen_width(),
            macroquad::window::screen_height(),
        )
    }

    /// Window-pixel position (a tap or the mouse) to logical coordinates,
    /// where the column spans x = 0..DESIGN_WIDTH.
    pub fn to_logical(&self, x: f32, y: f32) -> (f32, f32) {
        (x / self.scale - self.column_x, y / self.scale)
    }

    /// Camera mapping logical coordinates (y down) onto the whole window.
    /// `Camera2D::from_display_rect` negates the y zoom, which renders
    /// mirrored in this macroquad version, so the zoom is built directly.
    fn camera(&self) -> macroquad::camera::Camera2D {
        macroquad::camera::Camera2D {
            target: macroquad::math::vec2(
                self.logical_width / 2.0 - self.column_x,
                self.logical_height / 2.0,
            ),
            zoom: macroquad::math::vec2(2.0 / self.logical_width, 2.0 / self.logical_height),
            ..Default::default()
        }
    }
}

/// What the calendar panel needs to draw itself.
#[derive(Debug, Clone, Copy)]
pub struct CalendarPanelView<'a> {
    pub state: &'a CalendarPanelState,
    pub now: OffsetDateTime,
    pub time_zone: &'a str,
}

/// What the ideas panel needs to draw itself.
#[derive(Debug, Clone, Copy)]
pub struct IdeasPanelView<'a> {
    /// `None` when the sheet has never been read.
    pub picks: Option<&'a [&'a Idea]>,
    pub expanded: Option<&'a str>,
    pub stale_age: Option<time::Duration>,
    pub skipped_rows: usize,
}

/// The running version, shown small in the daylight strip; `warn` when the
/// last update was rolled back and the text says so.
#[derive(Debug, Clone, Copy)]
pub struct VersionLabel<'a> {
    pub text: &'a str,
    pub warn: bool,
}

pub struct FlatDashboardFrame<'a> {
    pub clock: &'a LocalClock,
    pub weather: &'a WeatherPanelState,
    pub stations: &'a [StationHeaderMeta<'a>],
    pub layout: &'a DashboardLayout,
    pub daylight: Option<&'a DaylightWindow>,
    pub palette: &'a GlancePalette,
    /// `None` when neither a competition nor the calendar has a panel to show.
    pub standings: Option<StandingsRenderContext<'a>>,
    pub standings_state: &'a StandingsPanelState,
    /// When set, the bottom panel shows the calendar instead of a
    /// league table; `standings` still supplies the panel dots.
    pub calendar: Option<CalendarPanelView<'a>>,
    /// When set, the bottom panel shows today's ideas.
    pub ideas: Option<IdeasPanelView<'a>>,
    pub version: Option<VersionLabel<'a>>,
    pub viewport: Viewport,
}

pub fn render_flat_dashboard(frame: &FlatDashboardFrame<'_>, theme: &Theme) {
    use macroquad::camera::{set_camera, set_default_camera};
    use macroquad::window::clear_background;

    let screen_w = DESIGN_WIDTH;
    let screen_h = frame.viewport.logical_height;
    let colors = frame.palette;
    clear_background(colors.background);
    set_camera(&frame.viewport.camera());

    draw_header(frame.clock, frame.weather, screen_w, colors, theme);
    for (meta, card) in frame.stations.iter().zip(frame.layout.stations.iter()) {
        draw_station_card(meta, card, screen_w, colors, theme);
    }
    let version_width = frame.daylight.map_or(screen_w / 2.0, |window| {
        draw_daylight(
            window,
            local_civil_now(frame.clock),
            frame.layout.daylight_top,
            screen_w,
            colors,
            theme,
        )
    });
    if let Some(version) = frame.version {
        draw_version_label(
            version,
            frame.layout.daylight_top,
            screen_w,
            version_width,
            colors,
            theme,
        );
    }
    if let Some(standings) = &frame.standings {
        match (&frame.calendar, &frame.ideas) {
            (_, Some(ideas)) => draw_ideas(
                standings,
                ideas,
                frame.layout.standings_top,
                screen_w,
                screen_h,
                colors,
                theme,
            ),
            (Some(calendar), None) => draw_calendar(
                standings,
                calendar,
                frame.layout.standings_top,
                screen_w,
                screen_h,
                colors,
                theme,
            ),
            (None, None) => draw_standings(
                standings,
                frame.standings_state,
                frame.layout.standings_top,
                screen_w,
                screen_h,
                colors,
                theme,
            ),
        }
    }
    set_default_camera();
}

fn text_width(text: &str, font: &Font, size: u16) -> f32 {
    macroquad::text::measure_text(text, Some(font), size, 1.0).width
}

fn draw_text(text: &str, x: f32, baseline: f32, font: &Font, size: u16, color: Color) {
    macroquad::text::draw_text_ex(
        text,
        x,
        baseline,
        macroquad::text::TextParams {
            font: Some(font),
            font_size: size,
            color,
            ..Default::default()
        },
    );
}

fn draw_text_right(text: &str, right: f32, baseline: f32, font: &Font, size: u16, color: Color) {
    let width = text_width(text, font, size);
    draw_text(text, right - width, baseline, font, size, color);
}

fn fit_text(text: &str, max_width: f32, font: &Font, size: u16) -> String {
    if text_width(text, font, size) <= max_width {
        return text.to_string();
    }
    // Measures each character once and tracks a running total, rather than
    // re-measuring the whole (growing) prefix on every character - this is
    // called several times per frame, so an O(n) walk over O(1)-sized
    // allocations matters more than it would one-off.
    let ellipsis_width = text_width("…", font, size);
    let budget = max_width - ellipsis_width;
    let mut width = 0.0;
    let mut clipped = String::new();
    for ch in text.chars() {
        let ch_width = text_width(&ch.to_string(), font, size);
        if width + ch_width > budget {
            break;
        }
        width += ch_width;
        clipped.push(ch);
    }
    format!("{}…", clipped.trim_end())
}

fn fill_rounded_rect(x: f32, y: f32, w: f32, h: f32, radius: f32, color: Color) {
    use macroquad::shapes::{draw_circle, draw_rectangle};
    let r = radius.min(w / 2.0).min(h / 2.0).max(0.0);
    draw_rectangle(x + r, y, w - 2.0 * r, h, color);
    draw_rectangle(x, y + r, r, h - 2.0 * r, color);
    draw_rectangle(x + w - r, y + r, r, h - 2.0 * r, color);
    for (cx, cy) in [
        (x + r, y + r),
        (x + w - r, y + r),
        (x + r, y + h - r),
        (x + w - r, y + h - r),
    ] {
        draw_circle(cx, cy, r, color);
    }
}

/// Outlined rounded rect: `(radius, thickness)` of the outline in `color`,
/// filled inside with `fill`.
fn stroke_rounded_rect(
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    (radius, thickness): (f32, f32),
    color: Color,
    fill: Color,
) {
    fill_rounded_rect(x, y, w, h, radius, color);
    fill_rounded_rect(
        x + thickness,
        y + thickness,
        w - 2.0 * thickness,
        h - 2.0 * thickness,
        (radius - thickness).max(0.0),
        fill,
    );
}

/// Pill with a label; returns its width.
fn draw_badge(
    label: &str,
    x: f32,
    y: f32,
    height: f32,
    size: u16,
    fill: Color,
    font: &Font,
) -> f32 {
    let width = text_width(label, font, size) + 28.0;
    fill_rounded_rect(x, y, width, height, 8.0, fill);
    let baseline = y + height / 2.0 + f32::from(size) * 0.36;
    draw_text(
        label,
        x + 14.0,
        baseline,
        font,
        size,
        badge_text_color(fill),
    );
    width
}

fn tone_color(tone: CountdownTone, colors: &GlancePalette) -> Color {
    match tone {
        CountdownTone::Now | CountdownTone::Soon => colors.warn,
        CountdownTone::Later => colors.text,
        CountdownTone::TooLate => colors.muted,
    }
}

/// Right edge of the hourly rain strip: stops short of the "rain next hour"
/// line (x >= 835) and the humidity label above it (bottom y ~ 140).
const RAIN_STRIP_RIGHT: f32 = 830.0;
const RAIN_STRIP_BASELINE: f32 = 222.0;
const RAIN_STRIP_HEIGHT: f32 = 66.0;

/// One bar per local hour of today: height is that hour's precipitation
/// probability, amber at or above the rain threshold, muted below it. Hours
/// already past are dimmed and the current hour is underlined, so the eye
/// lands on what is still to come.
fn draw_rain_strip(
    hourly_pct: &[Option<u8>; 24],
    now_hour: u8,
    left: f32,
    right: f32,
    colors: &GlancePalette,
) {
    use macroquad::shapes::draw_rectangle;

    let pitch = (right - left) / 24.0;
    // Too narrow to read (a very wide badge): show nothing rather than mush.
    if pitch < 5.0 {
        return;
    }
    let pitch = pitch.min(12.0);
    let bar_w = (pitch * 0.7).floor().max(3.0);
    for (hour, pct) in hourly_pct.iter().enumerate() {
        let height = rain_bar_height(*pct, RAIN_STRIP_HEIGHT);
        if height <= 0.0 {
            continue;
        }
        let base = match pct {
            Some(pct) if *pct >= RAIN_TODAY_THRESHOLD_PCT => colors.now_fill,
            _ => colors.muted,
        };
        let color = if hour < usize::from(now_hour) {
            Color { a: 0.4, ..base }
        } else {
            base
        };
        let x = left + hour as f32 * pitch;
        draw_rectangle(x, RAIN_STRIP_BASELINE - height, bar_w, height, color);
    }
    let marker_x = left + f32::from(now_hour.min(23)) * pitch;
    draw_rectangle(marker_x, RAIN_STRIP_BASELINE + 3.0, bar_w, 3.0, colors.text);
}

fn draw_header(
    clock: &LocalClock,
    weather: &WeatherPanelState,
    screen_w: f32,
    colors: &GlancePalette,
    theme: &Theme,
) {
    use macroquad::shapes::draw_rectangle;

    let left = SCREEN_MARGIN_X + 16.0;
    let right = screen_w - SCREEN_MARGIN_X - 16.0;

    draw_text(
        &format_header_time(clock),
        left - 6.0,
        168.0,
        theme.display,
        184,
        colors.text,
    );
    let date_text = format_local_date(clock, theme.lang);
    draw_text(&date_text, left, 216.0, theme.sans, 40, colors.muted);

    // Solid amber for rain, a quiet surface pill for dry: rain is the one
    // that changes what you do, so only it should catch the eye.
    let text = format_weather_header(weather, theme.lang);
    let detail_w = text_width(&text.detail, theme.sans, 36);
    let age_w = text
        .age
        .as_deref()
        .map_or(0.0, |age| text_width(age, theme.sans, 30));
    let outlook = rain_outlook(weather, clock);
    if let Some(label) = format_rain_today(outlook, theme.lang) {
        let fill = match outlook {
            RainOutlook::Wet(..) => colors.now_fill,
            _ => colors.surface,
        };
        let badge_x = left + text_width(&date_text, theme.sans, 40) + 28.0;
        let badge_w = draw_badge(&label, badge_x, 180.0, 44.0, 30, fill, theme.display);
        if let Some(day) = todays_rain(weather, clock) {
            draw_rain_strip(
                &day.hourly_pct,
                clock.hour,
                badge_x + badge_w + 24.0,
                // The weather lines on its right differ in length by language.
                RAIN_STRIP_RIGHT.min(right - detail_w.max(age_w) - 16.0),
                colors,
            );
        }
    }

    match &text.temperature {
        Some(temperature) => {
            draw_text_right(temperature, right, 128.0, theme.display, 132, colors.text);
            // Sits left of the temperature, in the free band between the
            // clock/rain badge and the weather block.
            if let Some(humidity) = &text.humidity {
                let humidity_right = right - text_width(temperature, theme.display, 132) - 36.0;
                draw_text_right(
                    humidity,
                    humidity_right,
                    100.0,
                    theme.display,
                    64,
                    colors.text,
                );
                draw_text_right(
                    theme.lang.humidity(),
                    humidity_right,
                    134.0,
                    theme.sans,
                    30,
                    colors.muted,
                );
            }
            draw_text_right(&text.detail, right, 176.0, theme.sans, 36, colors.text);
        }
        None => draw_text_right(&text.detail, right, 128.0, theme.sans, 40, colors.warn),
    }
    if let Some(age) = &text.age {
        let color = if text.age_is_warning {
            colors.warn
        } else {
            colors.muted
        };
        draw_text_right(age, right, 216.0, theme.sans, 30, color);
    }

    draw_rectangle(
        SCREEN_MARGIN_X,
        HEADER_HEIGHT - 2.0,
        screen_w - 2.0 * SCREEN_MARGIN_X,
        2.0,
        colors.rule,
    );
}

fn draw_station_card(
    meta: &StationHeaderMeta<'_>,
    card: &StationCardLayout,
    screen_w: f32,
    colors: &GlancePalette,
    theme: &Theme,
) {
    use macroquad::shapes::{draw_rectangle, draw_triangle_lines};

    let card_x = SCREEN_MARGIN_X;
    let card_w = screen_w - 2.0 * SCREEN_MARGIN_X;
    let inner_x = card_x + CARD_PADDING_X;
    let inner_right = card_x + card_w - CARD_PADDING_X;
    fill_rounded_rect(
        card_x,
        card.top,
        card_w,
        card.bottom - card.top,
        CARD_RADIUS,
        colors.surface,
    );

    let mode_color = glance_mode_color(meta.mode, colors);
    let header_y = card.top + STATION_CARD_PADDING_Y;
    let header_mid = header_y + STATION_HEADER_HEIGHT / 2.0;
    let badge_w = draw_badge(
        theme.lang.transit_mode(meta.mode),
        inner_x,
        header_mid - 20.0,
        40.0,
        24,
        mode_color,
        theme.display,
    );
    // The stale pill's position is needed up front so the name/walk text
    // can be fit into whatever room is left before it, rather than drawn
    // blind and overlapping once the pill is added after.
    let stale_pill = card.stale_age_min.map(|minutes| {
        let note = theme.lang.updated_ago(minutes);
        let size = 28;
        let pill_w = text_width(&note, theme.sans, size) + 36.0;
        (note, inner_right - pill_w, pill_w, size)
    });
    let header_right_limit = stale_pill
        .as_ref()
        .map(|(_, pill_x, _, _)| pill_x - 16.0)
        .unwrap_or(inner_right);

    let name_x = inner_x + badge_w + 20.0;
    let name = fit_text(meta.name, header_right_limit - name_x, theme.display, 46);
    draw_text(
        &name,
        name_x,
        header_mid + 16.0,
        theme.display,
        46,
        colors.text,
    );
    let walk = theme.lang.walk_time(meta.walk_time_min);
    let walk_x = name_x + text_width(&name, theme.display, 46) + 20.0;
    let walk = fit_text(&walk, header_right_limit - walk_x, theme.sans, 32);
    draw_text(
        &walk,
        walk_x,
        header_mid + 12.0,
        theme.sans,
        32,
        colors.muted,
    );

    if let Some((note, pill_x, pill_w, size)) = stale_pill {
        stroke_rounded_rect(
            pill_x,
            header_mid - 22.0,
            pill_w,
            44.0,
            (22.0, 2.0),
            colors.warn,
            colors.surface,
        );
        draw_text(
            &note,
            pill_x + 18.0,
            header_mid + 10.0,
            theme.sans,
            size,
            colors.warn,
        );
    }

    if let Some(empty) = card.empty {
        let baseline = header_y + STATION_HEADER_HEIGHT + 46.0;
        let (status, color) = match empty {
            EmptyDepartures::NoneScheduled => (theme.lang.no_departures(), colors.muted),
            EmptyDepartures::FeedUnavailable => (theme.lang.departures_unavailable(), colors.down),
        };
        draw_text(status, inner_x, baseline, theme.sans, 36, color);
    }

    for (index, row) in card.rows.iter().enumerate() {
        if index > 0 {
            draw_rectangle(inner_x, row.y, inner_right - inner_x, 1.0, colors.rule);
        }
        if row.is_hero {
            draw_hero_row(row, mode_color, inner_x, inner_right, colors, theme);
        } else {
            draw_secondary_row(row, mode_color, inner_x, inner_right, colors, theme);
        }
        if let Some(detail) = &row.expanded {
            let detail_max_width = inner_right - inner_x;
            let mut baseline = detail.y + 34.0;
            for line in &detail.disruption_lines {
                let fitted = fit_text(line, detail_max_width, theme.sans, 30);
                draw_text(&fitted, inner_x, baseline, theme.sans, 30, colors.warn);
                baseline += 40.0;
            }
            if !detail.upcoming.is_empty() {
                let countdowns: Vec<String> = detail
                    .upcoming
                    .iter()
                    .map(|countdown| format_countdown(*countdown, theme.lang))
                    .collect();
                let upcoming = theme.lang.upcoming(&countdowns.join(" · "));
                let fitted = fit_text(&upcoming, detail_max_width, theme.sans, 30);
                draw_text(&fitted, inner_x, baseline, theme.sans, 30, colors.text);
            }
        }
    }

    if let Some(disruption) = &card.disruption {
        draw_rectangle(
            inner_x,
            disruption.y - 6.0,
            inner_right - inner_x,
            1.0,
            colors.rule,
        );
        let icon = 30.0;
        let icon_y = disruption.y + 6.0;
        let a = macroquad::math::vec2(inner_x + icon / 2.0, icon_y);
        let b = macroquad::math::vec2(inner_x, icon_y + icon);
        let c = macroquad::math::vec2(inner_x + icon, icon_y + icon);
        draw_triangle_lines(a, b, c, 3.0, colors.warn);
        draw_rectangle(
            inner_x + icon / 2.0 - 1.5,
            icon_y + 10.0,
            3.0,
            10.0,
            colors.warn,
        );
        draw_rectangle(
            inner_x + icon / 2.0 - 1.5,
            icon_y + 23.0,
            3.0,
            3.0,
            colors.warn,
        );
        let text_x = inner_x + icon + 16.0;
        let mut baseline = disruption.y + 32.0;
        for line in &disruption.lines {
            let fitted = fit_text(line, inner_right - text_x, theme.sans, 30);
            draw_text(&fitted, text_x, baseline, theme.sans, 30, colors.warn);
            baseline += DISRUPTION_LINE_HEIGHT;
        }
    }
}

fn draw_line_badge(
    line: &str,
    (x, y): (f32, f32),
    height: f32,
    size: u16,
    mode_color: Color,
    colors: &GlancePalette,
    theme: &Theme,
) -> f32 {
    let width = (text_width(line, theme.display, size) + 24.0).max(72.0);
    stroke_rounded_rect(x, y, width, height, (8.0, 3.0), mode_color, colors.surface);
    let label_w = text_width(line, theme.display, size);
    let baseline = y + height / 2.0 + f32::from(size) * 0.36;
    draw_text(
        line,
        x + (width - label_w) / 2.0,
        baseline,
        theme.display,
        size,
        colors.text,
    );
    width
}

fn draw_hero_row(
    row: &DepartureRowLayout,
    mode_color: Color,
    inner_x: f32,
    inner_right: f32,
    colors: &GlancePalette,
    theme: &Theme,
) {
    let tone = countdown_tone(row.group.countdown_min);
    let hero = hero_countdown(row.group.countdown_min, theme.lang);
    let block_y = row.y + 4.0;
    let block_h = row.height - 8.0;
    let block_mid = block_y + block_h / 2.0;

    // A countdown wide enough to not fit the nominal block (e.g. a 3-digit
    // minute count) must push the line/destination block to its right
    // rather than overlap it - `block_width` is only ever widened, never
    // narrowed, so the usual case keeps today's fixed layout.
    let mut block_width = HERO_BLOCK_WIDTH;

    let foreground = if tone == CountdownTone::Now {
        fill_rounded_rect(
            inner_x,
            block_y,
            HERO_BLOCK_WIDTH,
            block_h,
            16.0,
            colors.now_fill,
        );
        colors.now_text
    } else {
        tone_color(tone, colors)
    };

    if hero.lead.is_empty() {
        let size = 96;
        let width = text_width(&hero.value, theme.display, size);
        block_width = block_width.max(width);
        let x = inner_x + (HERO_BLOCK_WIDTH - width) / 2.0;
        draw_text(
            &hero.value,
            x,
            block_mid + 34.0,
            theme.display,
            size,
            foreground,
        );
    } else {
        let (lead_size, value_size, unit_size) = (36, 132, 36);
        let lead_w = text_width(hero.lead, theme.sans, lead_size);
        let value_w = text_width(&hero.value, theme.display, value_size);
        let unit_w = text_width(hero.unit, theme.sans, unit_size);
        let total = lead_w + 14.0 + value_w + 12.0 + unit_w;
        block_width = block_width.max(total);
        let mut x = inner_x + ((HERO_BLOCK_WIDTH - total) / 2.0).max(0.0);
        let baseline = block_mid + 47.0;
        draw_text(hero.lead, x, baseline, theme.sans, lead_size, foreground);
        x += lead_w + 14.0;
        draw_text(
            &hero.value,
            x,
            baseline,
            theme.display,
            value_size,
            foreground,
        );
        x += value_w + 12.0;
        draw_text(hero.unit, x, baseline, theme.sans, unit_size, foreground);
    }

    let text_x = inner_x + block_width + 36.0;
    let badge_w = draw_line_badge(
        &row.group.line,
        (text_x, block_mid - 50.0),
        52.0,
        32,
        mode_color,
        colors,
        theme,
    );
    let dest_x = text_x + badge_w + 18.0;
    let destination = fit_text(
        &row.group.destination,
        inner_right - dest_x,
        theme.display,
        44,
    );
    draw_text(
        &destination,
        dest_x,
        block_mid - 9.0,
        theme.display,
        44,
        colors.text,
    );
    if let Some(following) = format_following_countdowns(&row.group.following, theme.lang) {
        draw_text(
            &following,
            text_x,
            block_mid + 50.0,
            theme.sans,
            34,
            colors.muted,
        );
    }
}

fn draw_secondary_row(
    row: &DepartureRowLayout,
    mode_color: Color,
    inner_x: f32,
    inner_right: f32,
    colors: &GlancePalette,
    theme: &Theme,
) {
    let mid = row.y + row.height / 2.0;
    let tone = countdown_tone(row.group.countdown_min);
    let hero = hero_countdown(row.group.countdown_min, theme.lang);
    let countdown = if hero.lead.is_empty() {
        hero.value
    } else {
        format!("{} {} {}", hero.lead, hero.value, hero.unit)
    };
    let countdown_w = text_width(&countdown, theme.display, 42);
    draw_text_right(
        &countdown,
        inner_right,
        mid + 15.0,
        theme.display,
        42,
        tone_color(tone, colors),
    );

    let badge_w = draw_line_badge(
        &row.group.line,
        (inner_x, mid - 22.0),
        44.0,
        28,
        mode_color,
        colors,
        theme,
    );
    let dest_x = inner_x + badge_w + 18.0;
    let following = format_following_countdowns(&row.group.following, theme.lang);
    let following_w = following
        .as_deref()
        .map(|text| text_width(text, theme.sans, 30) + 24.0)
        .unwrap_or(0.0);
    // No floor on the available width: a wide countdown plus a long
    // "following" list can legitimately leave less than 80px for the
    // destination, and `fit_text` degrades to "…" rather than overlapping
    // the countdown that's already drawn to its right.
    let dest_max = (inner_right - countdown_w - 32.0 - dest_x - following_w).max(0.0);
    let destination = fit_text(&row.group.destination, dest_max, theme.sans, 38);
    draw_text(
        &destination,
        dest_x,
        mid + 13.0,
        theme.sans,
        38,
        colors.text,
    );
    if let Some(following) = following {
        let x = dest_x + text_width(&destination, theme.sans, 38) + 24.0;
        draw_text(&following, x, mid + 11.0, theme.sans, 30, colors.muted);
    }
}

/// Centered under the daylight bar, between the sunrise and sunset labels:
/// readable up close, quiet from across the room.
fn draw_version_label(
    version: VersionLabel<'_>,
    daylight_top: f32,
    screen_w: f32,
    max_width: f32,
    colors: &GlancePalette,
    theme: &Theme,
) {
    let size = 22;
    let text = fit_text(version.text, max_width, theme.sans, size);
    let width = text_width(&text, theme.sans, size);
    let color = if version.warn {
        colors.warn
    } else {
        colors.muted
    };
    draw_text(
        &text,
        (screen_w - width) / 2.0,
        daylight_top + 120.0,
        theme.sans,
        size,
        color,
    );
}

pub fn daylight_trend_color(direction: DaylightTrendDirection, colors: &GlancePalette) -> Color {
    match direction {
        DaylightTrendDirection::Longer => colors.up,
        DaylightTrendDirection::Shorter => colors.down,
        DaylightTrendDirection::Unchanged => colors.muted,
    }
}

pub fn daylight_labels(
    screen_w: f32,
    sunrise_width: f32,
    sunset_width: f32,
    sunrise_x: f32,
    sunset_x: f32,
) -> (f32, f32, f32) {
    let margin = SCREEN_MARGIN_X + 16.0;
    let gap = 16.0;
    let label_limit = screen_w * 0.375 - gap;
    let rise = sunrise_x.min(label_limit - sunrise_width).max(margin);
    let set = sunset_x
        .max(screen_w - label_limit + sunset_width)
        .min(screen_w - margin);
    let inset = (rise + sunrise_width).max(screen_w - set + sunset_width) + gap;
    (rise, set, (screen_w - 2.0 * inset).min(screen_w / 2.0))
}

fn draw_daylight(
    window: &DaylightWindow,
    now: Option<jiff::civil::DateTime>,
    top: f32,
    screen_w: f32,
    colors: &GlancePalette,
    theme: &Theme,
) -> f32 {
    use macroquad::shapes::draw_rectangle;

    let left = SCREEN_MARGIN_X + 16.0;
    let right = screen_w - SCREEN_MARGIN_X - 16.0;
    let width = right - left;
    let text = format_daylight_strip(window, theme.lang);

    let label = |name: &str, value: &str| format!("{name} {value}");
    let sunrise = label(theme.lang.sunrise(), &text.sunrise_text);
    let sunset = label(theme.lang.sunset(), &text.sunset_text);
    let width_with_trend = |value: &str, trend: Option<&DaylightTrend>, font: &Font, size| {
        text_width(value, font, size)
            + trend.map_or(0.0, |trend| 16.0 + text_width(&trend.text, font, size))
    };
    let draw_label = |value: &str, trend: Option<&DaylightTrend>, font: &Font, size, x, y| {
        draw_text(value, x, y, font, size, colors.text);
        if let Some(trend) = trend {
            let color = daylight_trend_color(trend.direction, colors);
            let trend_x = x + text_width(value, font, size) + 16.0;
            draw_text(&trend.text, trend_x, y, font, size, color);
        }
    };
    let duration_w = width_with_trend(&text.duration_text, text.trend.as_ref(), theme.display, 34);
    draw_label(
        &text.duration_text,
        text.trend.as_ref(),
        theme.display,
        34,
        left + (width - duration_w) / 2.0,
        top + 40.0,
    );

    let bar_y = top + 64.0;
    let bar_h = 20.0;
    draw_rectangle(left, bar_y, width, bar_h, colors.twilight);

    let bar = now.and_then(|now| daylight_bar(window, now));
    if let Some(bar) = bar {
        let day_x = left + width * bar.sunrise;
        let day_w = width * (bar.sunset - bar.sunrise);
        draw_rectangle(day_x, bar_y, day_w, bar_h, colors.rule);
        if let Some(now_fraction) = bar.now {
            let lit = (now_fraction.clamp(bar.sunrise, bar.sunset) - bar.sunrise) * width;
            draw_rectangle(day_x, bar_y, lit, bar_h, colors.sun);
            let marker_x = left + width * now_fraction;
            fill_rounded_rect(
                marker_x - 4.0,
                bar_y - 12.0,
                8.0,
                bar_h + 24.0,
                4.0,
                colors.text,
            );
        }
    }

    let sunrise_w = width_with_trend(&sunrise, text.sunrise_trend.as_ref(), theme.sans, 30);
    let sunset_w = width_with_trend(&sunset, text.sunset_trend.as_ref(), theme.sans, 30);
    let sunrise_x = bar.map_or(left, |bar| left + width * bar.sunrise);
    let sunset_x = bar.map_or(right, |bar| left + width * bar.sunset);
    let (rise, set, version_width) =
        daylight_labels(screen_w, sunrise_w, sunset_w, sunrise_x, sunset_x);
    draw_label(
        &sunrise,
        text.sunrise_trend.as_ref(),
        theme.sans,
        30,
        rise,
        top + 122.0,
    );
    draw_label(
        &sunset,
        text.sunset_trend.as_ref(),
        theme.sans,
        30,
        set - sunset_w,
        top + 122.0,
    );

    draw_text(
        &label(theme.lang.dawn(), &text.civil_dawn_text),
        left,
        top + 40.0,
        theme.sans,
        28,
        colors.muted,
    );
    draw_text_right(
        &label(theme.lang.dusk(), &text.civil_dusk_text),
        right,
        top + 40.0,
        theme.sans,
        28,
        colors.muted,
    );
    version_width
}

fn standings_rows(state: &StandingsPanelState) -> &[StandingsRow] {
    match state {
        StandingsPanelState::Fresh(rows) | StandingsPanelState::Stale { rows, .. } => rows,
        StandingsPanelState::Unavailable => &[],
    }
}

/// Title, subtitle, stale note and panel dots shared by
/// the standings and calendar panels.
#[allow(clippy::too_many_arguments)]
fn draw_panel_header(
    context: &StandingsRenderContext<'_>,
    title: &str,
    season: &str,
    stale_note: Option<String>,
    top: f32,
    (left, right): (f32, f32),
    colors: &GlancePalette,
    theme: &Theme,
) {
    use macroquad::shapes::{draw_circle, draw_circle_lines, draw_rectangle};

    let header_baseline = top + 50.0;
    draw_text(title, left, header_baseline, theme.display, 42, colors.text);
    let mut x = left + text_width(title, theme.display, 42) + 20.0;
    if !season.is_empty() {
        draw_text(
            season,
            x,
            header_baseline - 2.0,
            theme.sans,
            30,
            colors.muted,
        );
        x += text_width(season, theme.sans, 30) + 20.0;
    }
    if let Some(note) = stale_note {
        draw_text(&note, x, header_baseline - 2.0, theme.sans, 28, colors.warn);
    }

    let dot_spacing = 32.0;
    let dots_w = dot_spacing * context.panel_count.saturating_sub(1) as f32;
    let mut dot_x = right - dots_w - 8.0;
    for index in 0..context.panel_count {
        let cy = header_baseline - 12.0;
        if index == context.active_index {
            draw_circle(dot_x, cy, 9.0, colors.text);
        } else {
            draw_circle_lines(dot_x, cy, 8.0, 2.0, colors.muted);
        }
        dot_x += dot_spacing;
    }

    let rule_y = top + STANDINGS_HEADER_HEIGHT - 6.0;
    draw_rectangle(left, rule_y, right - left, 2.0, colors.rule);
}

/// Rows of the calendar list that fit between `top` and the bottom margin.
pub fn calendar_rows_that_fit(top: f32, screen_height: f32) -> usize {
    let available = screen_height - STANDINGS_BOTTOM_MARGIN - top - STANDINGS_HEADER_HEIGHT;
    if !available.is_finite() || available <= 0.0 {
        return 0;
    }
    ((available / CALENDAR_ROW_HEIGHT).floor() as usize).min(MAX_CALENDAR_ROWS)
}

fn draw_calendar(
    context: &StandingsRenderContext<'_>,
    view: &CalendarPanelView<'_>,
    top: f32,
    screen_w: f32,
    screen_h: f32,
    colors: &GlancePalette,
    theme: &Theme,
) {
    let left = SCREEN_MARGIN_X + 16.0;
    let right = screen_w - SCREEN_MARGIN_X - 16.0;
    let (events, stale_note) = match view.state {
        CalendarPanelState::Fresh(events) => (events.as_slice(), None),
        CalendarPanelState::Stale { events, age } => (
            events.as_slice(),
            Some(theme.lang.updated_ago(age.whole_minutes())),
        ),
        CalendarPanelState::Unavailable => (&[][..], None),
    };
    draw_panel_header(
        context,
        theme.lang.calendar(),
        "",
        stale_note,
        top,
        (left, right),
        colors,
        theme,
    );

    if matches!(view.state, CalendarPanelState::Unavailable) {
        // Matches draw_station_card: an actual fetch failure is drawn in
        // colors.down, distinct from the merely-empty "nothing scheduled"
        // case below.
        draw_text(
            theme.lang.calendar_unavailable(),
            left,
            top + STANDINGS_HEADER_HEIGHT + 48.0,
            theme.sans,
            34,
            colors.down,
        );
        return;
    }

    let visible = calendar_rows_that_fit(top, screen_h);
    if visible == 0 {
        // No vertical room for the list, not necessarily an empty
        // calendar: drawing the empty-calendar text here would misreport a
        // too-short panel as having no upcoming events.
        return;
    }
    let rows = upcoming_calendar_rows(events, view.now, view.time_zone, visible, theme.lang);
    if rows.is_empty() {
        draw_text(
            theme.lang.calendar_empty(),
            left,
            top + STANDINGS_HEADER_HEIGHT + 48.0,
            theme.sans,
            34,
            colors.muted,
        );
        return;
    }

    let col_time = left + 190.0;
    let col_title = left + 440.0;
    for (slot, row) in rows.iter().enumerate() {
        let row_top = top + STANDINGS_HEADER_HEIGHT + slot as f32 * CALENDAR_ROW_HEIGHT;
        let baseline = row_top + 54.0;
        if row.happening_now {
            // Unlike draw_station_card, this panel draws no background of
            // its own - it sits directly on colors.background, where
            // colors.surface (normally a card background) is too close in
            // lightness to read as a highlight. colors.rule is the
            // lighter of the two existing non-text tokens.
            fill_rounded_rect(
                left - 12.0,
                row_top + 4.0,
                right - left + 24.0,
                CALENDAR_ROW_HEIGHT - 8.0,
                10.0,
                colors.rule,
            );
        }
        draw_text(&row.day, left, baseline, theme.sans, 32, colors.muted);
        draw_text(&row.time, col_time, baseline, theme.sans, 32, colors.text);
        let title = fit_text(&row.title, right - col_title, theme.display, 38);
        draw_text(&title, col_title, baseline, theme.display, 38, colors.text);
    }
}

/// Greedy word wrap into at most `max_lines` lines no wider than
/// `max_width`; text that does not fit ends the last line with `…`.
/// `measure` returns the drawn width of a string.
pub fn wrap_words(
    text: &str,
    max_width: f32,
    max_lines: usize,
    measure: impl Fn(&str) -> f32,
) -> Vec<String> {
    if max_lines == 0 {
        return Vec::new();
    }
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut words = text.split_whitespace();
    for word in words.by_ref() {
        let candidate = if current.is_empty() {
            word.to_string()
        } else {
            format!("{current} {word}")
        };
        if current.is_empty() || measure(&candidate) <= max_width {
            current = candidate;
            continue;
        }
        lines.push(std::mem::take(&mut current));
        current = word.to_string();
        if lines.len() == max_lines {
            break;
        }
    }
    let overflow = lines.len() == max_lines;
    if !overflow && !current.is_empty() {
        lines.push(current);
    }
    if (overflow || lines.iter().any(|line| measure(line) > max_width))
        && let Some(last) = lines.last_mut()
    {
        let mut clipped = if overflow {
            format!("{last}…")
        } else {
            last.clone()
        };
        while measure(&clipped) > max_width && clipped.chars().count() > 1 {
            let mut chars: Vec<char> = clipped.trim_end_matches('…').chars().collect();
            chars.pop();
            clipped = format!("{}…", chars.into_iter().collect::<String>().trim_end());
        }
        *last = clipped;
    }
    lines
}

const IDEA_DETAIL_LINE_HEIGHT: f32 = 44.0;

fn draw_ideas(
    context: &StandingsRenderContext<'_>,
    view: &IdeasPanelView<'_>,
    top: f32,
    screen_w: f32,
    screen_h: f32,
    colors: &GlancePalette,
    theme: &Theme,
) {
    let left = SCREEN_MARGIN_X + 16.0;
    let right = screen_w - SCREEN_MARGIN_X - 16.0;
    let stale_note = view
        .stale_age
        .map(|age| theme.lang.updated_ago(age.whole_minutes()));
    let skipped_note =
        (view.skipped_rows > 0).then(|| theme.lang.unreadable_rows(view.skipped_rows));
    draw_panel_header(
        context,
        theme.lang.ideas_today(),
        "",
        stale_note.or(skipped_note),
        top,
        (left, right),
        colors,
        theme,
    );

    let Some(picks) = view.picks else {
        draw_text(
            theme.lang.ideas_unavailable(),
            left,
            top + STANDINGS_HEADER_HEIGHT + 48.0,
            theme.sans,
            34,
            colors.down,
        );
        return;
    };
    if picks.is_empty() {
        draw_text(
            theme.lang.ideas_empty(),
            left,
            top + STANDINGS_HEADER_HEIGHT + 48.0,
            theme.sans,
            34,
            colors.muted,
        );
        return;
    }

    let titles: Vec<&str> = picks.iter().map(|idea| idea.title.as_str()).collect();
    let bottom = screen_h - STANDINGS_BOTTOM_MARGIN;
    for (idea, (row_top, height)) in picks
        .iter()
        .zip(idea_row_spans(top, &titles, view.expanded))
    {
        if row_top + IDEA_ROW_HEIGHT > bottom {
            break;
        }
        let expanded = view.expanded == Some(idea.title.as_str());
        if expanded {
            fill_rounded_rect(
                left - 12.0,
                row_top + 4.0,
                right - left + 24.0,
                (height - 8.0).min(bottom - row_top),
                10.0,
                colors.rule,
            );
        }
        let title = fit_text(&idea.title, right - left, theme.display, 42);
        draw_text(&title, left, row_top + 56.0, theme.display, 42, colors.text);
        draw_text(
            &idea_subtitle(idea, theme.lang),
            left,
            row_top + 98.0,
            theme.sans,
            30,
            colors.muted,
        );
        if expanded {
            let room =
                (row_top + IDEA_EXPANDED_ROW_HEIGHT).min(bottom) - (row_top + IDEA_ROW_HEIGHT);
            let max_lines = (room / IDEA_DETAIL_LINE_HEIGHT).floor().max(0.0) as usize;
            let details = if idea.details.is_empty() {
                theme.lang.idea_without_details()
            } else {
                idea.details.as_str()
            };
            let lines = wrap_words(details, right - left, max_lines, |text| {
                text_width(text, theme.sans, 32)
            });
            for (index, line) in lines.iter().enumerate() {
                draw_text(
                    line,
                    left,
                    row_top + IDEA_ROW_HEIGHT + 30.0 + index as f32 * IDEA_DETAIL_LINE_HEIGHT,
                    theme.sans,
                    32,
                    colors.text,
                );
            }
        }
    }
}

fn draw_standings(
    context: &StandingsRenderContext<'_>,
    state: &StandingsPanelState,
    top: f32,
    screen_w: f32,
    screen_h: f32,
    colors: &GlancePalette,
    theme: &Theme,
) {
    use macroquad::shapes::draw_rectangle;

    let left = SCREEN_MARGIN_X + 16.0;
    let right = screen_w - SCREEN_MARGIN_X - 16.0;
    let rows = standings_rows(state);

    let (title, season) = rows
        .first()
        .map(|row| (row.competition.as_str(), row.season.as_str()))
        .unwrap_or((context.competition_label, ""));
    let stale_note = match state {
        StandingsPanelState::Stale { age, .. } => Some(theme.lang.updated_ago(age.whole_minutes())),
        _ => None,
    };
    draw_panel_header(
        context,
        title,
        season,
        stale_note,
        top,
        (left, right),
        colors,
        theme,
    );

    if rows.is_empty() {
        let unavailable = matches!(state, StandingsPanelState::Unavailable);
        let status = if unavailable {
            theme.lang.standings_unavailable()
        } else {
            theme.lang.no_standings()
        };
        // Matches draw_station_card: an actual fetch failure is drawn in
        // colors.down, distinct from the merely-empty case.
        let color = if unavailable {
            colors.down
        } else {
            colors.muted
        };
        draw_text(
            status,
            left,
            top + STANDINGS_HEADER_HEIGHT + 48.0,
            theme.sans,
            34,
            color,
        );
        return;
    }

    let visible = standings_rows_that_fit(top, screen_h);
    if visible == 0 {
        // No vertical room for any team row: skip the column header too,
        // rather than drawing a header over an empty table.
        return;
    }

    let col_pos = left;
    let col_team = left + 72.0;
    let col_played = right - 250.0;
    let col_gd = right - 120.0;
    let col_pts = right;
    let col_baseline = top + STANDINGS_HEADER_HEIGHT + 30.0;
    let [team, played, goal_difference, points] = theme.lang.standings_columns();
    draw_text("#", col_pos, col_baseline, theme.sans, 26, colors.muted);
    draw_text(team, col_team, col_baseline, theme.sans, 26, colors.muted);
    draw_text_right(
        played,
        col_played,
        col_baseline,
        theme.sans,
        26,
        colors.muted,
    );
    draw_text_right(
        goal_difference,
        col_gd,
        col_baseline,
        theme.sans,
        26,
        colors.muted,
    );
    draw_text_right(points, col_pts, col_baseline, theme.sans, 26, colors.muted);

    let table_top = top + STANDINGS_HEADER_HEIGHT + STANDINGS_COL_HEADER_HEIGHT;
    let teams: Vec<&str> = rows.iter().map(|row| row.team.as_str()).collect();
    let lines = select_standings_lines(&teams, visible, context.followed_team);
    for (slot, line) in lines.iter().enumerate() {
        let row_y = table_top + slot as f32 * STANDINGS_ROW_HEIGHT;
        let (index, followed) = match *line {
            StandingsLine::Gap => {
                draw_text("…", col_team, row_y + 34.0, theme.sans, 34, colors.muted);
                continue;
            }
            StandingsLine::Row { index, followed } => (index, followed),
        };
        let row = &rows[index];
        if followed {
            // Unlike draw_station_card, this panel draws no background of
            // its own - it sits directly on colors.background, where
            // colors.surface (normally a card background) is too close in
            // lightness to read as a highlight. colors.rule is the
            // lighter of the two existing non-text tokens.
            fill_rounded_rect(
                left - 12.0,
                row_y + 2.0,
                right - left + 24.0,
                STANDINGS_ROW_HEIGHT - 4.0,
                10.0,
                colors.rule,
            );
            fill_rounded_rect(
                left - 12.0,
                row_y + 2.0,
                6.0,
                STANDINGS_ROW_HEIGHT - 4.0,
                3.0,
                colors.warn,
            );
        } else {
            draw_rectangle(left, row_y, right - left, 1.0, colors.rule);
        }
        let baseline = row_y + 38.0;
        let zone_color = match classify_standings_zone(row.position, rows.len()) {
            StandingsZone::Leader => colors.sun,
            StandingsZone::European => colors.text,
            StandingsZone::MidTable => colors.muted,
            StandingsZone::Relegation => colors.down,
        };
        draw_text(
            &row.position.to_string(),
            col_pos,
            baseline,
            theme.display,
            32,
            zone_color,
        );
        let team_font = if followed { theme.display } else { theme.sans };
        let team = fit_text(&row.team, col_played - 80.0 - col_team, team_font, 34);
        draw_text(&team, col_team, baseline, team_font, 34, colors.text);
        draw_text_right(
            &row.played.to_string(),
            col_played,
            baseline,
            theme.sans,
            32,
            colors.muted,
        );
        draw_text_right(
            &format!("{:+}", row.goal_difference),
            col_gd,
            baseline,
            theme.sans,
            32,
            colors.muted,
        );
        draw_text_right(
            &row.points.to_string(),
            col_pts,
            baseline,
            theme.display,
            34,
            colors.text,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::weather::{PrecipKind, WeatherReading};
    use time::Duration;
    use time::macros::datetime;

    fn reading(temp_c: f64) -> WeatherReading {
        WeatherReading {
            temp_c,
            precip_probability_pct: 45,
            precip_kind: PrecipKind::Rain,
            day_rain: None,
            humidity_pct: None,
            observed_at: datetime!(2026-06-21 10:00:00 UTC),
        }
    }

    #[test]
    fn header_time_drops_seconds() {
        let clock = LocalClock {
            year: 2026,
            month: 6,
            day: 21,
            hour: 7,
            minute: 5,
            second: 59,
        };
        assert_eq!(format_header_time(&clock), "07:05");
    }

    #[test]
    fn rain_bars_scale_with_probability_and_keep_dry_hours_visible() {
        assert_eq!(rain_bar_height(None, 40.0), 0.0);
        let dry = rain_bar_height(Some(0), 40.0);
        let mid = rain_bar_height(Some(50), 40.0);
        let wet = rain_bar_height(Some(100), 40.0);
        assert!(dry > 0.0 && dry < mid && mid < wet);
        assert_eq!(wet, 40.0);
        assert_eq!(rain_bar_height(Some(250), 40.0), 40.0);
    }

    #[test]
    fn rain_today_badge_names_the_verdict_and_percentage() {
        assert_eq!(
            format_rain_today(RainOutlook::Wet(PrecipKind::Rain, 70), Language::Swedish).as_deref(),
            Some("REGN IDAG · 70 %")
        );
        assert_eq!(
            format_rain_today(RainOutlook::Wet(PrecipKind::Snow, 90), Language::Swedish).as_deref(),
            Some("SNÖ IDAG · 90 %")
        );
        assert_eq!(
            format_rain_today(RainOutlook::Dry(20), Language::Swedish).as_deref(),
            Some("TORRT IDAG · 20 %")
        );
        assert_eq!(
            format_rain_today(RainOutlook::Wet(PrecipKind::Snow, 90), Language::English).as_deref(),
            Some("SNOW TODAY · 90%")
        );
        assert_eq!(
            format_rain_today(RainOutlook::Unknown, Language::Swedish),
            None
        );
    }

    #[test]
    fn weather_header_names_snow_when_snow_is_expected() {
        let state = |precip_kind| WeatherPanelState::Fresh {
            reading: WeatherReading {
                precip_kind,
                ..reading(-1.0)
            },
            age: Duration::minutes(1),
        };
        assert_eq!(
            format_weather_header(&state(PrecipKind::Snow), Language::Swedish).detail,
            "45 % snö inom 1 h"
        );
        assert_eq!(
            format_weather_header(&state(PrecipKind::Rain), Language::Swedish).detail,
            "45 % regn inom 1 h"
        );
    }

    #[test]
    fn weather_header_shows_humidity_only_when_the_reading_has_it() {
        let with = format_weather_header(
            &WeatherPanelState::Fresh {
                reading: WeatherReading {
                    humidity_pct: Some(82),
                    ..reading(3.0)
                },
                age: Duration::minutes(1),
            },
            Language::Swedish,
        );
        assert_eq!(with.humidity.as_deref(), Some("82 %"));
        let without = format_weather_header(
            &WeatherPanelState::Fresh {
                reading: reading(3.0),
                age: Duration::minutes(1),
            },
            Language::Swedish,
        );
        assert_eq!(without.humidity, None);
        assert_eq!(
            format_weather_header(&WeatherPanelState::Unavailable, Language::Swedish).humidity,
            None
        );
    }

    #[test]
    fn weather_header_always_identifies_reading_age() {
        let fresh = format_weather_header(
            &WeatherPanelState::Fresh {
                reading: reading(3.6),
                age: Duration::minutes(3),
            },
            Language::Swedish,
        );
        assert_eq!(fresh.temperature.as_deref(), Some("4°"));
        assert_eq!(fresh.detail, "45 % regn inom 1 h");
        assert_eq!(fresh.age.as_deref(), Some("hämtad för 3 min sedan"));
        assert!(!fresh.age_is_warning);

        let stale = format_weather_header(
            &WeatherPanelState::Stale {
                reading: reading(-0.4),
                age: Duration::minutes(34),
            },
            Language::Swedish,
        );
        assert_eq!(stale.temperature.as_deref(), Some("0°"));
        assert_eq!(stale.age.as_deref(), Some("inaktuell · 34 min"));
        assert!(stale.age_is_warning);

        let unavailable = format_weather_header(&WeatherPanelState::Unavailable, Language::Swedish);
        assert_eq!(unavailable.temperature, None);
        assert_eq!(unavailable.detail, "vädret är inte tillgängligt");
    }

    fn window() -> DaylightWindow {
        let date = jiff::civil::date(2026, 6, 21);
        DaylightWindow {
            date,
            civil_dawn: date.at(2, 0, 0, 0),
            sunrise: date.at(4, 0, 0, 0),
            sunset: date.at(20, 0, 0, 0),
            civil_dusk: date.at(22, 0, 0, 0),
            sunrise_utc: jiff::Timestamp::from_second(0).unwrap(),
            sunset_utc: jiff::Timestamp::from_second(57_600).unwrap(),
            change_since_yesterday: None,
        }
    }

    #[test]
    fn daylight_trends_use_green_red_and_neutral_in_both_palettes() {
        use crate::theme::{GLANCE_DAY, GLANCE_NIGHT, contrast_ratio};

        for colors in [&GLANCE_DAY, &GLANCE_NIGHT] {
            let gain = daylight_trend_color(DaylightTrendDirection::Longer, colors);
            let loss = daylight_trend_color(DaylightTrendDirection::Shorter, colors);
            let neutral = daylight_trend_color(DaylightTrendDirection::Unchanged, colors);
            assert!(gain.g > gain.r && gain.g > gain.b);
            assert!(loss.r > loss.g && loss.r > loss.b);
            assert_eq!(neutral, colors.muted);
            for color in [gain, loss, neutral] {
                assert!(contrast_ratio(color, colors.background) >= 4.5);
            }
        }
    }

    #[test]
    fn daylight_labels_leave_room_for_the_version() {
        let (rise, set, version_width) = daylight_labels(DESIGN_WIDTH, 340.0, 350.0, 300.0, 850.0);
        assert!(rise >= SCREEN_MARGIN_X + 16.0);
        assert!(set <= DESIGN_WIDTH - SCREEN_MARGIN_X - 16.0);
        assert!(rise + 340.0 < (DESIGN_WIDTH - version_width) / 2.0);
        assert!(set - 350.0 > (DESIGN_WIDTH + version_width) / 2.0);
        assert!(version_width >= 300.0);
    }

    #[test]
    fn daylight_bar_maps_twilight_daylight_and_now_onto_dawn_to_dusk() {
        let date = jiff::civil::date(2026, 6, 21);
        let bar = daylight_bar(&window(), date.at(12, 0, 0, 0)).unwrap();
        assert!((bar.sunrise - 0.1).abs() < 1e-6);
        assert!((bar.sunset - 0.9).abs() < 1e-6);
        assert!((bar.now.unwrap() - 0.5).abs() < 1e-6);

        let night = daylight_bar(&window(), date.at(23, 30, 0, 0)).unwrap();
        assert_eq!(night.now, None);
    }

    #[test]
    fn daylight_bar_is_none_for_an_inverted_sunrise_sunset_pairing_instead_of_lying_about_it() {
        let date = jiff::civil::date(2026, 6, 21);
        let mut inverted = window();
        inverted.sunrise = date.at(20, 0, 0, 0);
        inverted.sunset = date.at(4, 0, 0, 0);

        assert_eq!(daylight_bar(&inverted, date.at(12, 0, 0, 0)), None);
    }

    #[test]
    fn standings_rows_fill_the_space_left_on_screen() {
        let top = 1400.0;
        let expected = ((1920.0
            - STANDINGS_BOTTOM_MARGIN
            - top
            - STANDINGS_HEADER_HEIGHT
            - STANDINGS_COL_HEADER_HEIGHT)
            / STANDINGS_ROW_HEIGHT)
            .floor() as usize;
        assert_eq!(standings_rows_that_fit(top, 1920.0), expected);
        assert!(expected >= 6);
        assert_eq!(standings_rows_that_fit(1900.0, 1920.0), 0);
        assert_eq!(standings_rows_that_fit(f32::NAN, 1920.0), 0);
        assert_eq!(
            standings_rows_that_fit(-10_000.0, 1920.0),
            MAX_STANDINGS_ROWS_PER_PANEL
        );
    }

    #[test]
    fn calendar_rows_fill_the_space_left_on_screen() {
        let top = 1459.0;
        let expected = ((1920.0 - STANDINGS_BOTTOM_MARGIN - top - STANDINGS_HEADER_HEIGHT)
            / CALENDAR_ROW_HEIGHT)
            .floor() as usize;
        assert_eq!(calendar_rows_that_fit(top, 1920.0), expected);
        assert_eq!(calendar_rows_that_fit(1900.0, 1920.0), 0);
        assert_eq!(calendar_rows_that_fit(f32::NAN, 1920.0), 0);
        assert_eq!(calendar_rows_that_fit(-10_000.0, 1920.0), MAX_CALENDAR_ROWS);
    }

    #[test]
    fn viewport_is_identity_at_the_native_panel_size() {
        let viewport = Viewport::new(1200.0, 1920.0);
        assert_eq!(viewport.scale, 1.0);
        assert_eq!(viewport.column_x, 0.0);
        assert_eq!(viewport.logical_height, 1920.0);
        assert_eq!(viewport.to_logical(300.0, 400.0), (300.0, 400.0));
    }

    #[test]
    fn viewport_scales_down_proportionally_for_smaller_same_aspect_windows() {
        let viewport = Viewport::new(600.0, 960.0);
        assert_eq!(viewport.scale, 0.5);
        assert_eq!(viewport.logical_height, 1920.0);
        assert_eq!(viewport.to_logical(300.0, 480.0), (600.0, 960.0));
    }

    #[test]
    fn viewport_centers_the_column_in_wide_windows() {
        let viewport = Viewport::new(1920.0, 1080.0);
        assert!((viewport.scale - 0.5625).abs() < 1e-6);
        assert!((viewport.logical_width - 3413.3333).abs() < 1e-2);
        assert_eq!(viewport.logical_height, 1920.0);
        let (x, _) = viewport.to_logical(960.0, 0.0);
        assert!(
            (x - 600.0).abs() < 1e-3,
            "window center maps to column center"
        );
        let (left, _) = viewport.to_logical(0.0, 0.0);
        assert!(left < 0.0);
    }

    #[test]
    fn viewport_extends_the_layout_downward_in_tall_windows() {
        let viewport = Viewport::new(600.0, 1600.0);
        assert_eq!(viewport.scale, 0.5);
        assert_eq!(viewport.logical_height, 3200.0);
        assert_eq!(viewport.column_x, 0.0);
        assert!(
            standings_rows_that_fit(1400.0, viewport.logical_height)
                > standings_rows_that_fit(1400.0, DESIGN_HEIGHT)
        );
    }

    #[test]
    fn viewport_falls_back_to_the_design_size_for_invalid_windows() {
        for (w, h) in [(0.0, 0.0), (f32::NAN, 1920.0), (1200.0, -5.0)] {
            assert_eq!(Viewport::new(w, h), Viewport::new(1200.0, 1920.0));
        }
    }

    #[test]
    fn night_palette_only_outside_civil_dawn_to_dusk() {
        let w = window();
        let date = jiff::civil::date(2026, 6, 21);
        assert!(!use_night_palette(None, Some(date.at(3, 0, 0, 0))));
        assert!(!use_night_palette(Some(&w), None));
        assert!(use_night_palette(Some(&w), Some(date.at(1, 0, 0, 0))));
        assert!(!use_night_palette(Some(&w), Some(date.at(12, 0, 0, 0))));
        assert!(use_night_palette(Some(&w), Some(date.at(23, 30, 0, 0))));
    }

    #[test]
    fn wraps_details_into_lines_and_ellipsizes_what_does_not_fit() {
        let measure = |text: &str| text.chars().count() as f32;
        assert_eq!(
            wrap_words("ta med isdubbar och lina", 12.0, 3, measure),
            ["ta med", "isdubbar och", "lina"]
        );
        assert_eq!(
            wrap_words("ett två tre fyra fem sex", 8.0, 2, measure),
            ["ett två", "tre fyr…"]
        );
        let clipped = wrap_words("ett två tre fyra fem sex", 7.0, 2, measure);
        assert_eq!(clipped.len(), 2);
        assert!(clipped.iter().all(|line| measure(line) <= 7.0));
        assert!(clipped[1].ends_with('…'));
        assert!(wrap_words("allt", 10.0, 0, measure).is_empty());
        assert!(wrap_words("", 10.0, 3, measure).is_empty());
    }
}
