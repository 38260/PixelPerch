//! Shared UI-thread state for the Codex quota tab and closed-island component.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};
use serde::{Deserialize, Serialize};

use super::{CodexQuota, Trouble};
use crate::events::{AppEvent, EventSender};
use crate::i18n::trf;
use crate::log;

const CACHE_TTL: Duration = Duration::from_secs(5 * 60 * 60);
const RETRY_FIRST: Duration = Duration::from_secs(10);
const RETRY_MAX: Duration = Duration::from_secs(60);
const CACHE_FILE: &str = "codex-quota-cache.json";

#[derive(Clone, Debug, PartialEq)]
pub enum QuotaState {
    Disabled,
    Loading,
    Ready(CodexQuota),
    Error(Trouble),
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuotaView {
    pub state: QuotaState,
    pub enabled: bool,
    pub waiting: bool,
}

struct Monitor {
    enabled: bool,
    tab_open: bool,
    component_enabled: bool,
    waiting: bool,
    generation: u64,
    last_request: Option<Instant>,
    cache_until: Option<Instant>,
    failures: u32,
    state: QuotaState,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
struct SavedQuota {
    remaining_percent: f32,
    resets_ms: i64,
    read_ms: Option<i64>,
    expires_ms: i64,
}

impl Default for Monitor {
    fn default() -> Self {
        Self {
            enabled: false,
            tab_open: false,
            component_enabled: false,
            waiting: false,
            generation: 0,
            last_request: None,
            cache_until: None,
            failures: 0,
            state: QuotaState::Disabled,
        }
    }
}

thread_local! {
    static MONITOR: RefCell<Monitor> = RefCell::new(Monitor::initial());
}

fn retry_delay(failures: u32) -> Duration {
    match failures {
        0 | 1 => RETRY_FIRST,
        2 => Duration::from_secs(20),
        3 => Duration::from_secs(40),
        _ => RETRY_MAX,
    }
}

fn cache_duration(now_utc: DateTime<Utc>, resets_at: DateTime<Utc>) -> Duration {
    if resets_at <= now_utc {
        return Duration::ZERO;
    }
    let until_reset = (resets_at - now_utc).to_std().unwrap_or(Duration::ZERO);
    CACHE_TTL.min(until_reset)
}

fn cache_deadline(now: Instant, now_utc: DateTime<Utc>, resets_at: DateTime<Utc>) -> Instant {
    now + cache_duration(now_utc, resets_at)
}

fn automatic_due(
    last_request: Option<Instant>,
    cache_until: Option<Instant>,
    now: Instant,
    state: &QuotaState,
    failures: u32,
) -> bool {
    match state {
        QuotaState::Ready(_) => cache_until.map_or_else(
            || last_request.is_none_or(|last| now.saturating_duration_since(last) >= CACHE_TTL),
            |until| now >= until,
        ),
        QuotaState::Error(_) => last_request.is_none_or(|last| now.saturating_duration_since(last) >= retry_delay(failures)),
        // Enabled but not yet active starts in Disabled. The first activation
        // must still be allowed to start a request; `refresh` itself refuses
        // requests while the integration is actually disabled.
        QuotaState::Disabled => true,
        QuotaState::Loading => false,
    }
}

pub fn minutes_left(now: DateTime<Utc>, reset: DateTime<Utc>) -> i64 {
    let seconds = (reset - now).num_seconds();
    if seconds <= 0 { 0 } else { (seconds + 59) / 60 }
}

pub fn duration_text(minutes: i64) -> String {
    let hours = minutes / 60;
    let mins = minutes % 60;
    if hours > 0 {
        trf("{} h {} min", &[&hours, &mins])
    } else {
        trf("{} min", &[&minutes.max(1)])
    }
}

pub fn time_of(reset: DateTime<Utc>) -> String {
    reset.with_timezone(&Local).format("%H:%M").to_string()
}

pub fn reset_datetime(reset: DateTime<Utc>) -> String {
    reset.with_timezone(&Local).format("%m-%d %H:%M").to_string()
}

fn cache_path() -> PathBuf {
    crate::config::data_dir().join(CACHE_FILE)
}

fn saved_from_quota(quota: &CodexQuota, now_utc: DateTime<Utc>) -> SavedQuota {
    let duration = cache_duration(now_utc, quota.resets_at);
    SavedQuota {
        remaining_percent: quota.remaining_percent,
        resets_ms: quota.resets_at.timestamp_millis(),
        read_ms: quota.read_at.map(|read| read.timestamp_millis()),
        expires_ms: now_utc.timestamp_millis() + duration.as_millis() as i64,
    }
}

fn restore_saved(saved: SavedQuota, now_ms: i64) -> Option<(CodexQuota, Duration)> {
    if !saved.remaining_percent.is_finite()
        || !(0.0..=100.0).contains(&saved.remaining_percent)
        || saved.resets_ms <= now_ms
        || saved.expires_ms <= now_ms
    {
        return None;
    }
    let resets_at = DateTime::<Utc>::from_timestamp_millis(saved.resets_ms)?;
    let read_at = saved.read_ms.and_then(DateTime::<Utc>::from_timestamp_millis);
    Some((
        CodexQuota { remaining_percent: saved.remaining_percent, resets_at, read_at },
        Duration::from_millis((saved.expires_ms - now_ms) as u64),
    ))
}

fn read_saved_at(path: &Path, now_ms: i64) -> Option<(CodexQuota, Duration)> {
    let bytes = crate::kept::read(path).ok()?;
    let saved: SavedQuota = match serde_json::from_slice(&bytes) {
        Ok(saved) => saved,
        Err(_) => {
            let _ = std::fs::remove_file(path);
            return None;
        }
    };
    let restored = restore_saved(saved, now_ms);
    if restored.is_none() {
        let _ = std::fs::remove_file(path);
    }
    restored
}

fn write_saved_at(path: &Path, quota: &CodexQuota, now_utc: DateTime<Utc>) -> bool {
    crate::kept::save(path, &saved_from_quota(quota, now_utc)).is_ok()
}

#[cfg(not(test))]
fn load_cache() -> Option<(CodexQuota, Duration)> {
    read_saved_at(&cache_path(), Utc::now().timestamp_millis())
}

#[cfg(test)]
fn load_cache() -> Option<(CodexQuota, Duration)> {
    None
}

#[cfg(not(test))]
fn clear_cache_file() {
    let _ = std::fs::remove_file(cache_path());
}

impl Monitor {
    fn from_cache(saved: Option<(CodexQuota, Duration)>, now: Instant) -> Self {
        let mut monitor = Self::default();
        if let Some((quota, remaining)) = saved {
            monitor.state = QuotaState::Ready(quota);
            monitor.cache_until = Some(now + remaining);
        }
        monitor
    }

