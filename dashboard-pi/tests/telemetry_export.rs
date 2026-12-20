//! The dashboard's OTLP export reaches a collector on loopback: one fake
//! OTLP/HTTP receiver, one feed poll, one flush.

use dashboard_pi::telemetry;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;

struct Export {
    path: String,
    content_type: String,
    body: Vec<u8>,
}

fn serve_connection(stream: TcpStream, exports: mpsc::Sender<Export>) {
    let mut writer = stream.try_clone().expect("clone stream");
    let mut reader = BufReader::new(stream);
    loop {
        let mut request_line = String::new();
        if reader.read_line(&mut request_line).unwrap_or(0) == 0 {
            return;
        }
        let path = request_line
            .split_whitespace()
            .nth(1)
            .unwrap_or_default()
            .to_string();
        let mut content_length = 0usize;
        let mut content_type = String::new();
        loop {
            let mut header = String::new();
            reader.read_line(&mut header).expect("read header");
            let header = header.trim_end();
            if header.is_empty() {
                break;
            }
            let (name, value) = header.split_once(':').expect("header has a colon");
            match name.to_ascii_lowercase().as_str() {
                "content-length" => content_length = value.trim().parse().expect("length"),
                "content-type" => content_type = value.trim().to_string(),
                _ => {}
            }
        }
        let mut body = vec![0; content_length];
        reader.read_exact(&mut body).expect("read body");
        writer
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/x-protobuf\r\nContent-Length: 0\r\n\r\n")
            .expect("write response");
        let _ = exports.send(Export {
            path,
            content_type,
            body,
        });
    }
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

#[test]
fn feed_polls_are_exported_as_spans_and_metrics() {
    dashboard_pi::http::install_ring_crypto_provider();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind fake collector");
    let address = listener.local_addr().expect("local address");
    let (sender, exports) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let sender = sender.clone();
            std::thread::spawn(move || serve_connection(stream, sender));
        }
    });
    // Safe: this test binary has one test, so no other thread reads the
    // environment concurrently.
    unsafe {
        std::env::set_var(
            telemetry::OTLP_ENDPOINT_ENV_VAR,
            format!("http://{address}"),
        );
    }

    let installed = telemetry::init("pi-dashboard-test").expect("telemetry installs");
    let ok: Result<(), String> = telemetry::observe_poll("weather", None, || Ok(()));
    assert!(ok.is_ok());
    let failed: Result<(), String> =
        telemetry::observe_poll("departures", Some("9192"), || Err("timeout".to_string()));
    assert!(failed.is_err());
    telemetry::record_display_power(true);
    installed.shutdown();

    let received: Vec<Export> = exports.try_iter().collect();
    let traces: Vec<&Export> = received.iter().filter(|e| e.path == "/v1/traces").collect();
    let metrics: Vec<&Export> = received
        .iter()
        .filter(|e| e.path == "/v1/metrics")
        .collect();
    assert!(!traces.is_empty(), "no trace export");
    assert!(!metrics.is_empty(), "no metric export");
    for export in traces.iter().chain(metrics.iter()) {
        assert_eq!(export.content_type, "application/x-protobuf");
    }
    let trace_bytes: Vec<u8> = traces.iter().flat_map(|e| e.body.clone()).collect();
    assert!(contains(&trace_bytes, "feed.poll"));
    assert!(contains(&trace_bytes, "timeout"));
    assert!(contains(&trace_bytes, "pi-dashboard-test"));
    let metric_bytes: Vec<u8> = metrics.iter().flat_map(|e| e.body.clone()).collect();
    for name in [
        "dashboard.feed.polls",
        "dashboard.feed.last_success",
        "dashboard.display.on",
        "9192",
    ] {
        assert!(contains(&metric_bytes, name), "metrics lack {name}");
    }
}
