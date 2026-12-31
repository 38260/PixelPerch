//! Read-only Magpie integration.
//!
//! The gateway on loopback answers `GET /v1/magpie/quotas` without a key.
//! PixelPerch reads only the Codex five-hour window and never keeps account
//! names or credentials.

pub mod component;
pub mod panel;
pub mod monitor;

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde::Deserialize;
use serde_json::Value;

const MAX_GATEWAY_FILE: u64 = 64 * 1024;
const MAX_RESPONSE: usize = 512 * 1024;
const MAX_HTTP: usize = MAX_RESPONSE + 16 * 1024;
const CONNECT_TIMEOUT: Duration = Duration::from_millis(1500);
const IO_TIMEOUT: Duration = Duration::from_millis(3000);
const TOTAL_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Clone, Debug, PartialEq)]
pub struct CodexQuota {
    pub remaining_percent: f32,
    pub resets_at: DateTime<Utc>,
    pub read_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    NoMagpie,
    BadAddress,
    Unreachable,
    Timeout,
    Http(u16),
    BadResponse,
    NoCodex,
    NoFiveHour,
}

fn gateway_file() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(PathBuf::from(home).join(".config").join("magpie").join("gateway.json"))
}

fn parse_gateway_addr(text: &str) -> Option<SocketAddr> {
    let text = text.trim();
    if let Ok(addr) = text.parse::<SocketAddr>() {
        return (addr.ip().is_loopback() && addr.port() != 0).then_some(addr);
    }
    let (host, port) = text.rsplit_once(':')?;
    if !host.eq_ignore_ascii_case("localhost") {
        return None;
    }
    let port = port.parse::<u16>().ok().filter(|p| *p != 0)?;
    Some(SocketAddr::from(([127, 0, 0, 1], port)))
}

fn gateway_addr() -> Result<SocketAddr, Trouble> {
    let path = gateway_file().ok_or(Trouble::NoMagpie)?;
    let meta = std::fs::metadata(&path).map_err(|_| Trouble::NoMagpie)?;
    if !meta.is_file() || meta.len() > MAX_GATEWAY_FILE {
        return Err(Trouble::NoMagpie);
    }
    let bytes = std::fs::read(&path).map_err(|_| Trouble::NoMagpie)?;
    #[derive(Deserialize)]
    struct Gateway {
        addr: String,
    }
    let file: Gateway = serde_json::from_slice(&bytes).map_err(|_| Trouble::BadAddress)?;
    parse_gateway_addr(&file.addr).ok_or(Trouble::BadAddress)
}

/// Reads the current Codex quota from Magpie. No account email is returned.
pub fn fetch() -> Result<CodexQuota, Trouble> {
    let addr = gateway_addr()?;
    fetch_from(addr)
}

fn fetch_from(addr: SocketAddr) -> Result<CodexQuota, Trouble> {
    fetch_from_with_timeout(addr, TOTAL_TIMEOUT)
}

fn fetch_from_with_timeout(addr: SocketAddr, total: Duration) -> Result<CodexQuota, Trouble> {
    if !addr.ip().is_loopback() || addr.port() == 0 {
        return Err(Trouble::BadAddress);
    }
    let started = Instant::now();
    let remaining = || total.checked_sub(started.elapsed()).filter(|left| !left.is_zero());
    let connect_timeout = remaining().ok_or(Trouble::Timeout)?;
    let mut stream = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT.min(connect_timeout)).map_err(|e| {
        if e.kind() == std::io::ErrorKind::TimedOut {
            Trouble::Timeout
        } else {
            Trouble::Unreachable
        }
    })?;
    let io_timeout = remaining().ok_or(Trouble::Timeout)?;
    stream.set_read_timeout(Some(IO_TIMEOUT.min(io_timeout))).map_err(|_| Trouble::Unreachable)?;
    stream.set_write_timeout(Some(IO_TIMEOUT.min(io_timeout))).map_err(|_| Trouble::Unreachable)?;
    let request = format!(
        "GET /v1/magpie/quotas HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nUser-Agent: PixelPerch\r\nConnection: close\r\n\r\n",
        addr
    );
    stream.write_all(request.as_bytes()).map_err(|e| {
        if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) {
            Trouble::Timeout
        } else {
            Trouble::Unreachable
        }
    })?;
    stream.flush().map_err(|_| Trouble::Unreachable)?;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        // Re-arm before every blocking read so a silent server cannot wait
        // the full per-I/O timeout after the overall request budget is spent.
        let wait = remaining().ok_or(Trouble::Timeout)?;
        stream.set_read_timeout(Some(IO_TIMEOUT.min(wait))).map_err(|_| Trouble::Unreachable)?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&chunk[..n]);
                if raw.len() > MAX_HTTP {
                    return Err(Trouble::BadResponse);
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => {
                return Err(Trouble::Timeout);
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(Trouble::Unreachable),
        }
    }
    let body = parse_http_response(&raw)?;
    parse_quota(&body)
}

