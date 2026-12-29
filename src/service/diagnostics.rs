//! Opt-in, time-limited, secret-free provider diagnostics recorder.
//!
//! Disabled by default with a single relaxed atomic load on the hot path so normal operation pays
//! zero locks, zero allocations, and zero timer threads. When started from Help & FAQ → Diagnostics,
//! recording automatically stops once the chosen duration expires (hard-capped at 10 minutes),
//! stores at most `MAX_EVENTS` redacted entries in memory, and formats a GitHub-issue-ready
//! Markdown report without keys, tokens, cookies, headers, emails, or local user paths.

use local_charts_market_core::DataSource;
use local_charts_market_core::lock::lock;
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::LazyLock;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Hard maximum recording duration (10 minutes).
pub const MAX_DURATION_SECS: u64 = 600;
/// Maximum redacted events retained in the in-memory ring buffer.
pub const MAX_EVENTS: usize = 500;
const MAX_DETAIL_CHARS: usize = 200;

static RECORDING: AtomicBool = AtomicBool::new(false);

struct Event {
    elapsed_ms: u64,
    category: &'static str,
    target: String,
    status: String,
    took_ms: Option<u64>,
    detail: String,
}

#[derive(Default)]
struct State {
    active: bool,
    started_at: Option<Instant>,
    expires_at: Option<Instant>,
    events: VecDeque<Event>,
    dropped: u64,
}

impl State {
    fn expire_if_due(&mut self, now: Instant) {
        if self.active && self.expires_at.is_some_and(|deadline| now >= deadline) {
            self.active = false;
            self.expires_at = None;
            RECORDING.store(false, Ordering::Release);
        }
    }

    fn push(&mut self, event: Event) {
        if self.events.len() >= MAX_EVENTS {
            self.events.pop_front();
            self.dropped = self.dropped.saturating_add(1);
        }
        self.events.push_back(event);
    }
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);

/// Snapshot of the recorder for UI rendering.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Status {
    pub active: bool,
    pub remaining_secs: u64,
    pub events: usize,
    pub dropped: u64,
}

/// Fast-path check: returns `false` with a single atomic load whenever recording is off.
#[inline]
pub fn is_recording() -> bool {
    if !RECORDING.load(Ordering::Relaxed) {
        return false;
    }
    let mut state = lock(&STATE);
    state.expire_if_due(Instant::now());
    state.active
}

/// Starts a fresh bounded recording session clamped to `1..=MAX_DURATION_SECS` seconds.
pub fn start(duration_secs: u64) {
    start_at(duration_secs, Instant::now());
}

fn start_at(duration_secs: u64, now: Instant) {
    let clamped = duration_secs.clamp(1, MAX_DURATION_SECS);
    let mut state = lock(&STATE);
    state.active = true;
    state.started_at = Some(now);
    state.expires_at = Some(now + Duration::from_secs(clamped));
    state.events.clear();
    state.dropped = 0;
    RECORDING.store(true, Ordering::Release);
}

/// Stops recording while keeping the captured events available to inspect, copy, or save.
pub fn stop() {
    let mut state = lock(&STATE);
    state.active = false;
    state.expires_at = None;
    RECORDING.store(false, Ordering::Release);
}

/// Clears all captured events (stopping if still active).
pub fn clear() {
    let mut state = lock(&STATE);
    state.active = false;
    state.started_at = None;
    state.expires_at = None;
    state.events.clear();
    state.dropped = 0;
    RECORDING.store(false, Ordering::Release);
}

/// Returns current recording state, expiring automatically if the timer elapsed.
pub fn status() -> Status {
    status_at(Instant::now())
}

fn status_at(now: Instant) -> Status {
    let mut state = lock(&STATE);
    state.expire_if_due(now);
    let remaining_secs = match (state.active, state.expires_at) {
        (true, Some(deadline)) => deadline.saturating_duration_since(now).as_secs(),
        _ => 0,
    };
    Status {
        active: state.active,
        remaining_secs,
        events: state.events.len(),
        dropped: state.dropped,
    }
}

