//! OpenTelemetry export to the collector on this Pi, and journal severities
//! for log lines.
//!
//! Metrics and traces go over OTLP/HTTP to a collector on loopback only;
//! the collector holds the backend's endpoint and key, so this process never
//! sees them. Export runs on the SDK's own background threads with bounded
//! queues and short timeouts: a missing collector costs dropped telemetry,
//! never a stalled frame or feed. Logs stay on stderr, which journald stores
//! with the severity given by a `<N>` syslog prefix; the collector reads
//! them from the journal, which also catches panics and crashes.

use opentelemetry::KeyValue;
use opentelemetry::global;
use opentelemetry::metrics::{Counter, Gauge};
use opentelemetry::trace::{Span, Status, Tracer};
use opentelemetry_otlp::{MetricExporter, SpanExporter, WithExportConfig, WithHttpConfig};
use opentelemetry_sdk::Resource;
use opentelemetry_sdk::metrics::{PeriodicReader, SdkMeterProvider};
use opentelemetry_sdk::trace::SdkTracerProvider;
use std::fmt::Display;
use std::net::IpAddr;
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::version::VERSION;

/// Base URL of the collector's OTLP/HTTP receiver; must be loopback.
pub const OTLP_ENDPOINT_ENV_VAR: &str = "PI_DASHBOARD_OTLP_ENDPOINT";
/// Set to `off` to export nothing.
pub const TELEMETRY_ENV_VAR: &str = "PI_DASHBOARD_TELEMETRY";
/// The Pi collector's receiver (`deploy/telemetry/otelcol.yaml`); not 4318,
/// the default OTLP/HTTP port, to avoid colliding with anything else using it.
const DEFAULT_OTLP_ENDPOINT: &str = "http://127.0.0.1:14318";
const EXPORT_TIMEOUT: Duration = Duration::from_secs(5);
const METRIC_INTERVAL: Duration = Duration::from_secs(60);
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(3);
const INSTRUMENTATION_SCOPE: &str = "pi-dashboard";

const CPU_TEMPERATURE_PATH: &str = "/sys/class/thermal/thermal_zone0/temp";
const THROTTLED_PATH: &str = "/sys/devices/platform/soc/soc:firmware/get_throttled";

/// Writes one line to stderr at journal severity error (`<3>`).
#[macro_export]
macro_rules! log_error {
    ($($arg:tt)*) => { eprintln!("<3>{}", format_args!($($arg)*)) };
}

/// Writes one line to stderr at journal severity warning (`<4>`).
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => { eprintln!("<4>{}", format_args!($($arg)*)) };
}

/// Writes one line to stderr at journal severity info (`<6>`).
#[macro_export]
macro_rules! log_info {
    ($($arg:tt)*) => { eprintln!("<6>{}", format_args!($($arg)*)) };
}

/// The installed providers; dropping this without `shutdown` loses
/// whatever is still queued.
pub struct Telemetry {
    tracer_provider: SdkTracerProvider,
    meter_provider: SdkMeterProvider,
}

impl Telemetry {
    /// Flushes queued spans and metrics, waiting at most a few seconds.
    pub fn shutdown(self) {
        if let Err(error) = self.tracer_provider.shutdown_with_timeout(SHUTDOWN_TIMEOUT) {
            log_warn!("telemetry: span flush failed: {error}");
        }
        if let Err(error) = self.meter_provider.shutdown_with_timeout(SHUTDOWN_TIMEOUT) {
            log_warn!("telemetry: metric flush failed: {error}");
        }
    }
}

/// Validates the collector address: `http(s)://` with a loopback host,
/// returned without a trailing slash. Unset or blank means the default.
pub fn loopback_otlp_endpoint(raw: Option<&str>) -> Result<String, String> {
    let raw = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_OTLP_ENDPOINT);
    let url =
        reqwest::Url::parse(raw).map_err(|error| format!("invalid OTLP endpoint: {error}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("OTLP endpoint must be http or https".to_string());
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("OTLP endpoint must not carry credentials".to_string());
    }
    let loopback = match url.host_str() {
        Some(host) if host.eq_ignore_ascii_case("localhost") => true,
        Some(host) => host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.is_loopback()),
        None => false,
    };
    if !loopback {
        return Err("OTLP endpoint must be a loopback address".to_string());
    }
    Ok(raw.trim_end_matches('/').to_string())
}

fn telemetry_disabled(raw: Option<&str>) -> bool {
    raw.is_some_and(|value| value.trim().eq_ignore_ascii_case("off"))
}