fn parse_http_response(raw: &[u8]) -> Result<Vec<u8>, Trouble> {
    let header_end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or(Trouble::BadResponse)?;
    let headers = String::from_utf8_lossy(&raw[..header_end]);
    let mut lines = headers.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .ok_or(Trouble::BadResponse)?;
    if status != 200 {
        return Err(Trouble::Http(status));
    }
    let mut content_length = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            content_length = value.parse::<usize>().ok();
        } else if name.eq_ignore_ascii_case("transfer-encoding")
            && value.split(',').any(|part| part.trim().eq_ignore_ascii_case("chunked"))
        {
            chunked = true;
        }
    }
    let rest = &raw[header_end + 4..];
    let body = if chunked {
        decode_chunked(rest).ok_or(Trouble::BadResponse)?
    } else if let Some(length) = content_length {
        if rest.len() < length {
            return Err(Trouble::BadResponse);
        }
        rest[..length].to_vec()
    } else {
        rest.to_vec()
    };
    if body.len() > MAX_RESPONSE {
        return Err(Trouble::BadResponse);
    }
    Ok(body)
}

fn decode_chunked(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = data.windows(2).position(|w| w == b"\r\n")?;
        let size_text = std::str::from_utf8(&data[..line_end]).ok()?.split(';').next()?.trim();
        let size = usize::from_str_radix(size_text, 16).ok()?;
        data = &data[line_end + 2..];
        if size == 0 {
            return Some(out);
        }
        let needed = size.checked_add(2)?;
        if size > MAX_RESPONSE - out.len() || data.len() < needed || &data[size..needed] != b"\r\n" {
            return None;
        }
        out.extend_from_slice(&data[..size]);
        data = &data[needed..];
    }
}

#[derive(Deserialize)]
struct Envelope {
    data: Vec<Value>,
}

#[derive(Deserialize)]
struct Window {
    name: String,
    used: f64,
    #[serde(rename = "resetsAt")]
    resets_at: String,
}

fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text).ok().map(|time| time.with_timezone(&Utc))
}

