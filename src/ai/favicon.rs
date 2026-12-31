//! Website icons for user-added AI links.
//!
//! A website is identified only by its scheme, normalized host and effective
//! port. Requests stay on that origin, never use the path or credentials the
//! user pasted, and are bounded in time, redirects and bytes. The cache file
//! name is a hash, so no part of the pasted address appears on disk.

use std::collections::HashSet;
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use windows::Win32::Networking::WinHttp::{
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY, WINHTTP_DISABLE_COOKIES,
    WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_DISABLE_FEATURE,
    WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_CONTENT_LENGTH,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_FLAG_NUMBER64, WINHTTP_QUERY_LOCATION,
    WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest,
    WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
    WinHttpSetOption, WinHttpSetTimeouts,
};
use windows::core::{HSTRING, PCWSTR, w};

/// A website icon is small. Larger answers are refused before decoding.
pub const MAX_ICON_BYTES: usize = 256 * 1024;
const MAX_PAGE_BYTES: usize = 256 * 1024;
const MAX_REDIRECTS: usize = 3;
const MAX_DECLARED_ICONS: usize = 4;
pub const MAX_CACHE_FILES: usize = 64;
pub const MAX_CACHE_BYTES: u64 = 4 * 1024 * 1024;
static CACHE_IO: Mutex<()> = Mutex::new(());
/// A failed lookup waits before it is tried again.
pub const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);

fn cache_io() -> MutexGuard<'static, ()> {
    CACHE_IO.lock().unwrap_or_else(|error| error.into_inner())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Scheme {
    Http,
    Https,
}

impl Scheme {
    fn as_str(self) -> &'static str {
        match self {
            Scheme::Http => "http",
            Scheme::Https => "https",
        }
    }

    fn default_port(self) -> u16 {
        match self {
            Scheme::Http => 80,
            Scheme::Https => 443,
        }
    }
}

/// The source a website tile belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SiteOrigin {
    pub scheme: Scheme,
    pub host: String,
    /// None means the scheme's default port.
    pub port: Option<u16>,
}

impl SiteOrigin {
    /// Reads an http(s) address. User information is discarded, never kept in
    /// the source key or sent in a request.
    pub fn parse(input: &str) -> Option<Self> {
        parse_url(input, true).map(|url| url.origin)
    }

    /// Reads the source of a user-entered web link. Paths and queries may
    /// contain non-ASCII text; they are kept by the caller and never sent.
    pub fn parse_link(input: &str) -> Option<Self> {
        parse_url_with(input, true, false).map(|url| url.origin)
    }

    pub fn effective_port(&self) -> u16 {
        self.port.unwrap_or_else(|| self.scheme.default_port())
    }

    /// Stable identity: scheme, normalized host, effective port.
    pub fn key(&self) -> String {
        format!("{}://{}:{}", self.scheme.as_str(), self.host, self.effective_port())
    }