/// Installs global OTLP tracer and meter providers for `service_name`,
/// unless telemetry is switched off or misconfigured. Call once, before any
/// thread records telemetry, and after the rustls crypto provider is
/// installed; until then, and without it, recording is a no-op.
pub fn init(service_name: &'static str) -> Option<Telemetry> {
    if telemetry_disabled(std::env::var(TELEMETRY_ENV_VAR).ok().as_deref()) {
        return None;
    }
    let endpoint =
        match loopback_otlp_endpoint(std::env::var(OTLP_ENDPOINT_ENV_VAR).ok().as_deref()) {
            Ok(endpoint) => endpoint,
            Err(error) => {
                log_error!("telemetry disabled: {error}");
                return None;
            }
        };
    match build_providers(service_name, &endpoint) {
        Ok(telemetry) => {
            global::set_tracer_provider(telemetry.tracer_provider.clone());
            global::set_meter_provider(telemetry.meter_provider.clone());
            Some(telemetry)
        }
        Err(error) => {
            log_error!("telemetry disabled: {error}");
            None
        }
    }
}

fn http_client() -> Result<reqwest::blocking::Client, String> {
    // Loopback only, so no proxy may intercept it.
    reqwest::blocking::Client::builder()
        .timeout(EXPORT_TIMEOUT)
        .no_proxy()
        .build()
        .map_err(|error| format!("OTLP HTTP client: {error}"))
}

fn build_providers(service_name: &'static str, endpoint: &str) -> Result<Telemetry, String> {
    let host_name = std::fs::read_to_string("/etc/hostname")
        .map(|name| name.trim().to_string())
        .unwrap_or_default();
    let mut attributes = vec![KeyValue::new("service.version", VERSION)];
    if !host_name.is_empty() {
        attributes.push(KeyValue::new("host.name", host_name));
    }
    let resource = Resource::builder()
        .with_service_name(service_name)
        .with_attributes(attributes)
        .build();

    let span_exporter = SpanExporter::builder()
        .with_http()
        .with_http_client(http_client()?)
        .with_endpoint(format!("{endpoint}/v1/traces"))
        .with_timeout(EXPORT_TIMEOUT)
        .build()
        .map_err(|error| format!("span exporter: {error}"))?;
    let metric_exporter = MetricExporter::builder()
        .with_http()
        .with_http_client(http_client()?)
        .with_endpoint(format!("{endpoint}/v1/metrics"))
        .with_timeout(EXPORT_TIMEOUT)
        .build()
        .map_err(|error| format!("metric exporter: {error}"))?;

    let tracer_provider = SdkTracerProvider::builder()
        .with_batch_exporter(span_exporter)
        .with_resource(resource.clone())
        .build();
    let meter_provider = SdkMeterProvider::builder()
        .with_reader(
            PeriodicReader::builder(metric_exporter)
                .with_interval(METRIC_INTERVAL)
                .build(),
        )
        .with_resource(resource)
        .build();
    Ok(Telemetry {
        tracer_provider,
        meter_provider,
    })
}

struct FeedInstruments {
    polls: Counter<u64>,
    last_success: Gauge<f64>,
    display_on: Gauge<u64>,
}

fn instruments() -> &'static FeedInstruments {
    static INSTRUMENTS: OnceLock<FeedInstruments> = OnceLock::new();
    INSTRUMENTS.get_or_init(|| {
        let meter = global::meter(INSTRUMENTATION_SCOPE);
        FeedInstruments {
            polls: meter
                .u64_counter("dashboard.feed.polls")
                .with_description("Feed polls by feed and outcome")
                .build(),
            last_success: meter
                .f64_gauge("dashboard.feed.last_success")
                .with_description("Unix time of the feed's last successful poll")
                .with_unit("s")
                .build(),
            display_on: meter
                .u64_gauge("dashboard.display.on")
                .with_description("1 while the screen is on, 0 while it is blanked")
                .build(),
        }
    })
}

/// Registers the Pi's CPU temperature and firmware throttle flags as
/// gauges read at each export. A missing sensor file reports nothing.
pub fn register_pi_sensors() {
    let meter = global::meter(INSTRUMENTATION_SCOPE);
    let _temperature = meter
        .f64_observable_gauge("pi.cpu.temperature")
        .with_description("SoC temperature")
        .with_unit("Cel")
        .with_callback(|observer| {
            if let Some(celsius) = std::fs::read_to_string(CPU_TEMPERATURE_PATH)
                .ok()
                .and_then(|text| parse_millidegrees(&text))
            {
                observer.observe(celsius, &[]);
            }
        })
        .build();
    let _throttled = meter
        .u64_observable_gauge("pi.throttled")
        .with_description("Firmware throttle flags (vcgencmd get_throttled bits)")
        .with_callback(|observer| {
            if let Some(flags) = std::fs::read_to_string(THROTTLED_PATH)
                .ok()
                .and_then(|text| parse_throttled(&text))
            {
                observer.observe(flags, &[]);
            }
        })
        .build();
}

