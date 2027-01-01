# Pi Home Dashboard — Specification

Portable spec for extraction into its own repository. Self-contained: no links back to the sl-dashboard repo.

Wall-mounted dashboard, read from across a room, answering: when should I leave, what's it like outside, how are the teams doing, and (new) should the screen go quiet because I'm busy.

## Requirements

| ID | Requirement | Example acceptance check |
|---|---|---|
| PI-01 | Keep SL departures visible during screen hours. Group by configured station and mode, filter by direction, show line, destination, departure countdown, walking time and relevant disruptions. | With Duvbo configured for a 10-minute walk, an expected departure 14 minutes away reads "Gå om 4 min". Switching the bottom panel leaves that row visible. |
| PI-02 | Show a persistent local clock and the weather at the configured location (temperature °C, next hour's precipitation probability, relative humidity when the feed provides it, an obvious rain-today / dry-today indicator for the current local day, and an hourly precipitation-probability strip for that day). | The clock advances through an hour boundary while the weather endpoint is offline. The weather panel identifies the age of its last reading. The indicator reads rain when the day's peak precipitation probability is at least 50%, shows the percentage, and is hidden rather than wrong when the data is missing or from another day. The hourly strip has one bar per local hour of today (height = probability, amber at or above the rain threshold), dims past hours, marks the current hour, and is hidden with the badge when the data is missing or from another day. Humidity is shown as a whole percent and omitted, without affecting the rest of the panel, when the feed lacks it. |
| PI-03 | Show civil dawn, sunrise, sunset, civil dusk and total daylight minutes for the local date. Show signed changes since yesterday beside the total, sunrise and sunset. | Crossing local midnight updates all four times. Use elapsed daylight from sunrise to sunset. Earlier sunrise and later sunset add daylight. Round each change independently to the nearest minute. Show gains in green, losses in red and zero in neutral text. Omit changes when yesterday is unavailable. |
| PI-04 | Show the current season's Allsvenskan standings and those of a second configurable competition: competition, season, position, team, played, goal difference, points. A competition may name a followed team, which is highlighted and kept visible (below the visible top of the table it is shown with its neighbours after a gap marker, preserving provider order). | Every table in season is reachable by tapping the bottom panel. Rows follow the provider's ranking, including tied points. Each table identifies its season during the off-season. |
| PI-05 | Support separate weekday and weekend display hours, including multiple windows per day. Switch the physical display into standby outside those windows and wake it automatically. The Pi stays online. | With a 06:00–09:00 window, the dashboard wakes at 06:00 and shows black at 09:00 unless temporarily awake. After five minutes of black the output switches off. A reboot at 09:15 restores standby. Waking triggers a departures refresh. |
| PI-06 | Deploy code, assets and validated configuration together from GitHub. Support unattended startup and recovery. | A walking-time-only change reaches the Pi through a release. A release that fails to render its first frame rolls back and is skipped on the next update check. |
| PI-07 | Show upcoming events of one Google Calendar as a panel in the same bottom area as the league tables; it is the panel shown by default. PI-09 controls idle blanking. | With the calendar's secret iCal address provisioned on the Pi, today's and the coming days' events appear soonest first with a day label and time; events that have ended disappear and one in progress is marked; recurring events show each occurrence. A Google outage keeps the last events and marks the panel stale. |
| PI-08 | Allow turning the screen off/on remotely over the LAN, as a temporary override on top of PI-05's schedule, and report current status (which of normal/scheduled-standby/manual-override is active, per-panel data freshness, uptime, deployed version). | Sending an authenticated "off" request blanks the screen immediately and starts staged standby. A tap can wake it. The override expires at the next window boundary. A status request at any time reports the active state and per-panel freshness without needing SSH. |
| PI-09 | At all hours, blank after the configured inactivity duration (default 2 min), then disable the display output after five minutes of black. | One tap at either stage wakes the default view within 1 s and refreshes departures. Each visible tap restarts the countdown and performs its usual action. |
| PI-10 | _Removed 2026-11-29_ together with the screensaver it dismissed. | n/a |
| PI-11 | Bottom panel: shows the calendar by default and changes only on a tap, which moves to the next panel; the default returns after the idle timeout (decided 2026-12-26, replaces auto-rotation). | Left alone, the calendar stays. Taps go calendar, league tables in season, ideas, then calendar again; 45 s after the last tap the calendar is back. Without a calendar, the first available panel is the default. |
| PI-12 | Departures: tap a row to expand deviations and the next three departures; collapses after the idle timeout. | Tapping a row shows detail; with no input it collapses within the timeout. Header taps only reset display inactivity. |
| PI-13 | Tap a stale panel to force a refetch, rate-limited per provider. | Tapping a stale weather panel triggers one fetch; repeated taps within the rate limit trigger none. |
| PI-14 | Show three activity ideas for the day, for the household, from a shared Google Sheet ("Idébank") as a panel in the same bottom area as the league tables and calendar. Ideas fit the season, the date and today's forecast; tapping one shows its details, and three quick taps on it swap it for another. | With the sheet shared as "Anyone with the link: Viewer", three ideas appear that are in season, inside their date window, allowed on the weekday and not done in the last 30 days; on a rainy forecast no dry-weather outdoor idea appears and at least one pick is indoor. The same date shows the same picks all day, except those swapped by a triple tap; a swapped-in idea stays for the rest of the day, also after a restart. Snow and ice ideas appear only while the sheet's conditions say so. A tap on a pick shows its details. A Google outage keeps the last ideas and marks the panel stale. |
| PI-15 | Draw every fixed text of the dashboard and its control page in one configured language: Swedish by default, English on request. Text from the feeds (stop names, SL disruptions, calendar titles, ideas) is shown as received. | Without `language` in `board.toml`, the header reads "Fre 25 dec" and the control page button "Slå på"; with `language = "en"` they read "Fri 25 Dec" and "Turn On". Any value other than `sv` or `en` is refused at startup. |

### PI-03 display decision

- The requester approved `req-daylight-func` 0.2 on 2027-01-01. The dashboard compares the previous local day's solar events in UTC, excluding clock changes.
- Verify Stockholm dates across both clock changes, mixed gains and losses, half-minute rounding, missing comparisons, Swedish and English labels, day and night colors and space for the version. Pi hardware acceptance remains open.

## Runtime

- Single fullscreen Rust application rendered with Macroquad — no Electron/Node/Python runtime on the device.
- Presentation (decided 2026-11-29, glanceable redesign):
  - Main view is flat and opaque, sized for the panel's ~224 PPI and reading at 2–3 m: per station one large "Gå om N min" hero for the next departure the rider can still catch, colored by urgency (filled amber for "Gå nu", amber text up to 5 min, neutral beyond), further line/destination groups as single rows with their following countdowns, and a station's disruption shown once per card. A warm, dimmed night palette applies between civil dusk and civil dawn.
  - There are no 3D scenes and no screensaver (removed 2026-11-29): the dashboard is the only view, and the app controls idle blanking. The bottom panel shows the calendar (`[calendar]`, PI-07) when configured; a tap switches to the league tables and today's ideas (`[ideas]`, PI-14).
- Target panel: official Raspberry Pi Touch Display 2 (10.1", 1200×1920 DSI, natively portrait) on a Raspberry Pi 5. Layout is a vertical stack: clock and weather header, departures as the large middle block, a flat daylight bar (dawn, sunrise, sunset, dusk, duration with day-over-day change, and now), one panel at the bottom for the calendar, league tables and ideas. The glance view is laid out in a fixed 1200 px column and scaled uniformly to the window (centered when the window is wider than 1200:1920, extended downward with more standings rows when taller), so the browser playground and other resolutions match the panel; taps are mapped back through the same scale.
- Fetch data outside the render loop. Keep a timestamped snapshot per provider and per station/league so one failing request only affects its panel. Distinguish a successful-empty result from an unavailable feed. Remove elapsed departures, mark stale values, show an unavailable state when no usable data exists. Compute clock, countdowns and daylight locally, never from a remote clock.
- Screen power control uses `wlr-randr --output DSI-1 --off/--on` (not `vcgencmd display_power`, which is non-functional on Pi 5 + Wayland/labwc). Any process invoking it (the systemd timer, or indirectly PI-08) must run with the correct `WAYLAND_DISPLAY`/`XDG_RUNTIME_DIR` for the active graphical session, or the call fails silently.
- Frame rate is capped at 10 FPS (5 while blanked), decided 2026-12-26: nothing on the panel moves faster than the rotation line, and every frame costs the dashboard, Xwayland and labwc a full redraw. A frame that answers a tap is presented at once, and for 0.5 s after a tap on an idea input is polled at up to 60 FPS, because Macroquad reports at most one press per frame.
- Hardware verification gate on Pi 5 + Touch Display 2: confirm Macroquad sustains 10 FPS in true fullscreen under Wayland with the flat dashboard. Known risk: GLFW/Wayland fullscreen can cap at ~30 FPS, and certain miniquad Wayland-backend configs panic on startup. Fall back to XWayland or a borderless full-resolution window if hit.

## Data sources

| Input | Source and cadence |
|---|---|
| Departures and disruptions | SL Transport API. Start with the web app's 30-second departure and 120-second disruption intervals. Fetch once per distinct site, filter locally. |
| Weather | Open-Meteo candidate. Refresh every 15 minutes. |
| Football | Two separate adapters, one per competition, since no single free provider covers both: Serie A via football-data.org (free tier, 10 req/min); Allsvenskan via Highlightly Football API (free tier, 100 req/day) — verify Highlightly's attribution/commercial-use terms before relying on it. Hourly refresh, cache the last successful table per competition and season. |
| Calendar (PI-07) | The calendar's secret iCal address (Google Calendar: Settings → Integrate calendar → "Secret address in iCal format"), held in an environment variable on the Pi; no Google account, key or OAuth. The feed holds the whole calendar; the Pi parses it (RFC 5545) and expands recurring events (RRULE, RDATE, EXDATE, moved and cancelled occurrences) for the last 12 hours and the next 14 days. Poll every 15 minutes, cache the last result; a failed poll keeps it and marks it stale after 45 minutes. |
| Ideas (PI-14) | The CSV export (`/gviz/tq?tqx=out:csv&headers=1&sheet=<tab>`) of the `Idéer` and `Förhållanden` tabs of one sheet shared as "Anyone with the link: Viewer"; no credentials. Values arrive as the sheet shows them, so the Swedish locale's `−15` and decimal comma are accepted. Poll every 30 minutes, cache the last result; a failed poll keeps it and marks it stale after 2 hours. Daytime temperature comes from the existing Open-Meteo hourly `temperature_2m` (local 10–18). |
| Daylight and clock | Configured coordinates, local system time, IANA time zone (initially Europe/Stockholm). Recompute solar events daily. |

### Reference defaults (from the original React prototype, for continuity — not binding)

```
DEPARTURE_FETCH_INTERVAL_MS = 30_000
DEVIATION_FETCH_INTERVAL_MS = 120_000
CLOCK_TICK_INTERVAL_MS = 1_000
MAJOR_IMPORTANCE_LEVEL = 5

DEFAULT_STATIONS = [
  { siteId: 9324, name: "Duvbo",      mode: "METRO", walkTime: 10, direction: "stockholm" },
  { siteId: 9325, name: "Sundbyberg", mode: "TRAIN", walkTime: 15, direction: "stockholm" },
  { siteId: 9325, name: "Sundbyberg", mode: "TRAM",  walkTime: 13, direction: "stockholm" },
]
```

## Calendar panel (PI-07)

- Config: optional `[calendar]` in `board.toml` with `ical_url_ref`, the name of the environment variable that holds the secret iCal address (set in `~/.config/pi-dashboard/env`). The address is a credential: anyone who has it can read the calendar, so it never goes in `board.toml` (a pasted address is refused), only https is used, and it is never logged. Without the section there is no calendar panel.
- The app only reads the calendar. Titles are private: they are never logged. An event whose time or rule can't be read is left out and counted in the log.
- Shown rows: events that have not ended, soonest first, with "Idag" / "Imorgon" / weekday / date, time range (or "Heldag", "till HH:MM" while in progress), in the configured time zone.
- The default bottom panel and the first in the tap order. Leagues out of season drop out of the tap order, the calendar does not.
- Failure handling: keep the last events, mark stale, show "kalendern är inte tillgänglig" only if there never was a successful poll.
- Credentials: never commit them.

## Ideas panel (PI-14)

- Config: optional `[ideas]` in `board.toml` with `spreadsheet_id` (the part of the sheet URL between `/d/` and `/edit`). `IDEAS_SHEET_ID` in `~/.config/pi-dashboard/env` (set with `install.sh --ideas-sheet`, which takes the sheet's address or id and checks sharing, tabs and the title column) replaces it on one device; an unusable value there is logged and `board.toml`'s sheet is used. With neither there is no ideas panel.
- The sheet is shared as "Anyone with the link: Viewer", so anyone who has its id can read it; it holds nothing private. The app only reads it. Columns are found by header name, so they can be reordered: Idé, Detaljer, Länk, Månader (`dec-mar`, `maj, sep`, blank = all year), Datum (`30 apr`, `29 nov - 23 dec`), Miljö (Ute/Inne/Båda), Min °C, Max °C, Regn (Torrt/Alla), Kräver (Snö/Is), Tid, Dagar (Alla/Helg/Vardag), Senast gjort (YYYY-MM-DD), Aktiv (Ja/Nej). `Förhållanden` holds two Ja/Nej rows, "Snö på marken" and "Isen är säker", because no forecast says whether there is snow on the ground or the ice is safe.
- Selection, once per local date: an idea is eligible when it is active, in season for the month, inside its date window if it has one, allowed on the weekday, its snow/ice condition is set, it was not done in the last 30 days, and (unless it is Inne) the weather fits: Torrt ideas need the day's peak precipitation probability below 50%, and the day's 10–18 temperature range must lie within its Min/Max. Unknown weather rules nothing out. Eligible ideas are ranked by an FNV-1a hash of date and title, so picks change daily, stay put within a day and only shift by one when one idea is added. At most one dated event is picked, first, shortest window first; then the rest, keeping at least one Inne/Båda pick when any is eligible.
- Shown: "Idéer idag" with each pick's title and `Tid · miljö`; a tap shows the details in place until the idle timeout. Three quick taps (at most 0.5 s apart, in one place) on an idea replace it, in its slot, with another idea that fits the day: the next in the date's hash order, preferring one not yet replaced today and then keeping an Inne/Båda pick. The other two stay. Replacements are kept in the dashboard's cache for the local date and never written to the sheet. The first tap acts at once, so the details open or close before the swap. Rows that could not be read are counted in the header ("N rader kunde inte läsas").
- Failure handling: keep the last ideas, mark stale, show "idébanken är inte tillgänglig" only if there never was a successful poll.

## Remote control and status (PI-08)

- A small HTTP server embedded in the main Rust binary (same process as the renderer — no separate service), reachable over the home LAN. Plain HTTP for v1; add TLS/VPN only if ever exposed beyond the LAN.
- Auth: a shared-secret bearer token, provisioned once in the same manually-created systemd `EnvironmentFile` as other credentials.
- `off` request: writes a temporary override until the next schedule boundary. The app blanks immediately. The app and the systemd timer share display deadlines and reconcile the physical output. `on` starts a full inactivity countdown.
- `status` request reports: which of three states is active (`normal` / `scheduled-standby` / `manual-override`; plus `touch-wake`), per-panel last-successful-fetch freshness, app uptime, and deployed version.
- Client: a small static build (e.g. React, compiled ahead of time to plain HTML/JS/CSS — no Node runtime on the Pi) served same-origin by the embedded HTTP server. One-time bearer-token prompt, stored in the browser's `localStorage`.

## GitHub Pages playground

- A browser preview of the dashboard renderer itself (not the PI-08 control client): the same rendering crate compiled to `wasm32` instead of the Pi's native ARM64 target, with the data-fetching layer swapped for browser `fetch` (live SL departures/deviations and Open-Meteo weather, both keyless and polled through the shared parsers; a failed fetch leaves the panel stale/unavailable rather than showing mock data) and static fixtures for standings, the calendar and the ideas sheet, which need credentials. No remote-control panel.
- Because standings, the calendar and the ideas always use fixtures, the playground cycles them through fresh/stale/unavailable every 4 minutes to demo those states; weather and departures only do this when live fetch is unavailable (i.e. outside a browser).
- Purpose: iterate on layout, animation and color in a browser without the physical Pi.
- Own GitHub Actions workflow, auto-deploying to GitHub Pages on every push to `main`. Independent of the Pi release pipeline (PI-06) — never touches credentials: only keyless public endpoints are fetched live, everything else stays fixture data.

## Configuration and delivery

- Version `board.toml` in the repo. It defines: station filters and walking times, coordinates, time zone, competitions (each optionally with a followed team), display windows, an optional calendar and an optional ideas sheet.
- Provision all provider credentials (SL API key if required, football-provider API keys, the calendar's secret iCal address) separately on the Pi — never in the repo. `deploy/install.sh --configure`, or one flag per setting (`--football-key`, `--highlightly-key`, `--calendar-url`, `--ideas-sheet`, `--control-token`), asks for them without showing them, checks their format and tries them against their service, and writes them to `~/.config/pi-dashboard/env` (mode 600). A value the service refuses is not saved; one that can't be tried right now is saved and reported as not verified. Other lines in the file are kept, and nothing is installed.
- Default display windows: 06:00–09:00 and 16:00–22:30 on weekdays, 08:00–23:00 on weekends.
- Evaluate display windows in local civil time, including daylight-saving transitions.

### Deployment pipeline

1. **GitHub Actions (CI)**: on PRs and `main`, validate `board.toml` and build the workspace (`cargo test`, `cargo clippy`, and `spec.yaml` verification run locally). A release is cut from the Release workflow's "Run workflow" button (entering a `vX.Y.Z` tag) or by pushing such a tag: cross-compile ARM64 release binaries (`dashboard-pi`, `reconcile_power`, `update_agent`) via `cross` targeting 64-bit Raspberry Pi OS Desktop with the tag stamped in as their version, bundle them with `board.toml`, `deploy/systemd`, `deploy/autostart` and `deploy/install.sh`, generate a `.sha256` digest, and publish to GitHub Releases. The GitHub Pages playground build is a separate workflow (see above).
2. **Pi-side graphical session**: the installed app runs under a dedicated non-root user inside the graphical session. An independent user-level systemd timer reconciles screen power state at startup, after every deployment, and once a minute thereafter. Confirm Wayland output power control actually works against the physical panel before relying on it.
3. **Pi-side update agent**: a separate `update_agent` binary, run every 5 minutes by a user systemd timer (never inside the dashboard process it replaces). The repository is private, so it authenticates with a fine-grained token limited to this repository with read-only Contents access, which `deploy/install.sh` asks for, checks and stores in `~/.config/pi-dashboard/github-token` (mode 600, owned by the user the agent runs as); a missing, exposed or expired token is reported in its log and leaves the running release in place. It polls GitHub's latest release (with ETag), downloads the bundle only from this repository's release assets, verifies its SHA-256 digest, unpacks it to `~/pi-dashboard/releases/<tag>/`, atomically switches the `current` symlink the units start from, restarts the dashboard and waits up to 90 s for the dashboard to write its version to `health.txt` after presenting its first frame. On failure it switches back to the last known-good release, restarts it and never retries that version. A verified release is activated at once, also while the screen is scheduled off; the dashboard then reports healthy when it reaches its render loop, since a switched-off output may never present a frame. Its state is persisted in `update-state.json`, so an interrupted activation resumes its health check. It follows "latest" exactly, including an older release, so deleting a bad release on GitHub rolls the Pi back; drafts and pre-releases are never installed. The SHA-256 digest guards against corrupted downloads, not against a compromised GitHub account (anyone who can publish a release can publish a matching digest); offline signing was considered and left out. `deploy/install.sh` does the first install and refreshes the units on re-run.
4. **Offline resilience**: a cold boot without network access must still show local information (clock, previously cached data where valid) and clearly mark unavailable feeds. When connectivity returns, each panel recovers independently — no full-app restart required.
5. **Version display**: the running version (release tag, or `<crate version>-dev` for a local build) is shown small in the daylight strip and reported by `/status`; after a rollback the strip names the failed and the kept version.

## Resolved decisions

1. Football: two competitions are Allsvenskan and Serie A, via two separate free-tier adapters (football-data.org for Serie A, Highlightly for Allsvenskan) rather than one paid provider. Verify Highlightly's attribution/commercial-use terms before relying on it in production.
2. Target hardware: Raspberry Pi 5 Starter Kit + official Touch Display 2 (10.1", portrait, 1200×1920 DSI). Layout redesigned as a vertical stack for this aspect ratio (see Runtime).
3. Display windows, coordinates and stale-data thresholds: the spec's example values (06:00–09:00 + 16:00–22:30 weekdays, 08:00–23:00 weekends; Duvbo/Stockholm coordinates; departures 2 min / weather 20 min / football 2 h staleness) are the real v1 defaults, not placeholders.

## Touch input (PI-09 to PI-13)

- Touch is a view-state and bounded-override layer only. It never edits configuration, credentials or permanent power state.
- A pure `InputEvent -> TouchState` reducer lives in `dashboard-core` (testable, wasm-compatible). `dashboard-pi` only translates raw touch events.
- View selection and row expansion reset after the panel idle timeout (default 45 s). Touch targets are at least 48 px. A visible clock or weather tap resets display inactivity only.
- Config: `[touch]` in `board.toml` with `enabled`, `wake_seconds`, `idle_timeout_seconds`.
- Standby takes priority over touch except for the bounded wake window.
- Hardware gate: confirm touch events reach Macroquad under Wayland, including while the panel is blanked via `wlr-randr`. Risk recorded as `risk-touch-wayland-blanked-input`.
- Status reports add a touch-wake state.

## Staged display standby v0.2

With touch enabled, inactivity applies around the clock. After two minutes without a tap, show black. Five minutes later, switch off the display. A tap wakes it at either stage. A possible future sensor is outside this scope.

The requester approved v0.2 and the following checks before implementation. This replaces the immediate backlight cutoff, OS-managed idle blanking and fixed wake window in PI-05, PI-07, PI-08 and PI-09.

| Scope | Behavior and verification |
|---|---|
| Schedule-only fallback | Omit `[touch]` or set `enabled = false`. Verify the app and timer follow the schedule and manual override directly, with no inactivity blanking or delayed cutoff. |
| Inactivity | An awake startup, scheduled window start or remote On displays the dashboard and starts the inactivity countdown. Every tap while visible restarts it and keeps its normal action. Test each trigger, including a header tap. The 45-second panel reset alone keeps the dashboard visible. With the default `[touch].wake_seconds`, verify the dashboard at 119 seconds and black with the output enabled at 120 seconds. Test a custom duration too. |
| Schedule and remote control | A scheduled start resets the full countdown even if the screen woke ten seconds earlier. Scheduled standby blanks promptly unless a temporary touch wake is still active, in which case it runs to expiry. A new remote Off immediately ends any wake and blanks the dashboard. A subsequent tap still wakes it. Test each transition while visible, black and powered off. Repeated standby or Off preserves an ongoing blank or powered-off state. |
| Display power | After five continuous minutes of black, disable only the display output. Keep the Pi online. Test output enabled at 299 seconds and off at 300 seconds. Inject failed off and wake commands. Verify the app logs failures and retries on its next reconciliation without waiting for the minute timer. |
| Touch and recovery | A tap during either stage wakes the dashboard within one second and refreshes departures. Verify the tap returns to the default view without activating controls, cancels pending cutoff and starts the inactivity countdown even during standby. Test a second tap extends visibility, followed by a fresh five-minute blank on expiry. |
| Integration | Test the app and minute timer against shared deadlines. Repeated ticks and service restarts preserve them. Standby startup with a missing deadline starts a fresh five-minute blank. With only the timer running, verify cutoff on the first successful tick at or after the deadline (normally up to 65 seconds late). Test a tap concurrent with expiry wins and a stale timer cannot switch off a restored display. |
| Hardware gate | On Pi 5 with Touch Display 2, verify black frames, physical output off after five minutes, and a single tap restoring the dashboard within one second in both stages under Wayland with the timer active. Record results before release. |

Implementation acceptance and touch delivery with the output disabled remain pending.

## Open decisions

1. Animation budget: gated on hardware testing. Before any further feature work, confirm on the real device that (a) Macroquad renders acceptably in true fullscreen under Wayland (watch for the known ~30 FPS GLFW/Wayland cap and miniquad Wayland-backend panics — fall back to XWayland or a borderless full-resolution window if hit), and (b) `wlr-randr --output DSI-1 --off/--on` actually toggles the panel from a systemd-timer context with the correct `WAYLAND_DISPLAY`/`XDG_RUNTIME_DIR`. Record frame times once hardware is in hand.

## Non-goals

- No remote/cloud rendering — the Pi renders locally.
- No dashboard editing UI on-device; configuration changes go through the repo and a release.
- No support for runtimes other than the compiled Rust binary (explicitly rules out Electron, a browser kiosk, or a Python/Node service).
