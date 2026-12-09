//! Browser `fetch` bridge for live SL and Open-Meteo data (see
//! `web/live_fetch.js`). Native builds have no bridge: every request fails.

/// Matches `MAX_RESPONSE_BYTES` in `web/live_fetch.js`; re-capped here so a
/// compromised or buggy bridge can't force an oversized allocation.
#[cfg(target_arch = "wasm32")]
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

pub struct Fetch {
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    id: u32,
    done: std::cell::Cell<bool>,
}

#[cfg(target_arch = "wasm32")]
mod sys {
    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        pub fn pd_fetch_start(ptr: *const u8, len: u32) -> u32;
        pub fn pd_fetch_status(id: u32) -> i32;
        pub fn pd_fetch_len(id: u32) -> u32;
        pub fn pd_fetch_read(id: u32, ptr: *mut u8, cap: u32) -> u32;
        pub fn pd_fetch_cancel(id: u32);
    }
}

#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
extern "C" fn pd_live_fetch_crate_version() -> u32 {
    1
}

#[cfg(target_arch = "wasm32")]
pub fn start(url: &str) -> Fetch {
    Fetch {
        id: unsafe { sys::pd_fetch_start(url.as_ptr(), url.len() as u32) },
        done: std::cell::Cell::new(false),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn start(_url: &str) -> Fetch {
    Fetch {
        id: 0,
        done: std::cell::Cell::new(false),
    }
}

/// `None` while pending; `Some(Err(()))` on network/HTTP/UTF-8 failure.
/// Panics if called again after a prior call already returned `Some`.
#[cfg(target_arch = "wasm32")]
pub fn poll(fetch: &Fetch) -> Option<Result<String, ()>> {
    assert!(
        !fetch.done.get(),
        "polled a Fetch after it already completed"
    );
    match unsafe { sys::pd_fetch_status(fetch.id) } {
        0 => None,
        1 => {
            fetch.done.set(true);
            let len = (unsafe { sys::pd_fetch_len(fetch.id) } as usize).min(MAX_RESPONSE_BYTES);
            let mut buf = vec![0u8; len];
            let read = unsafe { sys::pd_fetch_read(fetch.id, buf.as_mut_ptr(), len as u32) };
            buf.truncate(read as usize);
            Some(String::from_utf8(buf).map_err(|error| {
                macroquad::logging::warn!("live fetch: response is not valid UTF-8: {error}");
            }))
        }
        _ => {
            fetch.done.set(true);
            unsafe { sys::pd_fetch_read(fetch.id, std::ptr::null_mut(), 0) };
            Some(Err(()))
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn poll(fetch: &Fetch) -> Option<Result<String, ()>> {
    fetch.done.set(true);
    Some(Err(()))
}

#[cfg(target_arch = "wasm32")]
impl Drop for Fetch {
    fn drop(&mut self) {
        if !self.done.get() {
            unsafe { sys::pd_fetch_cancel(self.id) };
        }
    }
}

/// True when the page can reach live APIs (wasm only).
pub const AVAILABLE: bool = cfg!(target_arch = "wasm32");

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Weather,
    Departures(u32),
    Deviations(u32),
}

pub fn url(kind: &Kind, lat: f64, lon: f64) -> String {
    match kind {
        Kind::Weather => format!(
            "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}&current=temperature_2m,relative_humidity_2m&hourly=precipitation_probability&forecast_hours=2&daily=precipitation_probability_max&forecast_days=1&timezone=auto"
        ),
        Kind::Departures(site) => {
            format!("https://transport.integration.sl.se/v1/sites/{site}/departures")
        }
        Kind::Deviations(site) => {
            format!("https://deviations.integration.sl.se/v1/messages?site={site}")
        }
    }
}

/// Floor and ceiling for the retry backoff applied after a failed request;
/// the ceiling is further capped at the entry's own `interval`.
const INITIAL_RETRY_BACKOFF: time::Duration = time::Duration::seconds(5);
const MAX_RETRY_BACKOFF: time::Duration = time::Duration::minutes(2);

/// Per-kind polling: one request in flight, restarted after `interval` on
/// success or after a bounded, doubling backoff on failure.
pub struct Poller {
    entries: Vec<Entry>,
}

struct Entry {
    kind: Kind,
    interval: time::Duration,
    /// `(reference_time, wait)`: the next request is due once
    /// `now - reference_time` reaches `wait`, or immediately if `now` is
    /// ever behind `reference_time` (covers a backward clock jump).
    scheduled: Option<(time::OffsetDateTime, time::Duration)>,
    in_flight: Option<Fetch>,
    backoff: time::Duration,
    /// Set by `request_refetch`; survives until the entry is next free to
    /// start a request, so a refetch requested while one is already in
    /// flight isn't lost when that one completes and reschedules normally.
    force_due: bool,
}

impl Poller {
    pub fn new(kinds: Vec<(Kind, time::Duration)>) -> Self {
        Self {
            entries: kinds
                .into_iter()
                .map(|(kind, interval)| Entry {
                    kind,
                    interval,
                    scheduled: None,
                    in_flight: None,
                    backoff: INITIAL_RETRY_BACKOFF,
                    force_due: false,
                })
                .collect(),
        }
    }

    /// Marks `kind` as due immediately (e.g. in response to a touch tap on
    /// a stale panel). If that kind already has a request in flight, the
    /// refetch is deferred and picked up as soon as that one completes.
    pub fn request_refetch(&mut self, kind: &Kind) {
        if let Some(entry) = self.entries.iter_mut().find(|entry| &entry.kind == kind) {
            entry.force_due = true;
        }
    }

    /// Starts due requests and returns the finished ones.
    pub fn tick(
        &mut self,
        now: time::OffsetDateTime,
        lat: f64,
        lon: f64,
    ) -> Vec<(Kind, Result<String, ()>)> {
        let mut done = Vec::new();
        for entry in &mut self.entries {
            if let Some(fetch) = &entry.in_flight
                && let Some(result) = poll(fetch)
            {
                entry.in_flight = None;
                match &result {
                    Ok(_) => {
                        entry.backoff = INITIAL_RETRY_BACKOFF;
                        entry.scheduled = Some((now, entry.interval));
                    }
                    Err(()) => {
                        entry.scheduled = Some((now, entry.backoff));
                        entry.backoff = (entry.backoff * 2i32)
                            .min(entry.interval)
                            .min(MAX_RETRY_BACKOFF);
                    }
                }
                done.push((entry.kind.clone(), result));
            }
            if entry.in_flight.is_none() && entry.force_due {
                entry.force_due = false;
                entry.scheduled = None;
            }
            let due = entry.in_flight.is_none()
                && entry.scheduled.is_none_or(|(reference, wait)| {
                    let elapsed = now - reference;
                    elapsed < time::Duration::ZERO || elapsed >= wait
                });
            if due {
                entry.in_flight = Some(start(&url(&entry.kind, lat, lon)));
            }
        }
        done
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_target_the_keyless_public_endpoints() {
        assert_eq!(
            url(&Kind::Departures(9324), 0.0, 0.0),
            "https://transport.integration.sl.se/v1/sites/9324/departures"
        );
        assert_eq!(
            url(&Kind::Deviations(9325), 0.0, 0.0),
            "https://deviations.integration.sl.se/v1/messages?site=9325"
        );
        let weather = url(&Kind::Weather, 59.5, 18.0);
        assert!(weather.starts_with("https://api.open-meteo.com/v1/forecast?"));
        assert!(weather.contains("latitude=59.5&longitude=18"));
        assert!(weather.contains("current=temperature_2m,relative_humidity_2m"));
        assert!(weather.contains("hourly=precipitation_probability"));
        assert!(weather.contains("forecast_hours=2"));
        assert!(weather.contains("daily=precipitation_probability_max"));
        assert!(weather.contains("forecast_days=1"));
        assert!(weather.contains("timezone=auto"));
    }

    #[test]
    fn poller_without_wasm_bridge_reports_failure_then_retries_with_backoff() {
        let t0 = time::OffsetDateTime::UNIX_EPOCH;
        let mut poller = Poller::new(vec![(Kind::Weather, time::Duration::seconds(60))]);
        assert!(
            poller.tick(t0, 0.0, 0.0).is_empty(),
            "first request just started"
        );

        let t1 = t0 + time::Duration::seconds(1);
        let done = poller.tick(t1, 0.0, 0.0);
        assert_eq!(done.len(), 1);
        assert!(done[0].1.is_err());

        // Backoff (5s) is shorter than the 60s interval; retrying it confirms
        // the next request is scheduled from the completion time, not from
        // the original start time.
        let before_backoff = t1 + INITIAL_RETRY_BACKOFF - time::Duration::seconds(1);
        assert!(
            poller.tick(before_backoff, 0.0, 0.0).is_empty(),
            "no retry should start before the backoff elapses"
        );
        assert!(
            poller.tick(before_backoff, 0.0, 0.0).is_empty(),
            "confirms nothing was in flight to complete"
        );

        let retry_at = t1 + INITIAL_RETRY_BACKOFF;
        assert!(
            poller.tick(retry_at, 0.0, 0.0).is_empty(),
            "retry just started"
        );
        let retried = poller.tick(retry_at, 0.0, 0.0);
        assert_eq!(retried.len(), 1, "the retry should complete");
        assert!(retried[0].1.is_err());
    }

    #[test]
    fn poller_doubles_backoff_on_repeated_failure_capped_at_interval() {
        let interval = time::Duration::seconds(8);
        let t0 = time::OffsetDateTime::UNIX_EPOCH;
        let mut poller = Poller::new(vec![(Kind::Weather, interval)]);

        poller.tick(t0, 0.0, 0.0);
        let first_fail_at = t0 + time::Duration::seconds(1);
        poller.tick(first_fail_at, 0.0, 0.0);

        let second_start_at = first_fail_at + INITIAL_RETRY_BACKOFF;
        poller.tick(second_start_at, 0.0, 0.0);
        let second_fail_at = second_start_at + time::Duration::seconds(1);
        poller.tick(second_fail_at, 0.0, 0.0);

        // The next backoff would double to 10s, but the 8s interval caps it.
        let before_capped_retry = second_fail_at + interval - time::Duration::seconds(1);
        assert!(
            poller.tick(before_capped_retry, 0.0, 0.0).is_empty(),
            "no retry should start before the interval-capped backoff elapses"
        );
        assert!(
            poller.tick(before_capped_retry, 0.0, 0.0).is_empty(),
            "confirms nothing was in flight to complete"
        );

        let capped_retry_at = second_fail_at + interval;
        assert!(
            poller.tick(capped_retry_at, 0.0, 0.0).is_empty(),
            "retry just started"
        );
        let retried = poller.tick(capped_retry_at, 0.0, 0.0);
        assert_eq!(
            retried.len(),
            1,
            "the interval-capped retry should complete"
        );
    }

    #[test]
    fn poller_recovers_from_backward_clock_jump() {
        let t0 = time::OffsetDateTime::UNIX_EPOCH;
        let mut poller = Poller::new(vec![(Kind::Weather, time::Duration::seconds(60))]);
        poller.tick(t0, 0.0, 0.0);
        poller.tick(t0 + time::Duration::seconds(1), 0.0, 0.0);

        // Clock jumps an hour into the past, well before the scheduled retry;
        // the poller must retry immediately rather than stall until the
        // clock catches back up.
        let jumped_back = t0 - time::Duration::hours(1);
        assert!(
            poller.tick(jumped_back, 0.0, 0.0).is_empty(),
            "retry just started despite the backward jump"
        );
        let retried = poller.tick(jumped_back, 0.0, 0.0);
        assert_eq!(
            retried.len(),
            1,
            "poller must retry after a backward clock jump"
        );
    }

    #[test]
    fn request_refetch_brings_a_settled_entry_due_immediately() {
        let t0 = time::OffsetDateTime::UNIX_EPOCH;
        let mut poller = Poller::new(vec![(Kind::Weather, time::Duration::minutes(10))]);
        poller.tick(t0, 0.0, 0.0);
        let completed_at = t0 + time::Duration::seconds(1);
        let done = poller.tick(completed_at, 0.0, 0.0);
        assert_eq!(done.len(), 1, "the first request should have completed");

        let soon_after = completed_at + time::Duration::seconds(1);
        assert!(
            poller.tick(soon_after, 0.0, 0.0).is_empty(),
            "nothing should be due yet, well within the 10 minute interval"
        );

        poller.request_refetch(&Kind::Weather);
        assert!(
            poller.tick(soon_after, 0.0, 0.0).is_empty(),
            "the refetch just started"
        );
        let refetched = poller.tick(soon_after, 0.0, 0.0);
        assert_eq!(refetched.len(), 1, "the requested refetch should complete");
    }

    #[test]
    fn request_refetch_during_an_in_flight_request_is_not_lost() {
        let t0 = time::OffsetDateTime::UNIX_EPOCH;
        let mut poller = Poller::new(vec![(Kind::Weather, time::Duration::minutes(10))]);
        poller.tick(t0, 0.0, 0.0); // starts the first request; still in flight

        // Requested while the first request is in flight: must not be lost
        // when that request completes and the entry reschedules normally.
        poller.request_refetch(&Kind::Weather);

        // The original request completing and the deferred refetch starting
        // both happen within this one tick call: the completion clears
        // `in_flight` before the due check runs later in the same iteration.
        let completed_at = t0 + time::Duration::seconds(1);
        let first_done = poller.tick(completed_at, 0.0, 0.0);
        assert_eq!(
            first_done.len(),
            1,
            "the in-flight request completes as normal"
        );

        let refetched = poller.tick(completed_at, 0.0, 0.0);
        assert_eq!(
            refetched.len(),
            1,
            "the deferred refetch, started right after, now completes despite the 10 minute interval"
        );
    }
}