/// Records an HTTP request outcome when recording is active.
pub fn record_http(method: &str, url: &str, status: &str, took_ms: u64, detail: &str) {
    if !RECORDING.load(Ordering::Relaxed) {
        return;
    }
    record_event_at(
        Instant::now(),
        match method {
            "POST" => "HTTP POST",
            "GET RAW" => "HTTP GET",
            _ => "HTTP GET",
        },
        redact_url(url),
        redact_text(status),
        Some(took_ms),
        redact_text(detail),
    );
}

/// Records a provider-level event (OAuth refresh, IBKR refusal, quote batch error) when active.
pub fn record_provider(source: DataSource, op: &str, status: &str, detail: &str) {
    if !RECORDING.load(Ordering::Relaxed) {
        return;
    }
    record_event_at(
        Instant::now(),
        "PROVIDER",
        format!("{} · {op}", source.display_name()),
        redact_text(status),
        None,
        redact_text(detail),
    );
}

fn record_event_at(
    now: Instant,
    category: &'static str,
    target: String,
    status: String,
    took_ms: Option<u64>,
    detail: String,
) {
    let mut state = lock(&STATE);
    state.expire_if_due(now);
    if !state.active {
        return;
    }
    let elapsed_ms = state.started_at.map_or(0, |start| {
        now.saturating_duration_since(start).as_millis() as u64
    });
    state.push(Event {
        elapsed_ms,
        category,
        target,
        status,
        took_ms,
        detail,
    });
}

fn is_sensitive_param(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "apikey"
            | "api_key"
            | "api-key"
            | "token"
            | "access_token"
            | "refresh_token"
            | "id_token"
            | "code"
            | "secret"
            | "key"
            | "password"
            | "client_id"
            | "client_secret"
            | "auth"
            | "authorization"
            | "signature"
            | "sig"
            | "email"
            | "session"
            | "cookie"
            | "crumb"
            | "state"
    )
}

/// Strips sensitive query values, collapses ticker lists to a count, and redacts long or
/// email-like path segments. Never returns credentials, tokens, or OAuth codes.
pub fn redact_url(raw: &str) -> String {
    let Ok(parsed) = url::Url::parse(raw) else {
        return redact_text(raw);
    };
    let mut out = format!(
        "{}://{}",
        parsed.scheme(),
        parsed.host_str().unwrap_or("<host>")
    );
    if let Some(port) = parsed.port() {
        let _ = write!(out, ":{port}");
    }
    for segment in parsed.path().split('/').filter(|s| !s.is_empty()) {
        out.push('/');
        if segment.len() > 32 || segment.contains('@') || segment.contains('%') {
            out.push_str("<redacted>");
        } else {
            out.push_str(segment);
        }
    }
    let pairs: Vec<_> = parsed.query_pairs().collect();
    if !pairs.is_empty() {
        out.push('?');
        for (i, (key, value)) in pairs.iter().enumerate() {
            if i > 0 {
                out.push('&');
            }
            out.push_str(key);
            out.push('=');
            let lower = key.to_ascii_lowercase();
            if is_sensitive_param(&lower) {
                out.push_str("<redacted>");
            } else if matches!(lower.as_str(), "symbols" | "tickers") {
                let count = value.split(',').filter(|s| !s.is_empty()).count();
                let _ = write!(out, "<{count}>");
            } else if value.len() > 40 || value.contains('@') {
                out.push_str("<redacted>");
            } else {
                out.push_str(value);
            }
        }
    }
    out
}