/// `/sys/class/thermal` reports millidegrees Celsius.
pub fn parse_millidegrees(text: &str) -> Option<f64> {
    text.trim()
        .parse::<i64>()
        .ok()
        .map(|milli| milli as f64 / 1000.0)
}

/// The firmware's throttle bitmask, written in hex with or without `0x`.
pub fn parse_throttled(text: &str) -> Option<u64> {
    let text = text.trim();
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    u64::from_str_radix(digits, 16).ok()
}

/// Runs one poll of `feed` (for one `target`, such as a site or
/// competition, when it has several) as a span, and counts its outcome.
/// The error text goes into the span; callers' errors must carry no secret,
/// the same rule as for log lines.
pub fn observe_poll<T, E: Display>(
    feed: &'static str,
    target: Option<&str>,
    poll: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let mut attributes = vec![KeyValue::new("feed", feed)];
    if let Some(target) = target {
        attributes.push(KeyValue::new("feed.target", target.to_string()));
    }
    let tracer = global::tracer(INSTRUMENTATION_SCOPE);
    let mut span = tracer
        .span_builder("feed.poll")
        .with_attributes(attributes.clone())
        .start(&tracer);
    let result = poll();
    let instruments = instruments();
    match &result {
        Ok(_) => {
            span.set_status(Status::Ok);
            let mut outcome = attributes.clone();
            outcome.push(KeyValue::new("outcome", "success"));
            instruments.polls.add(1, &outcome);
            instruments.last_success.record(unix_now(), &attributes);
        }
        Err(error) => {
            span.set_status(Status::error(error.to_string()));
            attributes.push(KeyValue::new("outcome", "failure"));
            instruments.polls.add(1, &attributes);
        }
    }
    span.end();
    result
}

/// Records the screen's power state after a successful switch.
pub fn record_display_power(on: bool) {
    instruments().display_on.record(u64::from(on), &[]);
}

/// Runs `body` as one span named `name`, with `attributes` added from its
/// result: the update agent's run.
pub fn in_span<T>(
    name: &'static str,
    body: impl FnOnce() -> T,
    describe: impl FnOnce(&T) -> (Vec<KeyValue>, Option<String>),
) -> T {
    let tracer = global::tracer(INSTRUMENTATION_SCOPE);
    let mut span = tracer.start(name);
    let result = body();
    let (attributes, error) = describe(&result);
    span.set_attributes(attributes);
    span.set_status(match error {
        Some(message) => Status::error(message),
        None => Status::Ok,
    });
    span.end();
    result
}

fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs_f64())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_endpoint_is_loopback() {
        assert_eq!(
            loopback_otlp_endpoint(None).as_deref(),
            Ok("http://127.0.0.1:14318")
        );
        assert_eq!(
            loopback_otlp_endpoint(Some("  ")).as_deref(),
            Ok("http://127.0.0.1:14318")
        );
    }

    #[test]
    fn accepts_loopback_endpoints_and_drops_trailing_slash() {
        for (raw, expected) in [
            ("http://localhost:4318/", "http://localhost:4318"),
            ("http://127.0.0.2:4318", "http://127.0.0.2:4318"),
            ("http://[::1]:4318", "http://[::1]:4318"),
        ] {
            assert_eq!(loopback_otlp_endpoint(Some(raw)).as_deref(), Ok(expected));
        }
    }

    #[test]
    fn refuses_non_loopback_or_credentialed_endpoints() {
        for raw in [
            "http://192.168.1.10:4318",
            "https://observable.example.com",
            "http://user:secret@127.0.0.1:4318",
            "ftp://127.0.0.1",
            "not a url",
        ] {
            assert!(loopback_otlp_endpoint(Some(raw)).is_err(), "{raw}");
        }
    }

    #[test]
    fn off_disables_telemetry() {
        assert!(telemetry_disabled(Some("off")));
        assert!(telemetry_disabled(Some(" OFF ")));
        assert!(!telemetry_disabled(Some("on")));
        assert!(!telemetry_disabled(None));
    }

    #[test]
    fn parses_pi_sensor_files() {
        assert_eq!(parse_millidegrees("48312\n"), Some(48.312));
        assert_eq!(parse_millidegrees("junk"), None);
        assert_eq!(parse_throttled("0x50005\n"), Some(0x50005));
        assert_eq!(parse_throttled("0"), Some(0));
        assert_eq!(parse_throttled("zz"), None);
    }

    #[test]
    fn observe_poll_passes_the_result_through_without_a_provider() {
        let ok: Result<u8, String> = observe_poll("weather", None, || Ok(7));
        assert_eq!(ok, Ok(7));
        let err: Result<u8, String> =
            observe_poll("departures", Some("9192"), || Err("boom".to_string()));
        assert_eq!(err, Err("boom".to_string()));
    }
}
