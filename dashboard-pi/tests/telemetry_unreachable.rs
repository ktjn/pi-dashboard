//! A missing collector never slows a feed poll: export happens on the
//! SDK's own threads, and recording only enqueues.

use dashboard_pi::telemetry;
use std::net::TcpListener;
use std::time::{Duration, Instant};

#[test]
fn polls_stay_fast_and_shutdown_is_bounded_without_a_collector() {
    dashboard_pi::http::install_ring_crypto_provider();
    let closed = TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("address");
    // Safe: this test binary has one test, so no other thread reads the
    // environment concurrently.
    unsafe {
        std::env::set_var(telemetry::OTLP_ENDPOINT_ENV_VAR, format!("http://{closed}"));
    }
    let installed = telemetry::init("pi-dashboard-test").expect("telemetry installs");

    let started = Instant::now();
    for _ in 0..5_000 {
        let _: Result<(), String> = telemetry::observe_poll("weather", None, || Ok(()));
    }
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );

    let started = Instant::now();
    installed.shutdown();
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "{:?}",
        started.elapsed()
    );
}