    fn authority(&self) -> String {
        if self.effective_port() == self.scheme.default_port() {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.effective_port())
        }
    }

    pub fn root_url(&self) -> String {
        format!("{}://{}/", self.scheme.as_str(), self.authority())
    }

    fn url(&self, target: &str) -> String {
        format!("{}://{}{}", self.scheme.as_str(), self.authority(), target)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedUrl {
    origin: SiteOrigin,
    /// Path and query, without a fragment.
    target: String,
}

fn parse_url(input: &str, allow_userinfo: bool) -> Option<ParsedUrl> {
    parse_url_with(input, allow_userinfo, true)
}

fn parse_url_with(input: &str, allow_userinfo: bool, ascii_target: bool) -> Option<ParsedUrl> {
    let input = input.trim();
    if input.is_empty() || input.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return None;
    }
    let (scheme_text, rest) = input.split_once("://")?;
    let scheme = if scheme_text.eq_ignore_ascii_case("https") {
        Scheme::Https
    } else if scheme_text.eq_ignore_ascii_case("http") {
        Scheme::Http
    } else {
        return None;
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let host_port = if let Some((_, after)) = authority.rsplit_once('@') {
        if !allow_userinfo || after.is_empty() {
            return None;
        }
        after
    } else {
        authority
    };
    let (raw_host, port) = match host_port.rsplit_once(':') {
        Some((host, text)) => {
            if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let port = text.parse::<u16>().ok().filter(|p| *p > 0)?;
            let port = (port != scheme.default_port()).then_some(port);
            (host, port)
        }
        None => (host_port, None),
    };
    let host = normalize_host(raw_host)?;
    let without_fragment = tail.split('#').next().unwrap_or("");
    let target = if without_fragment.is_empty() {
        "/".to_string()
    } else if without_fragment.starts_with('?') {
        format!("/{without_fragment}")
    } else if without_fragment.starts_with('/') {
        without_fragment.to_string()
    } else {
        return None;
    };
    if ascii_target && !target.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    Some(ParsedUrl { origin: SiteOrigin { scheme, host, port }, target })
}

fn normalize_host(raw: &str) -> Option<String> {
    let host = raw.strip_suffix('.').unwrap_or(raw).to_ascii_lowercase();
    if host.is_empty() || host.len() > 253 || !host.contains('.') {
        return None;
    }
    let labels: Vec<&str> = host.split('.').collect();
    let valid = labels.iter().all(|label| {
        !label.is_empty()
            && label.len() <= 63
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    valid.then_some(host)
}

fn origin_of_reference(origin: &SiteOrigin, reference: &str) -> Option<String> {
    let r = reference.trim();
    if r.is_empty()
        || r.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        || r.starts_with('#')
        || r.starts_with("data:")
        || r.starts_with("javascript:")
        || r.starts_with("blob:")
    {
        return None;
    }
    if r.contains("://") {
        let parsed = parse_url(r, false)?;
        return (parsed.origin == *origin).then(|| origin.url(&parsed.target));
    }
    if let Some(rest) = r.strip_prefix("//") {
        let absolute = format!("{}://{rest}", origin.scheme.as_str());
        let parsed = parse_url(&absolute, false)?;
        return (parsed.origin == *origin).then(|| origin.url(&parsed.target));
    }
    let no_fragment = r.split('#').next().unwrap_or("");
    let target = if no_fragment.starts_with('/') {
        normalize_target(no_fragment)
    } else if no_fragment.starts_with('?') {
        normalize_target(&format!("/{no_fragment}"))
    } else {
        normalize_target(&format!("/{no_fragment}"))
    }?;
    Some(origin.url(&target))
}

fn normalize_target(raw: &str) -> Option<String> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_graphic()) {
        return None;
    }
    let (path, query) = match raw.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (raw, None),
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            value => parts.push(value),
        }
    }
    let trailing = path.ends_with('/') && !parts.is_empty();
    let mut target = format!("/{}", parts.join("/"));
    if trailing {
        target.push('/');
    }
    if let Some(query) = query {
        target.push('?');
        target.push_str(query);
    }
    Some(target)
}

/// Resolves a redirect relative to the URL that returned it. Absolute and
/// root-relative targets use the same strict origin check as HTML icons.
fn origin_of_redirect(origin: &SiteOrigin, base_url: &str, reference: &str) -> Option<String> {
    let r = reference.trim();
    if r.contains("://") || r.starts_with("//") || r.starts_with('/') {
        return origin_of_reference(origin, r);
    }
    if r.is_empty() || r.starts_with('#') || r.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\') {
        return None;
    }
    let base = parse_url(base_url, false)?;
    if base.origin != *origin {
        return None;
    }
    let base_path = base.target.split('?').next().unwrap_or("/");
    let target = if r.starts_with('?') {
        format!("{base_path}{}", r.split('#').next().unwrap_or(r))
    } else {
        let directory = base_path.rsplit_once('/').map_or("/".to_string(), |(directory, _)| format!("{directory}/"));
        normalize_target(&format!("{directory}{}", r.split('#').next().unwrap_or(r)))?
    };
    Some(origin.url(&target))
}

/// Stable safe cache file name: two independent hashes of the origin key.
pub fn cache_file_name(origin: &SiteOrigin) -> String {
    let key = origin.key();
    let first = fnv64(key.as_bytes(), 0xcbf29ce484222325);
    let second = fnv64(key.as_bytes(), 0x84222325cbf29ce4);
    format!("{first:016x}{second:016x}.favicon")
}

fn fnv64(bytes: &[u8], seed: u64) -> u64 {
    bytes.iter().fold(seed, |hash, byte| (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3))
}

pub fn cache_dir() -> PathBuf {
    crate::config::data_dir().join("favicons")
}

pub fn cache_path(origin: &SiteOrigin) -> PathBuf {
    cache_dir().join(cache_file_name(origin))
}

pub fn read_cache(origin: &SiteOrigin) -> Option<Vec<u8>> {
    read_cache_at(&cache_dir(), origin)
}