    fn initial() -> Self {
        Self::from_cache(load_cache(), Instant::now())
    }

    fn active(&self) -> bool {
        self.enabled && (self.tab_open || self.component_enabled)
    }

    fn refresh(&mut self, tx: &EventSender, manual: bool) -> bool {
        if self.waiting
            || !self.enabled
            || (!manual
                && !automatic_due(
                    self.last_request,
                    self.cache_until,
                    Instant::now(),
                    &self.state,
                    self.failures,
                ))
        {
            return false;
        }
        self.waiting = true;
        self.last_request = Some(Instant::now());
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.state = QuotaState::Loading;
        self.cache_until = None;
        let tx = tx.clone();
        let spawned = std::thread::Builder::new().name("magpie-quota".into()).spawn(move || {
            let result = super::fetch();
            tx.send(AppEvent::CodexQuota { generation, result });
        });
        if let Err(e) = spawned {
            log::debug(&format!("magpie quota thread failed: {e}"));
            self.record_failure(Trouble::Unreachable);
        }
        true
    }

    fn record_failure(&mut self, trouble: Trouble) {
        self.waiting = false;
        self.failures = self.failures.saturating_add(1);
        self.cache_until = None;
        #[cfg(not(test))]
        clear_cache_file();
        self.state = QuotaState::Error(trouble);
    }

