# Implementation Plan

Reference: `pi-dashboard-spec.md`. Requirements PI-01..13, Runtime, Resolved decisions.

## Current status
- Phases 1–7 software implementation (`dashboard-core`, `dashboard-pi`, `reconcile_power`, `dashboard-web`, systemd units, CI/Pages workflows) is complete and verified locally.
- Default Macroquad presentation: a flat, glanceable main view (`dashboard-core/src/flat.rs`). The screensaver and all 3D scenes were removed 2026-11-29; staged standby v0.2 adds application-managed blanking after two minutes of inactivity and display cutoff five minutes later (PI-05, PI-09). The Google Calendar client was kept and now feeds a read-only calendar panel (PI-07) in the bottom area, shown by default.
- Local preview runner: `uv run scripts/preview.py` (defaults to native release; `--mode web` for the WebGL playground).
- Phase 0 hardware checks (Macroquad Wayland frame rate, `wlr-randr` from systemd user timer, blanked-panel touch input, on-device first-frame update health check) remain pending Pi 5 + Touch Display 2 hardware verification.

## Non-goals (carried from spec)
- No Electron/Node/Python runtime on the Pi.
- No on-device config editing UI.
- No cloud rendering.

## Phase 0 — Hardware gate (blocking, do first, on real device)
Depends on: hardware delivery (tomorrow).

1. Flash Raspberry Pi OS Desktop (64-bit) on the Pi 5, attach Touch Display 2 in portrait.
2. Minimal `macroquad` "hello fullscreen" binary: solid background + moving shape + FPS counter text.
   - Exit criteria: sustained frame time acceptable for a clock/countdown UI (target 10 FPS, the app's own cap since 2026-12-26; if it can't be held or startup panics — try XWayland (`WAYLAND_DISPLAY` unset, run under Xwayland) or a borderless window sized to 1200×1920 instead of true fullscreen; record which works).
3. Confirm `wlr-randr --output DSI-1 --off` / `--on` actually blanks/restores the panel when run with `WAYLAND_DISPLAY`/`XDG_RUNTIME_DIR` set to the graphical session's values, invoked from a plain shell *and* from a systemd user service (not just an interactive terminal).
   - Exit criteria: documented exact env vars + invocation that works from systemd; note in spec if different from the `DSI-1` assumption (confirm actual output name via `wlr-randr` with no args).
4. If either check fails, stop and replan the Runtime section before Phase 1 — do not build further on an unconfirmed rendering/power stack.

Validation: manual observation on device; record FPS and the working invocation in a short note (append to spec's Runtime section if it changes).

## Phase 1 — Rust workspace skeleton
Depends on: Phase 0 passing (or at least the working macroquad invocation known).

1. `cargo new` workspace with crates:
   - `dashboard-core` (rendering, panel layout, state machine for normal/standby/override) — compiles to both native (ARM64 target for Pi) and `wasm32-unknown-unknown` (for the GitHub Pages playground).
   - `dashboard-pi` (binary): native entry point, wires real data providers, embedded HTTP server (PI-08), systemd-timer-facing override file.
   - `dashboard-web` (binary/wasm target): entry point using fixture data instead of real providers, no HTTP server, no control panel.
2. `board.toml` schema + parser: stations, walk times, coordinates, time zone, competitions, display windows. Validate on load; reject on startup with a clear error (PI-06 CI will also validate it).
3. Unit tests for `board.toml` parsing (valid + invalid fixtures) — TDD: write failing parser tests first.

Exit criteria: `cargo build` succeeds for both targets; `cargo test` green; `cargo clippy` clean.

## Phase 2 — Core panels (data layer + rendering), one PI requirement at a time
Each sub-step: write the provider/fetch logic with tests against recorded fixture responses first (TDD), then wire rendering.

1. **PI-02** Clock + weather header (simplest, no external auth, low risk) — Open-Meteo client, 15-min refresh, staleness marking.
2. **PI-03** Daylight strip — solar calculation for configured coordinates/date, recompute daily, correct across local-midnight and DST.
3. **PI-01** Departures — SL Transport API client, per-site fetch/filter, walking-time countdown, disruption overlay (120s poll), elapsed-departure removal, stale/unavailable states.
4. **PI-04** Football — two adapters (football-data.org for Serie A, Highlightly for Allsvenskan) behind one trait/interface so panel rendering doesn't care which provider backs a competition; hourly refresh, last-good-table cache per competition/season.

Exit criteria per step: unit tests pass against fixture data; manual render check via `uv run scripts/preview.py` (native release by default; `--mode web` for the WebGL playground) confirms the panel reads correctly in the portrait vertical-stack layout.

## Phase 3 — Schedule, standby, and the state machine
Depends on: Phase 2 (panels exist to show/hide), Phase 0 (`wlr-randr` invocation confirmed).

1. **PI-05** Display-window evaluation in local civil time (weekday/weekend, multiple windows), DST-correct.
2. The dashboard and systemd user timer reconcile shared standby deadlines under a file lock. The timer checks once a minute, at startup and after deploy. Waking triggers an immediate departures refresh.
3. State machine for `normal` / `scheduled-standby` / `manual-override`.

Exit criteria: on the Pi, verify a window start wakes the dashboard and refreshes departures. Verify two minutes of inactivity blanks it during the window, and window end blanks it promptly unless temporarily awake. The output switches off after five continuous minutes of black. Tap once at each stage to restore the default view within one second. Verify the schedule after reboot and deadlines across service restarts.

## Phase 4 — Calendar panel (PI-07)
Depends on: Phase 3.

1. Calendar client for the calendar's secret iCal address (provisioned in the Pi's environment file, outside the repo); RFC 5545 parsing and recurrence expansion on the Pi.
2. Poll loop (~15 min), cache last-known events (persisted with the dashboard cache); on API failure keep the events and mark the panel stale.
3. Calendar panel in the bottom area, shown by default: upcoming events with day label and time.

