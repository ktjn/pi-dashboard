//! Shared helper for reading an HTTP response body as text with a byte cap.
//! `reqwest::blocking::Response::text()` buffers the whole body with no
//! limit; every caller in this crate reads a small JSON/text API response,
//! so an unbounded read is pure downside (a misbehaving or malicious
//! upstream forcing unbounded memory growth) for no benefit.
use std::io::Read;

/// Every provider this crate calls (SL, football-data.org, Highlightly,
/// Open-Meteo, GitHub, the ideas sheet's CSV) returns a small JSON/text
/// document (the calendar's iCal feed has its own, larger cap);
/// a generous uniform cap closes off unbounded-memory growth from a
/// misbehaving or malicious response without needing per-provider tuning.
pub const MAX_API_RESPONSE_BYTES: u64 = 1024 * 1024;

/// Reads at most `max_bytes` of UTF-8 text from `reader`. Errs (rather than
/// silently truncating) if the body is larger, malformed as UTF-8, or the
/// underlying read fails.
/// Installs rustls' ring crypto provider for the process. rustls 0.23.48
/// deprecated it for lacking post-quantum key exchange; moving to aws-lc-rs
/// is a separate change (it needs a C/CMake toolchain in the cross image).
#[allow(deprecated)]
pub fn install_ring_crypto_provider() {
    rustls::crypto::ring::default_provider()
        .install_default()
        .expect("failed to install rustls ring crypto provider");
}

pub fn read_bounded_text(reader: impl Read, max_bytes: u64) -> Result<String, String> {
    let mut bytes = Vec::new();
    let limit = max_bytes.saturating_add(1);
    reader
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    if bytes.len() as u64 > max_bytes {
        return Err(format!("response exceeded {max_bytes} bytes"));
    }
    String::from_utf8(bytes).map_err(|error| error.to_string())
}

/// Percent-encodes `segment` for safe use as one URL path segment or query
/// value: unreserved characters (letters, digits, `-`, `.`, `_`, `~`) pass
/// through, everything else -- including `/`, which would otherwise be
/// interpreted as an extra path separator, and `&`/`=`/`#`, which would
/// corrupt a query string -- is percent-encoded.
pub fn percent_encode_path_segment(segment: &str) -> String {
    let mut encoded = String::with_capacity(segment.len());
    for byte in segment.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(*byte as char);
            }
            other => {
                use std::fmt::Write;
                let _ = write!(&mut encoded, "%{other:02X}");
            }
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_bounded_text_accepts_input_up_to_the_limit() {
        let data = b"hello world";
        let result = read_bounded_text(&data[..], data.len() as u64).expect("within limit");
        assert_eq!(result, "hello world");
    }

    #[test]
    fn read_bounded_text_rejects_input_exceeding_the_limit() {
        let data = b"this is too long";
        let error = read_bounded_text(&data[..], 4).expect_err("must reject oversized input");
        assert!(error.contains("exceeded 4 bytes"));
    }

    #[test]
    fn read_bounded_text_rejects_invalid_utf8() {
        let data = [0xff, 0xfe, 0xfd];
        let error = read_bounded_text(&data[..], 10).expect_err("must reject invalid utf-8");
        assert!(!error.is_empty());
    }

    #[test]
    fn percent_encode_path_segment_preserves_unreserved_and_encodes_reserved_chars() {
        assert_eq!(percent_encode_path_segment("primary"), "primary");
        assert_eq!(
            percent_encode_path_segment("abc-123_456.789~"),
            "abc-123_456.789~"
        );
        assert_eq!(
            percent_encode_path_segment("en.swedish#holiday@group.v.calendar.google.com"),
            "en.swedish%23holiday%40group.v.calendar.google.com"
        );
        assert_eq!(
            percent_encode_path_segment("a/b c%20#?"),
            "a%2Fb%20c%2520%23%3F"
        );
    }
}