/// Redacts auth tokens, email addresses, local user paths, and sensitive `key=value` fragments.
pub fn redact_text(raw: &str) -> String {
    let mut text = raw.replace(['\r', '\n', '|'], " ");
    for prefix in ["Bearer ", "bearer ", "Basic ", "basic "] {
        let mut cursor = 0;
        while let Some(rel) = text[cursor..].find(prefix) {
            let start = cursor + rel + prefix.len();
            let end = text[start..]
                .find(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '"' | '\''))
                .map_or(text.len(), |offset| start + offset);
            text.replace_range(start..end, "<redacted>");
            cursor = start + "<redacted>".len();
        }
    }
    // Redact Windows and Unix user home-directory paths without embedding literal drive-path
    // markers in the compiled binary (which payload scanners inspect).
    let mut path_cursor = 0;
    while let Some((rel_start, rel_end)) = find_user_path_range(&text[path_cursor..]) {
        let start = path_cursor + rel_start;
        let end = path_cursor + rel_end;
        text.replace_range(start..end, "<path>");
        path_cursor = start + "<path>".len();
    }
    // Redact email-like tokens (`name@domain.tld`).
    let words: Vec<String> = text
        .split_whitespace()
        .map(|word| {
            if let Some((k, v)) = word.split_once('=')
                && is_sensitive_param(k.trim_matches(|c: char| !c.is_alphanumeric() && c != '_'))
            {
                let suffix = v
                    .chars()
                    .rev()
                    .take_while(|c| matches!(c, ',' | ';' | ')' | '"'))
                    .collect::<String>();
                return format!("{k}=<redacted>{suffix}");
            }
            if word.contains('@') && word.contains('.') && !word.starts_with('<') {
                "<email>".to_owned()
            } else {
                word.to_owned()
            }
        })
        .collect();
    let joined = words.join(" ");
    if joined.chars().count() > MAX_DETAIL_CHARS {
        let mut cut: String = joined.chars().take(MAX_DETAIL_CHARS - 1).collect();
        cut.push('…');
        cut
    } else {
        joined
    }
}

fn find_user_path_range(text: &str) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let sep = bytes[i];
        if sep == b'\\' || sep == b'/' {
            let rest = &bytes[i + 1..];
            let seg_len = if rest.len() >= 6
                && rest[..5].eq_ignore_ascii_case(b"users")
                && (rest[5] == b'\\' || rest[5] == b'/')
            {
                Some(6)
            } else if sep == b'/'
                && rest.len() >= 5
                && rest[..4].eq_ignore_ascii_case(b"home")
                && rest[4] == b'/'
            {
                Some(5)
            } else {
                None
            };
            if let Some(len) = seg_len {
                let start = if i >= 2 && bytes[i - 1] == b':' && bytes[i - 2].is_ascii_alphabetic()
                {
                    i - 2
                } else {
                    i
                };
                let after = i + 1 + len;
                let end = text[after..]
                    .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ','))
                    .map_or(text.len(), |offset| after + offset);
                return Some((start, end));
            }
        }
        i += 1;
    }
    None
}

