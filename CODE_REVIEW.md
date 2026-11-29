# Code Review — `pi-dashboard` (`f5c097d`)

## 1. Metadata & Validation

- **Commit:** `f5c097d` (`Playground: live SL departures and Open-Meteo weather (#26)`)
- **Date:** `2026-11-29`
- **Scope:** PR #26 delta (`597dc7e..f5c097d`) and full repository (`dashboard-core`, `dashboard-pi`, `dashboard-web`, `deploy`, `scripts`, `.github`, `spec.yaml`, `board.toml`); vendored `system-spec/` reference files excluded
- **Critical findings:** None
- **Local validation on `f5c097d` (all passed):**
  - `cargo test --workspace --all-targets` — pass (79 `dashboard-core` unit + integration suites, 44 `dashboard-pi` lib + 6 bin + 8 `reconcile_power`, 13 `dashboard-web`)
  - `cargo clippy --workspace --all-targets -- -D warnings` — pass
  - `cargo check --target wasm32-unknown-unknown -p dashboard-web` — pass
  - `cargo run -p dashboard-core --bin validate_board_config -- board.toml` — pass (`board.toml is valid`)
  - `uv run python -m unittest discover -s scripts -p "test_*.py"` — pass (28 tests)
  - `uv run --directory system-spec/reference-implementation python metamodel.py ../../spec.yaml --stage verification` — pass (`VALID`)

## 2. PR #26 Delta Findings (`597dc7e..f5c097d`)

### High

1. **No request timeout or abort in WASM live fetch** (`dashboard-web/web/live_fetch.js:13-25`, `dashboard-web/src/live.rs:110-125`): `Poller` allows one `in_flight` request per `Kind` and never restarts while `status === 0`; a stalled HTTP connection permanently wedges that feed.
   - **Fix:** Attach `AbortController` + timeout (~10 s) with `credentials: "omit"`, setting `status = -1` on abort.
2. **Stale live-panel touch-refetch silently no-ops in WASM** (`dashboard-web/src/main.rs:366-368`, `dashboard-web/src/main.rs:634-644`, `dashboard-web/src/live.rs:76-128`): Tapping stale weather or departures consumes the 30 s `TouchState` rate limit, then `apply_panel_refetch` returns `false` when `live::AVAILABLE`.
   - **Fix:** Add `Poller::request_refetch(&mut self, kind)` and trigger live refetch from `TouchEffect::RequestPanelRefetch`.
3. **`spec.yaml` drift** (`spec.yaml:77-83`, `spec.yaml:155-164`, `spec.yaml:266`): `pages-playground` omits `dashboard-web/src/live.rs` from `source_paths`/`test_paths` and still describes `"Static fixture-driven demo build"` in `formal_assessment`; `preview-playground` omits live-fetch failure modes; `req-playground-deploy` has zero `evidence:` entries.
   - **Fix:** Update `spec.yaml` per `system-spec/FEATURE.md`.

### Medium

4. **Unbounded response buffering** (`dashboard-web/web/live_fetch.js:16-19`, `dashboard-web/web/live_fetch.js:35-38`, `dashboard-web/src/live.rs:33-37`): `response.arrayBuffer()` and `vec![0u8; len]` have no byte cap (OOM / WASM trap; `u32` truncation above 4 GiB).
   - **Fix:** Cap response size in JS (reader/`Content-Length`) and Rust before allocation, still freeing the JS entry on rejection.
5. **Silent parse and UTF-8 failures on WASM** (`dashboard-web/src/main.rs:533-552`, `dashboard-web/src/live.rs:37`): `eprintln!` is a no-op on `wasm32-unknown-unknown`, and UTF-8 decode errors collapse into `Err(())`.
   - **Fix:** Log with `macroquad::logging::warn!` and distinguish UTF-8 errors.
6. **No retry backoff on transient failure** (`dashboard-web/src/live.rs:117-124`, `dashboard-web/src/main.rs:50-51`): Failed initial Weather/Deviations polls wait the full 10 min / 5 min interval; slow failures exceeding `interval` retry immediately with zero backoff.
   - **Fix:** Apply bounded backoff measured from completion time.
