//! Every fixed text the dashboard draws, in Swedish (the default) and
//! English. Layout code keeps numbers and states; turning them into words
//! happens here, so a new text is added in both languages at once.
//!
//! Text from the feeds (stop names, SL disruptions, calendar titles, ideas)
//! is shown as received and is not translated.
use crate::board_config::TransitMode;
use crate::ideas::Setting;
use crate::weather::PrecipKind;
use jiff::civil::Weekday;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    Swedish,
    English,
}

impl Language {
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "sv" => Some(Self::Swedish),
            "en" => Some(Self::English),
            _ => None,
        }
    }

    /// The `board.toml` value, also valid as an HTML `lang` attribute.
    pub fn code(self) -> &'static str {
        self.pick("sv", "en")
    }

    fn pick<T>(self, swedish: T, english: T) -> T {
        match self {
            Self::Swedish => swedish,
            Self::English => english,
        }
    }

    /// `45 %` in Swedish, `45%` in English.
    pub fn percent(self, value: u8) -> String {
        format!("{value}{}", self.pick(" %", "%"))
    }

    pub fn weekday(self, weekday: Weekday) -> &'static str {
        match weekday {
            Weekday::Monday => self.pick("Måndag", "Monday"),
            Weekday::Tuesday => self.pick("Tisdag", "Tuesday"),
            Weekday::Wednesday => self.pick("Onsdag", "Wednesday"),
            Weekday::Thursday => self.pick("Torsdag", "Thursday"),
            Weekday::Friday => self.pick("Fredag", "Friday"),
            Weekday::Saturday => self.pick("Lördag", "Saturday"),
            Weekday::Sunday => self.pick("Söndag", "Sunday"),
        }
    }

    pub fn weekday_short(self, weekday: Weekday) -> String {
        self.weekday(weekday).chars().take(3).collect()
    }

    pub fn month_short(self, month: i8) -> &'static str {
        const SWEDISH: [&str; 12] = [
            "jan", "feb", "mar", "apr", "maj", "jun", "jul", "aug", "sep", "okt", "nov", "dec",
        ];
        const ENGLISH: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        self.pick(SWEDISH, ENGLISH)[(month.clamp(1, 12) - 1) as usize]
    }

    pub fn updated_ago(self, minutes: i64) -> String {
        self.pick(
            format!("uppdaterad för {minutes} min sedan"),
            format!("updated {minutes} min ago"),
        )
    }

    // Weather header

    fn precipitation(self, kind: PrecipKind) -> &'static str {
        match kind {
            PrecipKind::Rain => self.pick("regn", "rain"),
            PrecipKind::Snow => self.pick("snö", "snow"),
        }
    }

    pub fn precipitation_next_hour(self, pct: u8, kind: PrecipKind) -> String {
        format!(
            "{} {} {}",
            self.percent(pct),
            self.precipitation(kind),
            self.pick("inom 1 h", "next hour")
        )
    }

    pub fn wet_today(self, pct: u8, kind: PrecipKind) -> String {
        // `to_uppercase`, not the ASCII variant, which leaves "ö" lowercase.
        self.today_badge(&self.precipitation(kind).to_uppercase(), pct)
    }

    pub fn dry_today(self, pct: u8) -> String {
        self.today_badge(self.pick("TORRT", "DRY"), pct)
    }

    fn today_badge(self, verdict: &str, pct: u8) -> String {
        format!(
            "{verdict} {} · {}",
            self.pick("IDAG", "TODAY"),
            self.percent(pct)
        )
    }

    /// Shorter than `updated_ago` in Swedish: the header line shares its row
    /// with the hourly rain strip, which is dropped when it gets too narrow.
    pub fn reading_age(self, minutes: i64) -> String {
        self.pick(
            format!("hämtad för {minutes} min sedan"),
            format!("updated {minutes} min ago"),
        )
    }

    pub fn stale_reading(self, minutes: i64) -> String {
        self.pick(
            format!("inaktuell · {minutes} min"),
            format!("stale · {minutes} min old"),
        )
    }

    pub fn weather_unavailable(self) -> &'static str {
        self.pick("vädret är inte tillgängligt", "weather unavailable")
    }

    pub fn humidity(self) -> &'static str {
        self.pick("luftfuktighet", "humidity")
    }

    // Departures

    pub fn transit_mode(self, mode: TransitMode) -> &'static str {
        match mode {
            TransitMode::Metro => self.pick("TUNNELBANA", "METRO"),
            TransitMode::Train => self.pick("PENDEL", "TRAIN"),
            TransitMode::Tram => self.pick("TVÄRBANA", "TRAM"),
            TransitMode::Bus => self.pick("BUSS", "BUS"),
            TransitMode::Ferry => self.pick("FÄRJA", "FERRY"),
            TransitMode::Ship => self.pick("BÅT", "SHIP"),
        }
    }

    pub fn walk_time(self, minutes: u32) -> String {
        self.pick(
            format!("{minutes} min promenad"),
            format!("{minutes} min walk"),
        )
    }

    /// Drawn before the minute count: `Gå om` `4` `min`.
    pub fn leave_in(self) -> &'static str {
        self.pick("Gå om", "Go in")
    }

    pub fn leave_now(self) -> &'static str {
        self.pick("Gå nu", "Go now")
    }

    pub fn too_late(self) -> &'static str {
        self.pick("För sent", "Too late")
    }

    pub fn then_in(self, countdowns: &str) -> String {
        format!("{} {countdowns} min", self.pick("sedan", "then"))
    }

    pub fn upcoming(self, countdowns: &str) -> String {
        format!("{}: {countdowns}", self.pick("Nästa", "Next"))
    }

    pub fn no_departures(self) -> &'static str {
        self.pick("inga avgångar", "no departures")
    }

    pub fn departures_unavailable(self) -> &'static str {
        self.pick("avgångarna är inte tillgängliga", "departures unavailable")
    }

    // Daylight bar

    pub fn dawn(self) -> &'static str {
        self.pick("Gryning", "Dawn")
    }

    pub fn sunrise(self) -> &'static str {
        self.pick("Soluppgång", "Sunrise")
    }

    pub fn sunset(self) -> &'static str {
        self.pick("Solnedgång", "Sunset")
    }

    pub fn dusk(self) -> &'static str {
        self.pick("Skymning", "Dusk")
    }

    pub fn daylight_duration(self, hours: i32, minutes: i64) -> String {
        self.pick(
            format!("{hours} h {minutes:02} min dagsljus"),
            format!("{hours}h {minutes:02}m daylight"),
        )
    }

    pub fn daylight_unavailable(self) -> &'static str {
        self.pick(
            "dagsljusets längd är inte tillgänglig",
            "daylight duration unavailable",
        )
    }

    /// Length of the day-over-day change, e.g. `2 min 13 s`.
    pub fn minutes_seconds(self, seconds: u64) -> String {
        let (minutes, rest) = (seconds / 60, seconds % 60);
        match (self, minutes) {
            (Self::Swedish, 0) => format!("{rest} s"),
            (Self::Swedish, _) => format!("{minutes} min {rest:02} s"),
            (Self::English, 0) => format!("{rest}s"),
            (Self::English, _) => format!("{minutes}m {rest:02}s"),
        }
    }

    // Rotating panel

    pub fn paused(self) -> &'static str {
        self.pick("pausad", "paused")
    }

    /// Column headers: team, played, goal difference, points.
    pub fn standings_columns(self) -> [&'static str; 4] {
        self.pick(["Lag", "S", "+/-", "P"], ["Team", "P", "GD", "Pts"])
    }

    pub fn no_standings(self) -> &'static str {
        self.pick("ingen tabell", "no standings")
    }

    pub fn standings_unavailable(self) -> &'static str {
        self.pick("tabellen är inte tillgänglig", "standings unavailable")
    }

    pub fn calendar(self) -> &'static str {
        self.pick("Kalender", "Calendar")
    }

    pub fn calendar_empty(self) -> &'static str {
        self.pick("inget på kalendern", "nothing on the calendar")
    }

    pub fn calendar_unavailable(self) -> &'static str {
        self.pick("kalendern är inte tillgänglig", "calendar unavailable")
    }

    pub fn untitled(self) -> &'static str {
        self.pick("(utan titel)", "(untitled)")
    }

    pub fn today(self) -> &'static str {
        self.pick("Idag", "Today")
    }

    pub fn tomorrow(self) -> &'static str {
        self.pick("Imorgon", "Tomorrow")
    }

    pub fn all_day(self) -> &'static str {
        self.pick("Heldag", "All day")
    }

    pub fn until(self, time: &str) -> String {
        format!("{} {time}", self.pick("till", "until"))
    }

    pub fn ideas_today(self) -> &'static str {
        self.pick("Idéer idag", "Ideas for today")
    }

    pub fn ideas_empty(self) -> &'static str {
        self.pick("inga idéer passar idag", "no ideas fit today")
    }

    pub fn ideas_unavailable(self) -> &'static str {
        self.pick("idébanken är inte tillgänglig", "ideas unavailable")
    }

    pub fn idea_without_details(self) -> &'static str {
        self.pick("inga detaljer i idébanken", "no details in the ideas sheet")
    }

    pub fn unreadable_rows(self, count: usize) -> String {
        self.pick(
            format!("{count} rader kunde inte läsas"),
            format!("{count} rows could not be read"),
        )
    }

    pub fn setting(self, setting: Setting) -> &'static str {
        match setting {
            Setting::Outdoor => self.pick("ute", "outdoors"),
            Setting::Indoor => self.pick("inne", "indoors"),
            Setting::Either => self.pick("inne eller ute", "indoors or outdoors"),
        }
    }

    // Software update

    pub fn update_rolled_back(self, failed: &str, kept: &str) -> String {
        self.pick(
            format!("{failed} misslyckades, behöll {kept}"),
            format!("{failed} failed, kept {kept}"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn swedish_is_the_default_and_codes_round_trip() {
        assert_eq!(Language::default(), Language::Swedish);
        for language in [Language::Swedish, Language::English] {
            assert_eq!(Language::parse(language.code()), Some(language));
        }
        assert_eq!(Language::parse("de"), None);
    }

    #[test]
    fn transit_modes_are_uppercase_in_both_languages() {
        use TransitMode::*;
        let modes = [Metro, Train, Tram, Bus, Ferry, Ship];
        assert_eq!(
            modes.map(|mode| Language::Swedish.transit_mode(mode)),
            ["TUNNELBANA", "PENDEL", "TVÄRBANA", "BUSS", "FÄRJA", "BÅT"]
        );
        assert_eq!(
            modes.map(|mode| Language::English.transit_mode(mode)),
            ["METRO", "TRAIN", "TRAM", "BUS", "FERRY", "SHIP"]
        );
    }
}