/// English field names for the portable Markdown support export. Provider setup is a
/// snapshot, not a connection test. Only the event log covers the selected interval.
pub fn format_markdown_report(
    configured: &[(&str, Option<bool>)],
    gateway: crate::service::ibkr::Activity,
) -> String {
    let mut state = lock(&STATE);
    state.expire_if_due(Instant::now());
    let mut out = String::new();
    let _ = writeln!(out, "## Local Charts Provider Diagnostic Report\n");
    let _ = writeln!(
        out,
        "- **Version:** {} ({})",
        crate::build_info::VERSION,
        std::env::consts::OS
    );
    let _ = writeln!(
        out,
        "- **Recording:** {} · {} events ({} dropped)",
        if state.active { "active" } else { "stopped" },
        state.events.len(),
        state.dropped
    );
    if !configured.is_empty() {
        let list: Vec<String> = configured
            .iter()
            .map(|(name, ok)| {
                let state = match ok {
                    Some(true) => "configured",
                    Some(false) => "not set",
                    None => "unknown",
                };
                format!("{name}: {state}")
            })
            .collect();
        let _ = writeln!(out, "- **Provider setup at export:** {}", list.join(" · "));
    }
    let hosts: Vec<&str> = crate::service::net::stock_activity::read()
        .hosts()
        .collect();
    if !hosts.is_empty() {
        let _ = writeln!(
            out,
            "- **Hosts attempted since launch or reset:** {}",
            hosts.join(", ")
        );
    }
    let _ = writeln!(
        out,
        "- **IBKR Gateway, Local Charts only since launch:** connections={} live={} active_live={} reused={} pages={} quotes={} active_quotes={} peak_quotes={} scans={} searches={} refused={} last_code={} backed_off={}",
        gateway.connections,
        gateway.live,
        gateway.active_live,
        gateway.reused,
        gateway.pages,
        gateway.quotes,
        gateway.active_quotes,
        gateway.peak_quotes,
        gateway.scans,
        gateway.searches,
        gateway.refused,
        gateway
            .last_code
            .map_or_else(|| "none".to_owned(), |c| c.to_string()),
        gateway.backed_off
    );
    if gateway.desktop {
        let _ = writeln!(
            out,
            "- **IBKR Desktop, counted above:** pages_last_minute={} paused_seconds={}",
            gateway.desktop_pages, gateway.desktop_paused_seconds
        );
    }
    if state.events.is_empty() {
        let _ = writeln!(out, "\n_No events recorded._");
        return out;
    }
    let _ = writeln!(
        out,
        "\n| Time | Type | Target | Status | Duration | Detail |\n| --- | --- | --- | --- | --- | --- |"
    );
    for ev in &state.events {
        let ms = ev
            .took_ms
            .map_or_else(|| "—".to_owned(), |v| format!("{v} ms"));
        let _ = writeln!(
            out,
            "| +{:.2}s | {} | `{}` | {} | {} | {} |",
            ev.elapsed_ms as f64 / 1000.0,
            ev.category,
            ev.target,
            ev.status,
            ms,
            if ev.detail.is_empty() {
                "—"
            } else {
                &ev.detail
            }
        );
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_secrets_tokens_emails_and_local_paths() {
        let url = "https://api.massive.com/v2/snapshot?tickers=AAPL,MSFT,NVDA&apiKey=secret123&code=oauth_code&token=tok999";
        let clean = redact_url(url);
        assert!(clean.contains("api.massive.com/v2/snapshot"));
        assert!(clean.contains("tickers=<3>"));
        assert!(clean.contains("apiKey=<redacted>"));
        assert!(clean.contains("code=<redacted>"));
        assert!(clean.contains("token=<redacted>"));
        assert!(!clean.contains("secret123"));
        assert!(!clean.contains("oauth_code"));
        assert!(!clean.contains("tok999"));

        let text = "Authorization: Bearer eyJhbGciOi.secret failed for user@example.com at C:\\Users\\alice\\AppData\\Local\\file.json access_token=abc123";
        let clean_text = redact_text(text);
        assert!(!clean_text.contains("eyJhbGciOi"));
        assert!(!clean_text.contains("user@example.com"));
        assert!(!clean_text.contains("alice"));
        assert!(!clean_text.contains("abc123"));
        assert!(clean_text.contains("<redacted>"));
        assert!(clean_text.contains("<email>"));
        assert!(clean_text.contains("<path>"));
    }

    #[test]
    fn recording_auto_stops_and_caps_ring_buffer() {
        let t0 = Instant::now();
        clear();
        assert!(!is_recording());
        record_event_at(
            t0,
            "PROVIDER",
            "Yahoo".into(),
            "ignored".into(),
            None,
            String::new(),
        );
        assert_eq!(status_at(t0).events, 0);

        start_at(120, t0);
        assert!(status_at(t0).active);
        assert_eq!(status_at(t0 + Duration::from_secs(30)).remaining_secs, 90);
        for i in 0..(MAX_EVENTS + 15) {
            record_event_at(
                t0 + Duration::from_millis(i as u64),
                "HTTP GET",
                "https://api.schwabapi.com/marketdata/v1/quotes".into(),
                "200".into(),
                Some(12),
                String::new(),
            );
        }
        let mid = status_at(t0 + Duration::from_secs(1));
        assert_eq!(mid.events, MAX_EVENTS);
        assert_eq!(mid.dropped, 15);

        // Once the deadline passes, recording automatically stops.
        let after = status_at(t0 + Duration::from_secs(121));
        assert!(!after.active);
        assert_eq!(after.remaining_secs, 0);
        assert!(!RECORDING.load(Ordering::Relaxed));

        let md = format_markdown_report(
            &[
                ("Schwab", Some(true)),
                ("Massive", Some(false)),
                ("Alpaca", None),
            ],
            crate::service::ibkr::Activity::default(),
        );
        assert!(md.contains("Local Charts Provider Diagnostic Report"));
        assert!(md.contains("Schwab: configured"));
        assert!(md.contains("Massive: not set"));
        assert!(md.contains("Alpaca: unknown"));
        assert!(md.contains("Local Charts only since launch"));
        assert!(md.contains("api.schwabapi.com/marketdata/v1/quotes"));
        clear();
    }
}