7. **`Fetch` lifecycle hazards** (`dashboard-web/src/live.rs:4`, `dashboard-web/src/live.rs:29-44`, `dashboard-web/web/live_fetch.js:5`, `dashboard-web/web/live_fetch.js:12`, `dashboard-web/web/live_fetch.js:41-48`): `Fetch` has no `Drop` cleanup (dropping mid-flight leaks the JS `Map` entry and buffer) and `poll(&Fetch)` allows double-poll after release.
   - **Fix:** Add `Drop` cancel/release import, track completion or take `&mut Fetch`, and narrow visibility.
8. **Incomplete `live.rs` tests** (`dashboard-web/src/live.rs:144`, `dashboard-web/src/live.rs:148-155`, `dashboard-web/src/main.rs:974-1092`): `poller_without_wasm_bridge_reports_failure_then_retries_after_interval` never advances past `t0 + 1s`; `urls_target_the_keyless_public_endpoints` does not assert Open-Meteo query params (`timezone=UTC`, `current`, `hourly`, `forecast_hours`); no tests cover pending/success/retry or `live::AVAILABLE == true`.

### Low

9. **Missing `pd_live_fetch_crate_version` WASM export** (`dashboard-web/web/live_fetch.js:58-59`, `dashboard-web/web/mq_js_bundle.js:3`): Logs misleading unused-plugin warning on every page load.
   - **Fix:** Export `pd_live_fetch_crate_version() -> u32 { 1 }`.
10. **Signed `i32` FFI parameters** (`dashboard-web/web/live_fetch.js:8-48`): Coerce `ptr`/`len`/`cap`/`id` with `>>> 0` and pass `credentials: "omit"` explicitly.
11. **Backward clock jump stalls `Poller::tick`** (`dashboard-web/src/live.rs:118-120`, `dashboard-web/src/main.rs:457-458`): `now - started` uses wall clock `Date.now()`.
    - **Fix:** Use monotonic time or reset when `now < started`.
12. **`DemoPhase` cycles fixture Standings/Calendar in live WASM mode** (`dashboard-web/src/main.rs:465-509`, `pi-dashboard-spec.md:80`): Forces Standings/Calendar to `Stale`/`Unavailable` every 4 min, undocumented in `pi-dashboard-spec.md:80`.

## 3. Full Repository Findings

### High

1. **Unimplemented runtime update activation, health check, swap, and rollback** (`dashboard-pi/src/main.rs:284-336`, `dashboard-pi/src/main.rs:392-414`, `deploy/systemd/pi-dashboard.service:14`; `req-deploy-func`, `req-update-*`): Stages tarball and writes `staged-version.txt`, but nothing extracts, swaps, health-checks first frame, or rolls back, and `UpdateAgentState` is in-memory only.
2. **`pi-dashboard-power.timer` stops permanently on boot failure & dual `wlr-randr` reconcilers** (`deploy/systemd/pi-dashboard-power.timer:5-8`, `dashboard-pi/src/bin/reconcile_power.rs:31-52`, `dashboard-pi/src/main.rs:701-747`; `req-schedule-func`, `req-resilience-backlight`): `OnUnitActiveSec=1min` never arms if `OnBootSec=30s` fails before Wayland is ready; both timer and app thread invoke `wlr-randr`.
   - **Fix:** Use `OnCalendar=minutely` (or `OnUnitInactiveSec=1min`) and a single `wlr-randr` owner.