/// Parses the wrapper Magpie returns. When several Codex accounts exist, the
/// one Magpie marks `last` wins, then the most recently served one.
pub fn parse_quota(bytes: &[u8]) -> Result<CodexQuota, Trouble> {
    let envelope: Envelope = serde_json::from_slice(bytes).map_err(|_| Trouble::BadResponse)?;
    let mut saw_codex = false;
    let mut accounts: Vec<(bool, i64, Value)> = Vec::new();
    for value in envelope.data {
        let is_codex = value.get("provider").and_then(Value::as_str).is_some_and(|provider| provider.eq_ignore_ascii_case("codex"));
        if !is_codex {
            continue;
        }
        saw_codex = true;
        let last = value.get("last").and_then(Value::as_bool).unwrap_or(false);
        let served = value.get("lastServedAt").and_then(Value::as_str).and_then(parse_time).map_or(0, |t| t.timestamp_millis());
        accounts.push((last, served, value));
    }
    if !saw_codex {
        return Err(Trouble::NoCodex);
    }
    if accounts.is_empty() {
        return Err(Trouble::BadResponse);
    }
    accounts.sort_by_key(|(last, served, _)| (!*last, -*served));
    let account = accounts.into_iter().next().map(|(_, _, value)| value).ok_or(Trouble::NoCodex)?;
    let windows = match account.get("windows") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(windows)) => windows.clone(),
        Some(_) => return Err(Trouble::BadResponse),
    };
    let Some(value) = windows.iter().find(|window| window.get("name").and_then(Value::as_str).is_some_and(|name| name.eq_ignore_ascii_case("5 hours"))) else {
        return Err(Trouble::NoFiveHour);
    };
    let window: Window = serde_json::from_value(value.clone()).map_err(|_| Trouble::BadResponse)?;
    let resets_at = parse_time(&window.resets_at).ok_or(Trouble::BadResponse)?;
    let read_at = account.get("readAt").and_then(Value::as_str).and_then(parse_time);
    Ok(CodexQuota {
        remaining_percent: (100.0 - window.used.clamp(0.0, 100.0)) as f32,
        resets_at,
        read_at,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::mpsc;

    const SAMPLE: &str = r#"{"data":[
        {"provider":"codex","last":false,"lastServedAt":"2026-12-30T10:00:00Z","readAt":"2026-12-31T07:50:00Z",
         "windows":[{"name":"5 hours","used":80,"resetsAt":"2026-12-31T10:00:00Z"}]},
        {"provider":"codex","last":true,"lastServedAt":"2026-12-31T07:55:00Z","readAt":"2026-12-31T07:55:01Z",
         "windows":[{"name":"7 days","used":40,"resetsAt":"2027-01-06T09:50:53Z"},
                    {"name":"5 hours","used":22,"resetsAt":"2026-12-31T17:01:07+08:00"}]},
        {"provider":"other","windows":[]}
    ]}"#;

    #[test]
    fn parses_the_wrapper_and_prefers_the_current_codex_account() {
        let q = parse_quota(SAMPLE.as_bytes()).unwrap();
        assert_eq!(q.remaining_percent, 78.0);
        assert_eq!(q.resets_at.to_rfc3339(), "2026-12-31T09:01:07+00:00");
        assert!(q.read_at.is_some());
    }

    #[test]
    fn unrelated_provider_nulls_do_not_hide_the_codex_quota() {
        let data = br#"{"data":[
            {"provider":"codex","kind":"oauth","readAt":"2026-12-31T16:31:51.3438389+08:00",
             "lastServedAt":"2026-12-31T08:25:38.7260786Z",
             "windows":[
                 {"name":"7 days","used":51,"resetsAt":null},
                 {"name":"5 hours","used":89,"resetsAt":"2026-12-31T17:01:07+08:00","credits":false}
             ]},
            {"provider":"other","last":null,"lastServedAt":null,"readAt":null,
             "windows":[{"name":"Extra credits","used":42.9,"resetsAt":null}]}
        ]}"#;
        let q = parse_quota(data).unwrap();
        assert_eq!(q.remaining_percent, 11.0);
        assert_eq!(q.resets_at.to_rfc3339(), "2026-12-31T09:01:07+00:00");
        assert_eq!(q.read_at.unwrap().to_rfc3339(), "2026-12-31T08:31:51.343838900+00:00");
    }

    #[test]
    fn malformed_metadata_does_not_switch_to_another_codex_account() {
        let data = br#"{"data":[
            {"provider":"codex","last":true,"readAt":123,"lastServedAt":456,
             "windows":[{"name":"5 hours","used":99,"resetsAt":"2030-01-01T00:00:00Z"}]},
            {"provider":"codex","last":false,
             "windows":[{"name":"5 hours","used":10,"resetsAt":"2030-01-01T00:00:00Z"}]}
        ]}"#;
        let q = parse_quota(data).expect("the current account is still usable");
        assert_eq!(q.remaining_percent, 1.0);

        let malformed_current = br#"{"data":[
            {"provider":"codex","last":true,"windows":"bad"},
            {"provider":"codex","last":false,"windows":[{"name":"5 hours","used":10,"resetsAt":"2030-01-01T00:00:00Z"}]}
        ]}"#;
        assert_eq!(parse_quota(malformed_current), Err(Trouble::BadResponse));
    }

    #[test]
    fn missing_accounts_and_windows_are_distinct_troubles() {
        assert_eq!(parse_quota(br#"{"data":[]}"#), Err(Trouble::NoCodex));
        assert_eq!(
            parse_quota(br#"{"data":[{"provider":"codex","windows":[{"name":"7 days","used":1,"resetsAt":"2027-01-01T00:00:00Z"}]}]}"#),
            Err(Trouble::NoFiveHour)
        );
        assert_eq!(parse_quota(b"not json"), Err(Trouble::BadResponse));
    }

    #[test]
    fn only_loopback_gateway_addresses_are_accepted() {
        assert_eq!(parse_gateway_addr("127.0.0.1:13425"), Some("127.0.0.1:13425".parse().unwrap()));
        assert_eq!(parse_gateway_addr("localhost:13425"), Some("127.0.0.1:13425".parse().unwrap()));
        assert_eq!(parse_gateway_addr("[::1]:13425"), Some("[::1]:13425".parse().unwrap()));
        assert_eq!(parse_gateway_addr("192.168.1.2:13425"), None);
        assert_eq!(parse_gateway_addr("0.0.0.0:13425"), None);
        assert_eq!(parse_gateway_addr("127.0.0.1:0"), None);
    }

    #[test]
    fn http_chunked_quota_answer_is_read_from_a_loopback_server() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let (seen_tx, seen_rx) = mpsc::channel();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let n = stream.read(&mut request).unwrap();
            seen_tx.send(String::from_utf8_lossy(&request[..n]).to_string()).unwrap();
            let body = SAMPLE.as_bytes();
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(body).unwrap();
            stream.write_all(b"\r\n0\r\n\r\n").unwrap();
        });
        let q = fetch_from(addr).unwrap();
        server.join().unwrap();
        assert_eq!(q.remaining_percent, 78.0);
        let request = seen_rx.recv().unwrap();
        assert!(request.starts_with("GET /v1/magpie/quotas HTTP/1.1\r\n"));
        assert!(request.contains(&format!("Host: {addr}\r\n")));
    }

    #[test]
    fn redirects_and_non_200_answers_are_not_followed() {
        let raw = b"HTTP/1.1 302 Found\r\nLocation: http://192.168.1.2/\r\nContent-Length: 0\r\n\r\n";
        assert_eq!(parse_http_response(raw), Err(Trouble::Http(302)));
    }

    #[test]
    fn oversized_chunk_lengths_are_rejected_without_overflow() {
        assert_eq!(decode_chunked(b"ffffffffffffffff\r\n"), None);
        assert_eq!(decode_chunked(b"200000\r\n"), None);
    }

    #[test]
    fn a_slow_drip_response_hits_the_total_request_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request).unwrap();
            let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n");
            for _ in 0..20 {
                if stream.write_all(b" ").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        });
        let result = fetch_from_with_timeout(addr, Duration::from_millis(120));
        assert_eq!(result, Err(Trouble::Timeout));
        server.join().unwrap();
    }

    #[test]
    fn a_silent_server_is_bounded_by_the_total_request_deadline() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request).unwrap();
            // Accept the request, send nothing, and keep the socket open.
            std::thread::sleep(Duration::from_millis(800));
        });
        let started = Instant::now();
        let result = fetch_from_with_timeout(addr, Duration::from_millis(120));
        let elapsed = started.elapsed();
        assert_eq!(result, Err(Trouble::Timeout));
        assert!(elapsed < Duration::from_millis(600), "the read escaped the total deadline: {elapsed:?}");
        server.join().unwrap();
    }

    #[test]
    #[ignore]
    fn live_magpie_quota_reads_this_pcs_gateway() {
        let quota = fetch().expect("the local Magpie gateway should provide a Codex quota");
        assert!(quota.remaining_percent.is_finite());
        assert!((0.0..=100.0).contains(&quota.remaining_percent));
    }
}