Exit criteria: events of a test calendar appear in the panel and in `status`; resetting the secret address leaves the last events visible and marked stale.

## Phase 4b — Ideas panel (PI-14)
Depends on: Phase 4 (bottom panel).

1. Read the link-shared sheet's `Idéer` and `Förhållanden` tabs through its CSV export, without credentials.
2. Parse the Idébank tabs by header name, pick three ideas per local date from season, date window, weekday, snow/ice conditions, last-done and the day's rain peak and 10–18 temperature range; cache the last sheet.
3. Ideas panel in the bottom area; tapping a pick shows its details.

Exit criteria: with the sheet shared as "Anyone with the link: Viewer", the panel shows three ideas that match the day's forecast and the same three all day; turning link sharing off leaves them visible and marked stale; `status` reports `ideas=`.

## Phase 5 — Remote control & status (PI-08)
Depends on: Phase 3 (state machine + override file already exist), Phase 1 (HTTP server scaffolding can start earlier in parallel if useful, but wiring to real state needs Phase 3).

1. Embedded HTTP server (`axum`) in `dashboard-pi`, bearer-token auth middleware reading the token from the systemd `EnvironmentFile`.
2. `POST /control` (`{"action":"on"|"off"|"clear"}`) → atomically writes/clears override-state file; `GET /status` → reads live app state (normal, scheduled-standby, manual-override, touch-wake; per-panel freshness, uptime, version).
3. Static client: embedded HTML/JS/CSS (`dashboard-pi/web/control.html`, compiled in via `include_str!`) served same-origin at `/`. One-time token prompt → `localStorage`.

Exit criteria: from a phone/laptop on the same LAN, hitting `POST /control` with `{"action":"off"}` blanks the screen and ends any active wake. Verify a tap wakes it during the override, the countdown resumes and the override expires at the next schedule boundary; `GET /status` reflects reality; wrong/missing token is rejected.

## Phase 6 — Deployment pipeline (PI-06) & touch input (PI-09..13)
Depends on: Phase 1 skeleton existing (per the "hold off on CI until skeleton exists" decision).

1. GitHub Actions: validate `board.toml` and compile the workspace on PRs; the Release workflow (Run workflow with a `vX.Y.Z` tag, or a pushed tag) cross-compiles ARM64 (`cross`) with the tag stamped in as the version, bundles `dashboard-pi`, `reconcile_power`, `update_agent`, `board.toml`, `deploy/systemd`, `deploy/autostart` and `deploy/install.sh`, generates a `.sha256` digest, and publishes to GitHub Releases. `cargo test`, `cargo clippy`, and `spec.yaml` verification run locally.
2. Pi-side update agent (`update_agent` binary on a 5-minute user timer, outside the dashboard process): polls the latest release with a stored read-only token (private repository), verifies digest, unpacks to `releases/<tag>`, atomic `current` symlink swap, restart and health check (dashboard writes its version to `health.txt` after its first frame), activates at once also during standby (healthy on reaching the render loop, as no frame may be presented), rollback to last-known-good on health-check failure, state persisted in `update-state.json`. First install with `deploy/install.sh`. Running version shown in the daylight strip and `/status`.
3. Offline resilience: cold boot with no network still shows clock + last valid cached data per panel, marks unavailable feeds; panels recover independently when connectivity returns (no full restart).
4. Touch input (PI-09..13): pure reducer in `dashboard-core::touch` with 48 px hit targets in `dashboard-core::render`; wake from standby/override-off, standings advance/pause, departure row expansion, rate-limited stale panel refetch, and idle reversion.

Exit criteria: a trivial change (e.g. a walk-time tweak in `board.toml`) reaches the Pi through a real release and applies without a full redeploy of unrelated panels; a deliberately broken build is skipped/rolled back automatically.

## Phase 7 — GitHub Pages playground
Depends on: Phase 1 (`dashboard-web` target exists), can run in parallel with Phases 2-6 once Phase 1 is done.

1. Fixture data sets for each panel (departures, weather, daylight, football) covering normal/stale/unavailable states.
2. Own GitHub Actions workflow: build `dashboard-web` to `wasm32`, deploy to GitHub Pages on push to `main`.

Exit criteria: pushing to `main` updates the live Pages URL within the workflow's run time; the playground never requires or references real credentials.

## Open item carried forward
- Verify Highlightly Football API's attribution/commercial-use terms before Phase 2's Allsvenskan adapter goes live (flagged, not yet independently confirmed).