3. **Stale Calendar panel touch-to-refetch unwired across core, Pi, and web** (`dashboard-core/src/render.rs:866-877`, `dashboard-pi/src/main.rs:1103-1179`, `dashboard-web/src/main.rs:359-382`, `dashboard-web/src/main.rs:614`, `dashboard-web/src/main.rs:679`; `req-touch-panel-func`): Both apps pass `standings_state` staleness for `"calendar"`, `render.rs` emits `"standings:calendar"`, calendar poll thread has no `WakeSignal`, and neither binary handles calendar refetch.
4. **`POST /control` backlight lag, `touch-wake` conflict, and `override_cache` race** (`dashboard-pi/src/remote_control.rs:138-154`, `dashboard-pi/src/remote_control.rs:223-299`, `dashboard-pi/src/remote_control.rs:325-341`, `dashboard-pi/src/main.rs:130-138`): Lacks `power_wake: WakeSignal` (lags up to 60 s), `Off` does not clear `TouchMode::Wake`, and concurrent file writes run outside a mutex before updating `override_cache`.
5. **`atomic_fs::write_bytes_atomic` durability, temp-file leak, and permissions** (`dashboard-pi/src/atomic_fs.rs:15-29`, `dashboard-pi/src/cache.rs:20-23`, `spec.yaml:196-201`): Missing `sync_all()` + parent dir `fsync`; `std::fs::write` errors leak `.tmp`; `dashboard-cache.json` (with confidential calendar data) uses default umask (`0644`) instead of `0600`.
6. **Calendar DST fall-back & cancelled-event parse crash** (`dashboard-core/src/calendar.rs:107-116`, `dashboard-core/src/calendar.rs:165-168`, `dashboard-core/src/calendar.rs:388-433`; `req-calendar-func`): `upcoming_calendar_rows` compares offset-stripped `civil::DateTime` instead of UTC instants; `GoogleEvent` requires `start`/`end` even though Google API omits both on cancelled recurring instances.
7. **Unrecognized SL deviation `transport_mode` widens alert to all modes** (`dashboard-core/src/departures.rs:321-327`, `dashboard-core/src/departures.rs:387-389`): E.g., `"TAXI"` filters to `affected_modes = []`, matching every `METRO`/`TRAIN`/`TRAM`.
8. **False empty calendar message when 0 rows fit vertically** (`dashboard-core/src/flat.rs:933-939`, `dashboard-core/src/flat.rs:971-988`, `dashboard-core/src/flat.rs:1065-1078`): `draw_calendar` renders `"inget på kalendern"` when `visible == 0` (same zero-capacity header risk in `draw_standings` at `dashboard-core/src/flat.rs:1065-1078`).
   - **Fix:** Return early when `visible == 0` after checking `Unavailable`.
9. **`daylight_window` anchors to civil 12:00 instead of solar noon** (`dashboard-core/src/daylight.rs:95-124`, `dashboard-core/src/daylight.rs:166-171`): High-latitude winter sites west of meridian can pair yesterday's sunrise with today's sunset (>24 h).
10. **`next_window_boundary` DST & overlapping-window bugs** (`dashboard-core/src/schedule.rs:88-135`): Skips second fall-back fold instant, shifts spring-forward gap times late, and treats interior edges of overlapping/adjacent windows as boundaries.
11. **`update_agent` digest validation & state-guard gaps** (`dashboard-core/src/update_agent.rs:120-126`, `dashboard-core/src/update_agent.rs:196-212`): `parse_sha256sum_digest` accepts arbitrary non-hex tokens; `stage_if_digest_matches` is case-sensitive, accepts `("", "")`, and stages when `candidate_version` is `None`.

### Medium

12. **Bearer-token comparison & HTTP hardening** (`dashboard-pi/src/remote_control.rs:175-294`, `dashboard-pi/src/main.rs:761-773`): `constant_time_eq` leaks length and is vulnerable to LLVM short-circuiting; `control_handler` buffers up to 2 MiB `Bytes` pre-auth, has no request timeout/body cap, and exposes `error.to_string()` paths in 500 bodies.
13. **CI/CD injection, unpinned tooling, broad permissions, and version drift** (`.github/workflows/ci.yml:25-66`, `.github/workflows/pages.yml:7-10`, `.github/workflows/pages.yml:21-54`): Unquoted `${{ github.ref_name }}` in `ci.yml` `run:` shell commands (`contents: write`); floating `dtolnay/rust-toolchain@master` and unpinned `cross`; `pages.yml` grants `pages: write`/`id-token: write` to `build` job; `ci.yml` never verifies `Cargo.toml` version matches release tag.
14. **Google Calendar config footgun & token/secret hardening** (`board.toml:69-71`, `dashboard-pi/src/google_calendar.rs:23-183`): Example `credential_ref = "google-service-account"` has hyphens (invalid POSIX/systemd env var); 401 does not clear `cached_token`; `ServiceAccountKey`/`TokenResponse` derive `Debug`; `token_uri` not enforced `https://`; `expires_in` unclamped.
15. **Observability gaps** (`dashboard-pi/web/control.html:514-644`, `dashboard-pi/src/remote_control.rs:354-399`): `control.html` ignores `calendar=` freshness; multi-station/competition freshness reports `fresh` if any item is fresh, hiding partial outages.
16. **Runtime resilience & HTTP hygiene** (`dashboard-pi/src/power.rs:68-78`, `dashboard-pi/src/main.rs:247-255`, `dashboard-pi/src/main.rs:338-413`, `dashboard-pi/src/main.rs:569-638`, `dashboard-pi/src/main.rs:1032-1036`): No timeout on `wlr-randr`; blanked render loop (`!power_on`) has no sleep (busy-spin risk without vsync); deferred update activation blocked if GitHub is offline at wake; unbounded `.text()` reads and unencoded URL params (`competition_code`, `season`).
17. **`board_config` validation & spec drift** (`dashboard-core/src/board_config.rs:8-80`, `dashboard-core/src/board_config.rs:185-233`, `spec.yaml:256`): No `#[serde(deny_unknown_fields)]`; `spec.yaml` says `touch_enabled = false` vs `[touch] enabled = false`; `SeasonWindow::is_active_on` misses Dec->Jan grace days and breaks `"02-29"` in non-leap years; duplicate `Competition.id` and blank names/codes accepted.
18. **Core domain edge cases:**
    - Offset-less SL timestamps drop 1 h on DST fall-back (`dashboard-core/src/departures.rs:213-233`).
    - `StandingsRotation::active_competition` panics on empty off-season list (`dashboard-core/src/standings.rs:535-547`) and Highlightly goal diff uses unchecked `i32` subtraction (`dashboard-core/src/standings.rs:266`).
    - `touch::wake()` carries stale panel state and `revert_idle()` never clears `last_input_at` (`dashboard-core/src/touch.rs:120-213`).
    - `parse_open_meteo_response` compares unparsed time strings and rejects `null` hourly slots (`dashboard-core/src/weather.rs:153-187`).
    - `update_agent` does not pair `<bundle>.sha256` by name, permits downgrades, and loses rolled-back history after a yanked candidate (`dashboard-core/src/update_agent.rs:96-183`).