    fn configure(&mut self, enabled: bool, component: bool, tx: &EventSender) {
        let was_active = self.active();
        self.enabled = enabled;
        self.component_enabled = component;
        if !enabled {
            self.generation = self.generation.wrapping_add(1);
            self.waiting = false;
            self.last_request = None;
            self.cache_until = None;
            self.failures = 0;
            self.state = QuotaState::Disabled;
            #[cfg(not(test))]
            clear_cache_file();
        } else if self.active() && !was_active {
            self.refresh(tx, false);
        }
    }

    fn set_tab_open(&mut self, open: bool, tx: &EventSender) {
        let was_active = self.active();
        self.tab_open = open;
        if self.active() && !was_active {
            self.refresh(tx, false);
        }
    }

    fn tick(&mut self, tx: &EventSender) -> bool {
        if self.active()
            && !self.waiting
            && automatic_due(
                self.last_request,
                self.cache_until,
                Instant::now(),
                &self.state,
                self.failures,
            )
        {
            self.refresh(tx, false)
        } else {
            false
        }
    }

    fn accept(&mut self, generation: u64, result: Result<CodexQuota, Trouble>) -> bool {
        if generation != self.generation {
            return false;
        }
        self.waiting = false;
        self.cache_until = None;
        if !self.enabled {
            self.state = QuotaState::Disabled;
        } else {
            match result {
                Ok(quota) => {
                    let now_utc = Utc::now();
                    if quota.resets_at <= now_utc {
                        self.record_failure(Trouble::BadResponse);
                        return true;
                    }
                    self.failures = 0;
                    self.cache_until = Some(cache_deadline(Instant::now(), now_utc, quota.resets_at));
                    #[cfg(not(test))]
                    if !write_saved_at(&cache_path(), &quota, now_utc) {
                        log::debug("magpie quota cache could not be saved");
                    }
                    self.state = QuotaState::Ready(quota);
                }
                Err(trouble) => self.record_failure(trouble),
            }
        }
        true
    }
}

pub fn configure(enabled: bool, component: bool, tx: &EventSender) {
    MONITOR.with_borrow_mut(|monitor| monitor.configure(enabled, component, tx));
}

pub fn set_tab_open(open: bool, tx: &EventSender) {
    MONITOR.with_borrow_mut(|monitor| monitor.set_tab_open(open, tx));
}

pub fn refresh(tx: &EventSender, manual: bool) -> bool {
    MONITOR.with_borrow_mut(|monitor| monitor.refresh(tx, manual))
}

pub fn tick(tx: &EventSender) -> bool {
    MONITOR.with_borrow_mut(|monitor| monitor.tick(tx))
}

pub fn accept(generation: u64, result: Result<CodexQuota, Trouble>) -> bool {
    MONITOR.with_borrow_mut(|monitor| monitor.accept(generation, result))
}

pub fn view() -> QuotaView {
    MONITOR.with_borrow(|monitor| QuotaView {
        state: monitor.state.clone(),
        enabled: monitor.enabled,
        waiting: monitor.waiting,
    })
}

pub fn tick_ms() -> Option<u32> {
    MONITOR.with_borrow(|monitor| (monitor.active() && !monitor.waiting).then_some(1000))
}

#[cfg(test)]
fn set_view_for_test(view: QuotaView) {
    MONITOR.with_borrow_mut(|monitor| {
        monitor.enabled = view.enabled;
        monitor.waiting = view.waiting;
        monitor.state = view.state;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_cache(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "pixelperch-{name}-{}-{}.json",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ))
    }

    #[test]
    fn minutes_round_up_and_expired_windows_are_zero() {
        let now = DateTime::parse_from_rfc3339("2026-12-31T07:00:00Z").unwrap().with_timezone(&Utc);
        assert_eq!(minutes_left(now, now + chrono::Duration::seconds(1)), 1);
        assert_eq!(minutes_left(now, now + chrono::Duration::seconds(60)), 1);
        assert_eq!(minutes_left(now, now + chrono::Duration::seconds(61)), 2);
        assert_eq!(minutes_left(now, now), 0);
        assert_eq!(minutes_left(now, now - chrono::Duration::seconds(1)), 0);
    }

    #[test]
    fn a_cached_quota_is_not_read_again_until_its_deadline() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(2 * 60 * 60);
        let state = QuotaState::Ready(CodexQuota { remaining_percent: 78.0, resets_at: Utc::now(), read_at: None });
        assert!(!automatic_due(Some(now), Some(deadline), now + Duration::from_secs(59), &state, 0));
        assert!(!automatic_due(Some(now), Some(deadline), deadline - Duration::from_secs(1), &state, 0));
        assert!(automatic_due(Some(now), Some(deadline), deadline, &state, 0));
        let mut monitor = Monitor {
            tab_open: true,
            enabled: true,
            last_request: Some(now),
            cache_until: Some(deadline),
            state,
            ..Monitor::default()
        };
        monitor.tab_open = false;
        monitor.tab_open = true;
        assert!(!automatic_due(
            monitor.last_request,
            monitor.cache_until,
            now + Duration::from_secs(10),
            &monitor.state,
            monitor.failures,
        ));
    }