fn read_cache_at(dir: &Path, origin: &SiteOrigin) -> Option<Vec<u8>> {
    let path = dir.join(cache_file_name(origin));
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > MAX_ICON_BYTES as u64 {
        return None;
    }
    std::fs::read(path).ok().filter(|bytes| !bytes.is_empty() && bytes.len() <= MAX_ICON_BYTES)
}

pub fn write_cache(origin: &SiteOrigin, bytes: &[u8]) -> bool {
    write_cache_at(&cache_dir(), origin, bytes)
}

fn write_cache_at(dir: &Path, origin: &SiteOrigin, bytes: &[u8]) -> bool {
    let _guard = cache_io();
    write_cache_at_locked(dir, origin, bytes)
}

pub fn write_cache_if(origin: &SiteOrigin, bytes: &[u8], allowed: impl FnOnce() -> bool) -> bool {
    write_cache_if_at(&cache_dir(), origin, bytes, allowed)
}

fn write_cache_if_at(dir: &Path, origin: &SiteOrigin, bytes: &[u8], allowed: impl FnOnce() -> bool) -> bool {
    let _guard = cache_io();
    allowed() && write_cache_at_locked(dir, origin, bytes)
}

fn write_cache_at_locked(dir: &Path, origin: &SiteOrigin, bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > MAX_ICON_BYTES {
        return false;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return false;
    }
    let path = dir.join(cache_file_name(origin));
    let temp = dir.join(format!("{}.tmp", cache_file_name(origin)));
    if std::fs::write(&temp, bytes).is_err() {
        let _ = std::fs::remove_file(&temp);
        return false;
    }
    let _ = std::fs::remove_file(&path);
    if std::fs::rename(&temp, &path).is_err() {
        let _ = std::fs::remove_file(&temp);
        return false;
    }
    evict_cache(dir, MAX_CACHE_FILES, MAX_CACHE_BYTES);
    true
}

fn is_cache_name(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".favicon") else { return false };
    stem.len() == 32 && stem.bytes().all(|b| b.is_ascii_hexdigit())
}

fn evict_cache(dir: &Path, max_files: usize, max_bytes: u64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, PathBuf, u64)> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            if !is_cache_name(name) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            meta.is_file().then(|| (meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), entry.path(), meta.len()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|(_, _, size)| *size).sum();
    if files.len() <= max_files && total <= max_bytes {
        return;
    }
    files.sort_by_key(|(modified, _, _)| *modified);
    let mut count = files.len();
    for (_, path, size) in files {
        if count <= max_files && total <= max_bytes {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            count -= 1;
            total = total.saturating_sub(size);
        }
    }
}

/// Removes only this module's cache files and its interrupted temporary
/// writes. Other files in the data folder are never touched.
pub fn clear_cache() -> usize {
    clear_cache_at(&cache_dir())
}