19. **UI layout, hit-testing, and per-frame allocations:**
    - Bottom-panel hit-region height hardcoded to `680.0` and emitted when `panel_count == 0` (`dashboard-core/src/render.rs:39`, `dashboard-core/src/render.rs:862-897`).
    - `draw_daylight` panics if `sunrise > sunset` and overlaps labels on short winter days (`dashboard-core/src/flat.rs:102-112`, `dashboard-core/src/flat.rs:808-831`).
    - Expanded departure detail includes `TooLate` entries and lacks `fit_text` clipping (`dashboard-core/src/render.rs:224-284`, `dashboard-core/src/flat.rs:541-551`).
    - Horizontal overlap risks on station header, 3-digit hero, and secondary rows (`dashboard-core/src/flat.rs:479-520`, `dashboard-core/src/flat.rs:657-678`, `dashboard-core/src/flat.rs:756-769`).
    - O(N²) per-frame allocations in `fit_text` (`dashboard-core/src/flat.rs:305-318`).
20. **Preview tooling & web shell:**
    - `scripts/preview.py:102-151` fails to bind IPv6 (`--host ::1`/`::` due to `AF_INET` default) and ignores `CARGO_TARGET_DIR`.
    - `dashboard-web/web/index.html:1-27` lacks `<!DOCTYPE html>`, viewport meta, and `touch-action: none`.

### Low

21. **Negative `age` on backward clock steps across all 4 stores and UI** (`dashboard-core/src/weather.rs:130`, `dashboard-core/src/departures.rs:687`, `dashboard-core/src/standings.rs:500`, `dashboard-core/src/calendar.rs:244`, `dashboard-core/src/flat.rs:66-68`).
22. **Remote control token & browser races** (`dashboard-pi/src/main.rs:126-128`, `dashboard-pi/web/control.html:820`): `REMOTE_CONTROL_TOKEN` untrimmed on server vs trimmed in `control.html:820`; `control.html` `refreshStatus()` vs `sendAction()` out-of-order response race; plaintext HTTP + `localStorage` token + hardcoded `0.0.0.0:8080`.
23. **Polling, client churn, and config checks:** 24/7 polling + ~5/min SD-card cache writes during standby with no HTTP 429/`Retry-After` backoff; 8–9 separate `reqwest::blocking::Client` instances; double departures refresh on touch wake (`dashboard-pi/src/main.rs:734-736`, `dashboard-pi/src/main.rs:1023-1029`); silent parse failures on state files; blank API keys accepted.
24. **Contrast & fixture timezone parity:** Low-contrast in-progress calendar row (~1.08:1 at `dashboard-core/src/flat.rs:995-1009`) and inconsistent unavailable text colors (`muted` vs `down`); `fixture_calendar_events` computes `all_day_first` in UTC instead of `Europe/Stockholm` (`dashboard-web/src/main.rs:314-320`).
25. **Minor core & config items:** `board.toml:34` ships unverified placeholder `highlightly_league_id = 113` into release bundles; `seconds_to_timestamp` maps `NaN`/`±Inf` to epoch (`dashboard-core/src/daylight.rs:58-68`); `dashboard-core/src/calendar.rs:184` skips unresolvable non-cancelled events instead of erroring; departures sort by whole-minute `countdown_min` rather than exact `actual_departure` (`dashboard-core/src/departures.rs:668-685`).