    #[test]
    fn the_first_activation_is_due_even_though_the_monitor_starts_disabled() {
        let now = Instant::now();
        assert!(automatic_due(None, None, now, &QuotaState::Disabled, 0));
        assert!(automatic_due(
            Some(now),
            None,
            now + Duration::from_secs(1),
            &QuotaState::Disabled,
            0
        ));
        assert!(!automatic_due(None, None, now, &QuotaState::Loading, 0));
    }

    #[test]
    fn a_saved_quota_restores_the_monitor_state_and_deadline() {
        let now = Instant::now();
        let reset = Utc::now() + chrono::Duration::hours(3);
        let quota = CodexQuota { remaining_percent: 67.0, resets_at: reset, read_at: None };
        let monitor = Monitor::from_cache(Some((quota.clone(), Duration::from_secs(2 * 60 * 60))), now);
        assert_eq!(monitor.state, QuotaState::Ready(quota));
        assert_eq!(monitor.cache_until, Some(now + Duration::from_secs(2 * 60 * 60)));
        assert!(!automatic_due(None, monitor.cache_until, now + Duration::from_secs(60), &monitor.state, 0));
        assert!(automatic_due(
            None,
            monitor.cache_until,
            now + Duration::from_secs(2 * 60 * 60),
            &monitor.state,
            0
        ));
    }

    #[test]
    fn cache_deadline_is_capped_at_five_hours_and_the_reset_time() {
        let now = Instant::now();
        let now_utc = DateTime::parse_from_rfc3339("2026-12-31T10:00:00Z").unwrap().with_timezone(&Utc);
        let in_two = cache_deadline(now, now_utc, now_utc + chrono::Duration::hours(2));
        assert_eq!(in_two, now + Duration::from_secs(2 * 60 * 60));
        let in_eight = cache_deadline(now, now_utc, now_utc + chrono::Duration::hours(8));
        assert_eq!(in_eight, now + CACHE_TTL);
        let expired = cache_deadline(now, now_utc, now_utc - chrono::Duration::seconds(1));
        assert_eq!(expired, now);
    }