fn clear_cache_at(dir: &Path) -> usize {
    let _guard = cache_io();
    let Ok(entries) = std::fs::read_dir(&dir) else { return 0 };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        let ours = is_cache_name(name)
            || name.strip_suffix(".tmp").is_some_and(|stem| {
                stem.strip_suffix(".favicon").is_some_and(|hex| hex.len() == 32 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            });
        if ours && entry.metadata().is_ok_and(|m| m.is_file()) && std::fs::remove_file(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub location: Option<String>,
    pub body: Vec<u8>,
}

impl Reply {
    fn redirect(status: u16, location: impl Into<String>) -> Self {
        Self { status, location: Some(location.into()), body: Vec::new() }
    }

    fn ok(body: impl Into<Vec<u8>>) -> Self {
        Self { status: 200, location: None, body: body.into() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FetchError {
    Timeout,
    TooLarge,
    Network,
    Cancelled,
}

/// Small seam over the network, so request policy is tested without a server.
pub trait Fetch {
    fn get(&mut self, url: &str, limit: usize) -> Result<Reply, FetchError>;
}

fn is_redirect(status: u16) -> bool {
    matches!(status, 301 | 302 | 303 | 307 | 308)
}

fn request<F: Fetch>(
    fetcher: &mut F,
    origin: &SiteOrigin,
    mut url: String,
    limit: usize,
    allowed: &mut impl FnMut() -> bool,
) -> Result<Reply, FetchError> {
    for hop in 0..=MAX_REDIRECTS {
        if !allowed() {
            return Err(FetchError::Cancelled);
        }
        // Every redirect target is parsed and checked before it is requested.
        let parsed = parse_url(&url, false).ok_or(FetchError::Network)?;
        if parsed.origin != *origin {
            return Err(FetchError::Network);
        }
        let reply = fetcher.get(&url, limit)?;
        if reply.body.len() > limit {
            return Err(FetchError::TooLarge);
        }
        if !is_redirect(reply.status) {
            return Ok(reply);
        }
        if hop == MAX_REDIRECTS {
            return Err(FetchError::Network);
        }
        let location = reply.location.as_deref().ok_or(FetchError::Network)?;
        url = origin_of_redirect(origin, &url, location).ok_or(FetchError::Network)?;
    }
    Err(FetchError::Network)
}

/// The first same-origin icon accepted by `accept`. Returns its bytes and the
/// decoded value. A broken `/favicon.ico` falls back to declared icons.
pub struct Fetched<T> {
    pub bytes: Vec<u8>,
    pub value: T,
}

pub fn fetch_site_icon<T, F: Fetch>(
    origin: &SiteOrigin,
    fetcher: &mut F,
    mut allowed: impl FnMut() -> bool,
    mut accept: impl FnMut(&[u8]) -> Option<T>,
) -> Option<Fetched<T>> {
    if let Ok(reply) = request(fetcher, origin, origin.root_url() + "favicon.ico", MAX_ICON_BYTES, &mut allowed)
        && (200..300).contains(&reply.status)
        && let Some(value) = accept(&reply.body)
    {
        return Some(Fetched { bytes: reply.body, value });
    }

    let page = request(fetcher, origin, origin.root_url(), MAX_PAGE_BYTES, &mut allowed).ok()?;
    if !(200..300).contains(&page.status) {
        return None;
    }
    let html = String::from_utf8_lossy(&page.body);
    let mut tried = HashSet::new();
    for href in declared_icons(&html).into_iter().take(MAX_DECLARED_ICONS) {
        let Some(url) = origin_of_reference(origin, &href) else { continue };
        if !tried.insert(url.clone()) {
            continue;
        }
        let Ok(reply) = request(fetcher, origin, url, MAX_ICON_BYTES, &mut allowed) else { continue };
        if (200..300).contains(&reply.status)
            && let Some(value) = accept(&reply.body)
        {
            return Some(Fetched { bytes: reply.body, value });
        }
    }
    None
}

fn decode_entities(value: &str) -> String {
    value
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
}

fn tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut quote = 0u8;
    for (offset, byte) in bytes[start..].iter().enumerate() {
        match *byte {
            b'\'' | b'"' if quote == 0 => quote = *byte,
            b if quote != 0 && b == quote => quote = 0,
            b'>' if quote == 0 => return Some(start + offset),
            _ => {}
        }
    }
    None
}

fn attributes(tag: &str) -> Vec<(String, String)> {
    let bytes = tag.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        let name_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' && bytes[i] != b'/' {
            i += 1;
        }
        if i == name_start {
            i += 1;
            continue;
        }
        let name = tag[name_start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            out.push((name, String::new()));
            continue;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let value = if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
            let quote = bytes[i];
            i += 1;
            let start = i;
            while i < bytes.len() && bytes[i] != quote {
                i += 1;
            }
            let value = &tag[start..i];
            i += usize::from(i < bytes.len());
            value
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            &tag[start..i]
        };
        out.push((name, decode_entities(value)));
    }
    out
}

/// `<link rel="…icon…" href="…">` values in page order.
fn declared_icons(html: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(found) = lower[pos..].find("<link") {
        let start = pos + found;
        let after = start + 5;
        let boundary = bytes.get(after).is_none_or(|b| b.is_ascii_whitespace() || *b == b'/' || *b == b'>');
        if !boundary {
            pos = after;
            continue;
        }
        let Some(end) = tag_end(bytes, after) else { break };
        let attrs = attributes(&html[after..end]);
        let rel = attrs.iter().find(|(name, _)| name == "rel").map(|(_, value)| value.as_str()).unwrap_or("");
        let is_icon = rel.split_ascii_whitespace().any(|token| token.eq_ignore_ascii_case("icon"));
        if is_icon && let Some((_, href)) = attrs.into_iter().find(|(name, _)| name == "href")
            && !href.is_empty()
        {
            out.push(href);
        }
        pos = end + 1;
    }
    out
}

pub fn should_retry(now: Instant, failed_at: Option<Instant>) -> bool {
    failed_at.is_none_or(|at| now.saturating_duration_since(at) >= RETRY_AFTER)
}

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

/// Real requests through WinHTTP. Redirects and cookies are disabled at the
/// session, so the policy above sees every Location before following it.
pub struct WinHttpFetcher {
    session: Handle,
}

impl WinHttpFetcher {
    pub fn new() -> Option<Self> {
        let mut raw = unsafe {
            WinHttpOpen(
                w!("PixelPerch"),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        };
        if raw.is_null() {
            raw = unsafe {
                WinHttpOpen(
                    w!("PixelPerch"),
                    WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                )
            };
        }
        if raw.is_null() {
            return None;
        }
        let session = Handle(raw);
        let ok = unsafe { WinHttpSetTimeouts(session.0, 2_000, 2_500, 2_500, 2_500).is_ok() };
        ok.then_some(Self { session })
    }
}

fn restrict_request(request: *mut c_void) -> Result<(), FetchError> {
    let features = WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS;
    let policy = WINHTTP_OPTION_REDIRECT_POLICY_NEVER;
    unsafe {
        WinHttpSetOption(
            Some(request),
            WINHTTP_OPTION_DISABLE_FEATURE,
            Some(&features.to_le_bytes()),
        )
        .map_err(|_| FetchError::Network)?;
        WinHttpSetOption(
            Some(request),
            WINHTTP_OPTION_REDIRECT_POLICY,
            Some(&policy.to_le_bytes()),
        )
        .map_err(|_| FetchError::Network)
    }
}

fn query_number(request: *mut c_void, query: u32) -> Option<u32> {
    let mut value = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            request,
            query,
            PCWSTR::null(),
            Some(&mut value as *mut _ as *mut c_void),
            &mut len,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    Some(value)
}

fn query_u64(request: *mut c_void, query: u32) -> Option<u64> {
    let mut value = 0u64;
    let mut len = std::mem::size_of::<u64>() as u32;
    unsafe {
        WinHttpQueryHeaders(
            request,
            query,
            PCWSTR::null(),
            Some(&mut value as *mut _ as *mut c_void),
            &mut len,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    Some(value)
}

fn query_location(request: *mut c_void) -> Option<String> {
    let mut buffer = [0u16; 2048];
    let mut len = (buffer.len() * 2) as u32;
    unsafe {
        WinHttpQueryHeaders(
            request,
            WINHTTP_QUERY_LOCATION,
            PCWSTR::null(),
            Some(buffer.as_mut_ptr() as *mut c_void),
            &mut len,
            std::ptr::null_mut(),
        )
    }
    .ok()?;
    let units = (len as usize / 2).min(buffer.len());
    let end = buffer[..units].iter().position(|u| *u == 0).unwrap_or(units);
    String::from_utf16(&buffer[..end]).ok()
}

impl Fetch for WinHttpFetcher {
    fn get(&mut self, url: &str, limit: usize) -> Result<Reply, FetchError> {
        let parsed = parse_url(url, false).ok_or(FetchError::Network)?;
        let host = HSTRING::from(parsed.origin.host.clone());
        let connect = unsafe {
            WinHttpConnect(
                self.session.0,
                PCWSTR(host.as_ptr()),
                parsed.origin.effective_port(),
                0,
            )
        };
        if connect.is_null() {
            return Err(FetchError::Network);
        }
        let connect = Handle(connect);
        let target = HSTRING::from(parsed.target.clone());
        let flags = if parsed.origin.scheme == Scheme::Https { WINHTTP_FLAG_SECURE } else { Default::default() };
        let request_raw = unsafe {
            WinHttpOpenRequest(
                connect.0,
                w!("GET"),
                PCWSTR(target.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            )
        };
        if request_raw.is_null() {
            return Err(FetchError::Network);
        }
        let request = Handle(request_raw);
        restrict_request(request.0)?;
        let started = Instant::now();
        unsafe { WinHttpSendRequest(request.0, None, None, 0, 0, 0) }.map_err(|_| FetchError::Network)?;
        unsafe { WinHttpReceiveResponse(request.0, std::ptr::null_mut()) }.map_err(|_| FetchError::Network)?;
        let status = query_number(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER)
            .and_then(|v| u16::try_from(v).ok())
            .ok_or(FetchError::Network)?;
        if is_redirect(status) {
            return Ok(Reply { status, location: query_location(request.0), body: Vec::new() });
        }
        if !(200..300).contains(&status) {
            return Ok(Reply { status, location: None, body: Vec::new() });
        }
        if query_u64(request.0, WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER64)
            .is_some_and(|n| n > limit as u64)
        {
            return Err(FetchError::TooLarge);
        }
        let mut body = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        loop {
            if started.elapsed() > Duration::from_secs(12) {
                return Err(FetchError::Timeout);
            }
            let mut read = 0u32;
            unsafe {
                WinHttpReadData(
                    request.0,
                    chunk.as_mut_ptr() as *mut c_void,
                    chunk.len() as u32,
                    &mut read,
                )
            }
            .map_err(|_| FetchError::Network)?;
            if read == 0 {
                break;
            }
            let read = read as usize;
            if body.len() + read > limit {
                return Err(FetchError::TooLarge);
            }
            body.extend_from_slice(&chunk[..read]);
        }
        Ok(Reply { status, location: None, body })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct Fake {
        answers: VecDeque<Result<Reply, FetchError>>,
        asked: Vec<String>,
    }

    impl Fake {
        fn new(answers: impl IntoIterator<Item = Result<Reply, FetchError>>) -> Self {
            Self { answers: answers.into_iter().collect(), asked: Vec::new() }
        }
    }

    impl Fetch for Fake {
        fn get(&mut self, url: &str, _limit: usize) -> Result<Reply, FetchError> {
            self.asked.push(url.to_string());
            self.answers.pop_front().unwrap_or(Err(FetchError::Network))
        }
    }

    fn origin() -> SiteOrigin {
        SiteOrigin::parse("https://Example.COM:443/private?q=pw#part").unwrap()
    }

    #[test]
    fn an_origin_keeps_only_scheme_normalized_host_and_effective_port() {
        let o = origin();
        assert_eq!(o.host, "example.com");
        assert_eq!(o.effective_port(), 443);
        assert_eq!(o.key(), "https://example.com:443");
        assert_eq!(o.root_url(), "https://example.com/");
        assert_eq!(SiteOrigin::parse("https://example.com:443/"), Some(o));
        assert_ne!(SiteOrigin::parse("http://example.com/").unwrap(), origin());
        assert_ne!(SiteOrigin::parse("https://example.com:8443/").unwrap(), origin());
        assert_ne!(SiteOrigin::parse("https://www.example.com/").unwrap(), origin());
        assert!(SiteOrigin::parse("ftp://example.com/").is_none());
        assert!(SiteOrigin::parse("https://example.com:0/").is_none());
        assert!(SiteOrigin::parse("https://example.com:99999/").is_none());
        assert!(SiteOrigin::parse("https://-bad.example/").is_none());
    }

    #[test]
    fn credentials_and_paths_never_appear_in_the_cache_name() {
        let a = SiteOrigin::parse("https://alice:pw@example.com/private/chat?token=abc").unwrap();
        let b = origin();
        assert_eq!(a, b);
        assert_eq!(cache_file_name(&a), cache_file_name(&b));
        let name = cache_file_name(&a);
        assert!(is_cache_name(&name));
        assert!(!name.contains("example"));
        assert!(!name.contains("alice"));
        assert!(!name.contains("token"));
    }

    #[test]
    fn a_unicode_link_keeps_its_origin_for_an_icon_request() {
        let origin = SiteOrigin::parse_link("https://example.com/助手?语言=中文").unwrap();
        assert_eq!(origin.key(), "https://example.com:443");
        assert_eq!(origin.root_url(), "https://example.com/");
        assert!(SiteOrigin::parse("https://example.com/助手?语言=中文").is_none());
    }

    #[test]
    fn html_icon_declarations_are_read_and_same_origin_is_required() {
        let html = r#"<html><head>
            <link rel="stylesheet" href="/style.css">
            <LINK href='/assets/a.png?x=1&amp;y=2' rel="shortcut icon">
            <link rel="icon" href="https://evil.example/a.ico">
            <link rel="mask-icon" href="/mask.svg">
        </head></html>"#;
        assert_eq!(declared_icons(html), vec!["/assets/a.png?x=1&y=2", "https://evil.example/a.ico"]);
        let o = origin();
        assert_eq!(origin_of_reference(&o, "/assets/a.png?x=1&y=2").as_deref(), Some("https://example.com/assets/a.png?x=1&y=2"));
        assert_eq!(origin_of_reference(&o, "a.png").as_deref(), Some("https://example.com/a.png"));
        assert_eq!(origin_of_reference(&o, "https://example.com:443/x").as_deref(), Some("https://example.com/x"));
        assert_eq!(origin_of_reference(&o, "https://evil.example/a.ico"), None);
        assert_eq!(origin_of_reference(&o, "//evil.example/a.ico"), None);
        assert_eq!(origin_of_reference(&o, "http://example.com/a.ico"), None);
        assert_eq!(origin_of_reference(&o, "javascript:alert(1)"), None);
        assert_eq!(
            origin_of_redirect(&o, "https://example.com/assets/a.ico", "next.png").as_deref(),
            Some("https://example.com/assets/next.png")
        );
        assert_eq!(
            origin_of_redirect(&o, "https://example.com/assets/a.ico?v=1", "?v=2").as_deref(),
            Some("https://example.com/assets/a.ico?v=2")
        );
        assert_eq!(origin_of_redirect(&o, "https://example.com/assets/a.ico", "https://evil.example/x"), None);
    }

    #[test]
    fn closed_switch_makes_no_request_at_all() {
        let mut fake = Fake::new([]);
        let got = fetch_site_icon(&origin(), &mut fake, || false, |_| Some(()));
        assert!(got.is_none());
        assert!(fake.asked.is_empty());
    }

    #[test]
    fn a_same_origin_favicon_is_used_without_reading_the_page() {
        let mut fake = Fake::new([Ok(Reply::ok(b"ico".to_vec()))]);
        let got = fetch_site_icon(&origin(), &mut fake, || true, |b| (b == b"ico").then_some(7)).unwrap();
        assert_eq!(got.value, 7);
        assert_eq!(fake.asked, vec!["https://example.com/favicon.ico"]);
    }

    #[test]
    fn a_broken_favicon_falls_back_to_a_declared_same_origin_icon() {
        let page = br#"<link rel="icon" href="/assets/ok.png">"#;
        let mut fake = Fake::new([
            Ok(Reply::ok(b"broken".to_vec())),
            Ok(Reply::ok(page.to_vec())),
            Ok(Reply::ok(b"png".to_vec())),
        ]);
        let got = fetch_site_icon(&origin(), &mut fake, || true, |b| (b == b"png").then_some(1)).unwrap();
        assert_eq!(got.value, 1);
        assert_eq!(
            fake.asked,
            vec!["https://example.com/favicon.ico", "https://example.com/", "https://example.com/assets/ok.png"]
        );
    }

    #[test]
    fn cross_site_redirect_and_declared_icon_are_never_requested() {
        let page = br#"<link rel="icon" href="https://evil.example/a.png"><link rel="icon" href="/ok.png">"#;
        let mut fake = Fake::new([
            Ok(Reply::redirect(302, "https://evil.example/a.ico")),
            Ok(Reply::ok(page.to_vec())),
            Ok(Reply::ok(b"ok".to_vec())),
        ]);
        let got = fetch_site_icon(&origin(), &mut fake, || true, |b| (b == b"ok").then_some(())).unwrap();
        assert!(got.bytes == b"ok");
        assert_eq!(
            fake.asked,
            vec!["https://example.com/favicon.ico", "https://example.com/", "https://example.com/ok.png"]
        );
        assert!(!fake.asked.iter().any(|url| url.contains("evil")));
    }

    #[test]
    fn same_origin_redirect_is_followed_but_a_loop_stops() {
        let mut fake = Fake::new([
            Ok(Reply::redirect(301, "/one.ico")),
            Ok(Reply::redirect(302, "two.ico")),
            Ok(Reply::ok(b"x".to_vec())),
        ]);
        let got = fetch_site_icon(&origin(), &mut fake, || true, |_| Some(())).unwrap();
        assert_eq!(got.bytes, b"x");
        assert_eq!(fake.asked.len(), 3);

        let mut looped = Fake::new(std::iter::repeat_n(Ok(Reply::redirect(302, "/again")), 8));
        assert!(fetch_site_icon(&origin(), &mut looped, || true, |_| Some(())).is_none());
        assert_eq!(
            looped.asked.len(),
            2 * (1 + MAX_REDIRECTS),
            "bounded redirects for the icon and then the page fallback"
        );
    }

    #[test]
    fn timeout_offline_and_corrupt_images_fall_back_without_panicking() {
        let mut timeout = Fake::new([
            Err(FetchError::Timeout),
            Ok(Reply::ok(b"<link rel=icon href=/a.png>".to_vec())),
            Err(FetchError::Timeout),
        ]);
        assert!(fetch_site_icon(&origin(), &mut timeout, || true, |_| Some(())).is_none());

        let mut offline = Fake::new([Err(FetchError::Network), Err(FetchError::Network)]);
        assert!(fetch_site_icon(&origin(), &mut offline, || true, |_| Some(())).is_none());
        assert_eq!(offline.asked.len(), 2);

        let mut corrupt = Fake::new([
            Ok(Reply::ok(b"not an image".to_vec())),
            Ok(Reply::ok(b"<link rel=icon href=/good.ico>".to_vec())),
            Ok(Reply::ok(b"good".to_vec())),
        ]);
        assert!(fetch_site_icon(&origin(), &mut corrupt, || true, |b| (b == b"good").then_some(())).is_some());
    }

    #[test]
    fn closing_the_switch_between_requests_stops_the_next_one() {
        let count = std::cell::Cell::new(0);
        let mut fake = Fake::new([Ok(Reply::ok(b"broken".to_vec())), Ok(Reply::ok(b"page".to_vec()))]);
        let got = fetch_site_icon(&origin(), &mut fake, || {
            let n = count.get();
            count.set(n + 1);
            n == 0
        }, |_| None::<()>);
        assert!(got.is_none());
        assert_eq!(fake.asked.len(), 1);
    }

    #[test]
    fn failed_lookups_wait_before_retrying() {
        let now = Instant::now();
        assert!(should_retry(now, None));
        assert!(!should_retry(now, Some(now)));
        assert!(!should_retry(now + Duration::from_secs(299), Some(now)));
        assert!(should_retry(now + RETRY_AFTER, Some(now)));
    }

    #[test]
    fn cache_eviction_is_bounded_and_clearing_leaves_unrelated_files_alone() {
        let dir = std::env::temp_dir().join(format!("pixelperch-favicon-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for i in 0..5 {
            let name = format!("{i:032x}.favicon");
            std::fs::write(dir.join(name), [i as u8; 10]).unwrap();
            std::thread::sleep(Duration::from_millis(5));
        }
        std::fs::write(dir.join("keep.txt"), b"user").unwrap();
        evict_cache(&dir, 3, 1_000);
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().to_string()).collect();
        assert_eq!(left.iter().filter(|n| is_cache_name(n)).count(), 3);
        assert!(dir.join("keep.txt").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_cached_icon_is_a_hit_and_keeps_the_same_source_bytes() {
        let dir = std::env::temp_dir().join(format!("pixelperch-favicon-hit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let origin = origin();
        assert!(read_cache_at(&dir, &origin).is_none());
        assert!(write_cache_at(&dir, &origin, b"decoded-source-bytes"));
        assert_eq!(read_cache_at(&dir, &origin).as_deref(), Some(&b"decoded-source-bytes"[..]));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no pasted path or credentials creates extra files");
        assert!(!write_cache_at(&dir, &origin, &[]));
        assert_eq!(read_cache_at(&dir, &origin).as_deref(), Some(&b"decoded-source-bytes"[..]));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn clearing_cache_waits_for_a_write_and_removes_its_file() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc;

        let dir = std::env::temp_dir().join(format!("pixelperch-favicon-clear-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let origin = origin();
        let path = dir.join(cache_file_name(&origin));
        let write_dir = dir.clone();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let writer = std::thread::spawn(move || {
            let _guard = cache_io();
            entered_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            assert!(write_cache_at_locked(&write_dir, &origin, b"icon"));
        });
        entered_rx.recv().unwrap();
        let cleared = Arc::new(AtomicBool::new(false));
        let done = cleared.clone();
        let clear_dir = dir.clone();
        let clearer = std::thread::spawn(move || {
            clear_cache_at(&clear_dir);
            done.store(true, Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(20));
        assert!(!cleared.load(Ordering::SeqCst), "clear waits while the writer owns the cache");
        release_tx.send(()).unwrap();
        writer.join().unwrap();
        clearer.join().unwrap();
        assert!(cleared.load(Ordering::SeqCst));
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_cancelled_write_does_not_create_a_cache_file() {
        let dir = std::env::temp_dir().join(format!("pixelperch-favicon-cancelled-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let origin = origin();
        assert!(!write_cache_if_at(&dir, &origin, b"icon", || false));
        assert!(!dir.join(cache_file_name(&origin)).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn real_winhttp_initializes_and_does_not_follow_redirects() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request).unwrap();
            stream
                .write_all(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:9/\r\nSet-Cookie: kept=no\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
        });
        let mut fetcher = WinHttpFetcher::new().expect("WinHTTP should initialize");
        let reply = fetcher.get(&format!("http://{addr}/start"), 1024).unwrap();
        server.join().unwrap();
        assert_eq!(reply.status, 302);
        assert_eq!(reply.location.as_deref(), Some("http://127.0.0.1:9/"));
    }
}