## 4. Cleanup Opportunities

- **Unused embedded font & legacy tokens** (`dashboard-core/src/theme.rs:13`, `dashboard-core/src/theme.rs:42-180`, `dashboard-core/src/theme.rs:203-211`): Embeds `SpaceMono-Regular.ttf` (`Theme::mono`, unread in `flat.rs`/`dashboard-web`), plus unused `palette::GLASS_*`/legacy colors and `status_color()`.
- **Superseded pre-flat formatters** (`dashboard-core/src/render.rs:79-120`, `dashboard-core/src/render.rs:150-154`, `dashboard-core/src/render.rs:207-218`, `dashboard-core/src/render.rs:407-411`, `dashboard-core/src/render.rs:553-586`, `dashboard-core/src/render.rs:694-738`): `format_clock_weather_header`, `format_departures_panel`, `format_standings_panel`, and unused `station_disruption` (update `spec.yaml` evidence before removing).
- **Broken `spec.yaml` provenance** (`spec.yaml:470`, `dashboard-pi/src/cache.rs:150`): References renamed test `save_and_load_cache_round_trips_all_three_snapshots` (now `save_and_load_cache_round_trips_all_four_snapshots`).
- **Stale docs, config, and dead code:**
  - `scripts/preview.py:29` still refers to `"3D prototype"`.
  - `dashboard-web/src/main.rs:577`, `dashboard-web/src/main.rs:706`: dead `competition_ids.is_empty()` checks.
  - `.github/workflows/ci.yml:27`, `.github/workflows/pages.yml:27`: duplicate toolchain `1.100.1` instead of reading `rust-toolchain.toml`.
  - `deploy/systemd/pi-dashboard-power.service`: omits `DISPLAY_POWER_BACKEND=wlr-randr`.
  - `dashboard-pi/Cargo.toml:19`: uses `rt-multi-thread` where `current_thread` suffices.
  - `dashboard-core/src/departures.rs:499-507`, `dashboard-core/src/departures.rs:145`, `dashboard-core/src/departures.rs:332-335`, `dashboard-core/src/departures.rs:454`: retains superseded `record_deviations_success` (`499-507`) and unused `importance_level` (`145`, `332-335`, `454`).
  - `dashboard-core/src/weather.rs:104`: unused `_fetched_at`.
  - `dashboard-core/src/schedule.rs:241`: `eprintln!` in `NullDisplayPowerControl`.
  - `dashboard-pi/src/remote_control.rs`: fix-history comments.

## 5. Test & Verification Gaps

- **Live browser CORS & runtime fetch:** `live_fetch.js` against `transport.integration.sl.se`, `deviations.integration.sl.se`, and `api.open-meteo.com` (from GitHub Pages and `http://127.0.0.1:8080`) not verified in a real browser.
- **Google Calendar integration:** `dashboard-pi/src/google_calendar.rs` untested beyond `percent_encode_path_segment`.
- **Pi remote control, display power, and updater error paths:** `dashboard-pi/web/control.html` JS behavior, `WlrRandrDisplayPowerControl`, `POST /control` 500/400 paths, and update-agent digest-mismatch/HTTP-failure paths lack unit/integration tests.
- **DST, WASM poller, and preview gaps:** DST fall-back/spring-forward boundary tests missing in `dashboard-core/tests/schedule.rs`, `dashboard-core/tests/daylight.rs`, `dashboard-core/tests/clock.rs`, `dashboard-core/tests/departures.rs`, and `dashboard-core/src/calendar.rs`; `dashboard-web/src/live.rs` lacks transport-mocked poller tests; `scripts/test_preview.py` omits missing/served `live_fetch.js` and IPv6 bind tests.
- **Hardware-gated items:** Pi 5 + Touch Display 2 ~50 fps pacing, Wayland `wlr-randr` under systemd user session, touch while blanked, and first-frame render health check remain unverified.
- **Excluded scope:** Vendored `system-spec/` reference files excluded from code review scope.