    #[test]
    fn an_expired_response_is_rejected_and_never_cached() {
        let mut monitor = Monitor {
            enabled: true,
            waiting: true,
            generation: 9,
            state: QuotaState::Ready(CodexQuota {
                remaining_percent: 77.0,
                resets_at: Utc::now() + chrono::Duration::hours(1),
                read_at: None,
            }),
            cache_until: Some(Instant::now() + Duration::from_secs(60)),
            ..Monitor::default()
        };
        let expired = CodexQuota {
            remaining_percent: 77.0,
            resets_at: Utc::now() - chrono::Duration::seconds(1),
            read_at: None,
        };
        assert!(monitor.accept(9, Ok(expired.clone())));
        assert!(!monitor.waiting);
        assert!(monitor.cache_until.is_none());
        assert_eq!(monitor.failures, 1);
        assert_eq!(monitor.state, QuotaState::Error(Trouble::BadResponse));
        let now_utc = Utc::now();
        assert_eq!(saved_from_quota(&expired, now_utc).expires_ms, now_utc.timestamp_millis());
        let now = Instant::now();
        assert!(!automatic_due(Some(now), None, now + Duration::from_secs(9), &monitor.state, monitor.failures));
        assert!(automatic_due(Some(now), None, now + Duration::from_secs(10), &monitor.state, monitor.failures));
    }

    #[test]
    fn a_saved_quota_round_trips_without_account_data() {
        let path = temp_cache("quota-round-trip");
        let now_utc = DateTime::parse_from_rfc3339("2026-12-31T10:00:00Z").unwrap().with_timezone(&Utc);
        let quota = CodexQuota {
            remaining_percent: 72.5,
            resets_at: now_utc + chrono::Duration::hours(3),
            read_at: Some(now_utc - chrono::Duration::seconds(5)),
        };
        assert!(write_saved_at(&path, &quota, now_utc));
        // Store builds seal the file for this Windows account; inspect the
        // decoded JSON so the privacy assertion holds in both editions.
        let bytes = crate::kept::read(&path).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("remaining_percent"));
        assert!(!text.to_ascii_lowercase().contains("email"));
        assert!(!text.to_ascii_lowercase().contains("token"));
        let (restored, remaining) =
            read_saved_at(&path, now_utc.timestamp_millis()).unwrap();
        assert_eq!(restored, quota);
        assert_eq!(remaining, Duration::from_secs(3 * 60 * 60));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn expired_saved_quota_is_removed_and_not_restored() {
        let path = temp_cache("quota-expired");
        let now_utc = DateTime::parse_from_rfc3339("2026-12-31T10:00:00Z").unwrap().with_timezone(&Utc);
        let quota = CodexQuota {
            remaining_percent: 50.0,
            resets_at: now_utc + chrono::Duration::hours(1),
            read_at: None,
        };
        assert!(write_saved_at(&path, &quota, now_utc));
        let after = now_utc + chrono::Duration::minutes(61);
        assert!(read_saved_at(&path, after.timestamp_millis()).is_none());
        assert!(!path.exists());
    }

    #[test]
    fn saved_cache_is_removed_when_the_quota_has_already_reset() {
        let path = temp_cache("quota-reset");
        let now_utc = DateTime::parse_from_rfc3339("2026-12-31T10:00:00Z").unwrap().with_timezone(&Utc);
        let quota = CodexQuota {
            remaining_percent: 80.0,
            resets_at: now_utc + chrono::Duration::hours(1),
            read_at: None,
        };
        assert!(write_saved_at(&path, &quota, now_utc));
        let after = now_utc + chrono::Duration::hours(1) + chrono::Duration::seconds(1);
        assert!(read_saved_at(&path, after.timestamp_millis()).is_none());
        assert!(!path.exists());
    }

