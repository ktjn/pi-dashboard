//! Browser `fetch` bridge for live SL and Open-Meteo data (see
//! `web/live_fetch.js`). Native builds have no bridge: every request fails.

pub struct Fetch(#[allow(dead_code)] u32);

#[cfg(target_arch = "wasm32")]
mod sys {
    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        pub fn pd_fetch_start(ptr: *const u8, len: u32) -> u32;
        pub fn pd_fetch_status(id: u32) -> i32;
        pub fn pd_fetch_len(id: u32) -> u32;
        pub fn pd_fetch_read(id: u32, ptr: *mut u8, cap: u32) -> u32;
    }
}

#[cfg(target_arch = "wasm32")]
pub fn start(url: &str) -> Fetch {
    Fetch(unsafe { sys::pd_fetch_start(url.as_ptr(), url.len() as u32) })
}

#[cfg(not(target_arch = "wasm32"))]
pub fn start(_url: &str) -> Fetch {
    Fetch(0)
}

/// `None` while pending; `Some(Err(()))` on network/HTTP/UTF-8 failure.
#[cfg(target_arch = "wasm32")]
pub fn poll(fetch: &Fetch) -> Option<Result<String, ()>> {
    match unsafe { sys::pd_fetch_status(fetch.0) } {
        0 => None,
        1 => {
            let len = unsafe { sys::pd_fetch_len(fetch.0) } as usize;
            let mut buf = vec![0u8; len];
            let read = unsafe { sys::pd_fetch_read(fetch.0, buf.as_mut_ptr(), len as u32) };
            buf.truncate(read as usize);
            Some(String::from_utf8(buf).map_err(|_| ()))
        }
        _ => {
            unsafe { sys::pd_fetch_read(fetch.0, std::ptr::null_mut(), 0) };
            Some(Err(()))
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn poll(_fetch: &Fetch) -> Option<Result<String, ()>> {
    Some(Err(()))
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
            "https://api.open-meteo.com/v1/forecast?latitude={lat}&longitude={lon}&current=temperature_2m&hourly=precipitation_probability&forecast_hours=2&timezone=UTC"
        ),
        Kind::Departures(site) => {
            format!("https://transport.integration.sl.se/v1/sites/{site}/departures")
        }
        Kind::Deviations(site) => {
            format!("https://deviations.integration.sl.se/v1/messages?site={site}")
        }
    }
}

/// Per-kind polling: one request in flight, restarted after `interval`.
pub struct Poller {
    entries: Vec<Entry>,
}

struct Entry {
    kind: Kind,
    interval: time::Duration,
    last_started: Option<time::OffsetDateTime>,
    in_flight: Option<Fetch>,
}

impl Poller {
    pub fn new(kinds: Vec<(Kind, time::Duration)>) -> Self {
        Self {
            entries: kinds
                .into_iter()
                .map(|(kind, interval)| Entry {
                    kind,
                    interval,
                    last_started: None,
                    in_flight: None,
                })
                .collect(),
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
                done.push((entry.kind.clone(), result));
            }
            if entry.in_flight.is_none()
                && entry
                    .last_started
                    .is_none_or(|started| now - started >= entry.interval)
            {
                entry.in_flight = Some(start(&url(&entry.kind, lat, lon)));
                entry.last_started = Some(now);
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
        assert!(url(&Kind::Weather, 59.5, 18.0).contains("latitude=59.5&longitude=18"));
    }

    #[test]
    fn poller_without_wasm_bridge_reports_failure_then_retries_after_interval() {
        let t0 = time::OffsetDateTime::UNIX_EPOCH;
        let mut poller = Poller::new(vec![(Kind::Weather, time::Duration::seconds(60))]);
        assert!(poller.tick(t0, 0.0, 0.0).is_empty());
        let done = poller.tick(t0 + time::Duration::seconds(1), 0.0, 0.0);
        assert_eq!(done.len(), 1);
        assert!(done[0].1.is_err());
    }
}