    #[test]
    fn saved_cache_duration_is_capped_by_the_reset_time() {
        let now_utc = DateTime::parse_from_rfc3339("2026-12-31T10:00:00Z").unwrap().with_timezone(&Utc);
        let quota = CodexQuota {
            remaining_percent: 64.0,
            resets_at: now_utc + chrono::Duration::minutes(90),
            read_at: None,
        };
        let saved = saved_from_quota(&quota, now_utc);
        assert_eq!(saved.expires_ms - now_utc.timestamp_millis(), 90 * 60 * 1000);
        let restored = restore_saved(saved, now_utc.timestamp_millis()).unwrap();
        assert_eq!(restored.1, Duration::from_secs(90 * 60));
    }

    #[test]
    fn failed_requests_retry_with_a_bounded_backoff() {
        assert_eq!(retry_delay(1), Duration::from_secs(10));
        assert_eq!(retry_delay(2), Duration::from_secs(20));
        assert_eq!(retry_delay(3), Duration::from_secs(40));
        assert_eq!(retry_delay(4), RETRY_MAX);
        assert_eq!(retry_delay(100), RETRY_MAX);
        let now = Instant::now();
        let error = QuotaState::Error(Trouble::Unreachable);
        assert!(!automatic_due(Some(now), None, now + Duration::from_secs(9), &error, 1));
        assert!(automatic_due(Some(now), None, now + Duration::from_secs(10), &error, 1));
    }

    #[test]
    fn responses_from_an_older_generation_are_ignored() {
        let reset = Utc::now() + chrono::Duration::minutes(30);
        let current = CodexQuota { remaining_percent: 58.0, resets_at: reset, read_at: None };
        let mut monitor = Monitor {
            enabled: true,
            waiting: true,
            generation: 5,
            state: QuotaState::Ready(current.clone()),
            ..Monitor::default()
        };
        assert!(!monitor.accept(4, Err(Trouble::Unreachable)));
        assert!(monitor.waiting);
        assert_eq!(monitor.state, QuotaState::Ready(current));
        assert!(monitor.accept(5, Ok(CodexQuota { remaining_percent: 40.0, resets_at: reset, read_at: None })));
        assert!(!monitor.waiting);
        assert!(monitor.cache_until.is_some());
        assert!(matches!(monitor.state, QuotaState::Ready(ref quota) if quota.remaining_percent == 40.0));
    }

    #[test]
    fn an_error_discards_the_cache_until_a_later_success() {
        let reset = Utc::now() + chrono::Duration::hours(2);
        let mut monitor = Monitor { enabled: true, waiting: true, generation: 3, ..Monitor::default() };
        assert!(monitor.accept(3, Ok(CodexQuota { remaining_percent: 70.0, resets_at: reset, read_at: None })));
        assert!(monitor.cache_until.is_some());
        monitor.waiting = true;
        assert!(monitor.accept(3, Err(Trouble::Unreachable)));
        assert!(monitor.cache_until.is_none());
        assert_eq!(monitor.state, QuotaState::Error(Trouble::Unreachable));
    }

    #[test]
    fn a_worker_start_failure_discards_the_cache_like_a_request_failure() {
        let now = Instant::now();
        let mut monitor = Monitor {
            enabled: true,
            waiting: true,
            cache_until: Some(now + Duration::from_secs(60)),
            state: QuotaState::Ready(CodexQuota {
                remaining_percent: 70.0,
                resets_at: Utc::now() + chrono::Duration::hours(1),
                read_at: None,
            }),
            ..Monitor::default()
        };
        monitor.record_failure(Trouble::Unreachable);
        assert!(!monitor.waiting);
        assert!(monitor.cache_until.is_none());
        assert_eq!(monitor.failures, 1);
        assert_eq!(monitor.state, QuotaState::Error(Trouble::Unreachable));
    }

    #[test]
    fn a_collapsed_component_keeps_the_monitor_active_without_the_codex_tab() {
        let monitor = Monitor { enabled: true, component_enabled: true, ..Monitor::default() };
        assert!(monitor.active());
        assert!(!Monitor { enabled: false, component_enabled: true, ..Monitor::default() }.active());
        assert!(!Monitor { enabled: true, ..Monitor::default() }.active());
    }
}
