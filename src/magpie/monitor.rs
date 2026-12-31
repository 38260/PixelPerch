//! Shared UI-thread state for the Codex quota tab and closed-island component.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};

use super::{CodexQuota, Trouble};
use crate::events::{AppEvent, EventSender};
use crate::i18n::trf;
use crate::log;

const REFRESH: Duration = Duration::from_secs(60);
const RETRY_FIRST: Duration = Duration::from_secs(10);
const RETRY_MAX: Duration = Duration::from_secs(60);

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
    failures: u32,
    state: QuotaState,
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
            failures: 0,
            state: QuotaState::Disabled,
        }
    }
}

thread_local! {
    static MONITOR: RefCell<Monitor> = RefCell::new(Monitor::default());
}

fn retry_delay(failures: u32) -> Duration {
    match failures {
        0 | 1 => RETRY_FIRST,
        2 => Duration::from_secs(20),
        3 => Duration::from_secs(40),
        _ => RETRY_MAX,
    }
}

fn automatic_due(last_request: Option<Instant>, now: Instant, state: &QuotaState, failures: u32) -> bool {
    let Some(last) = last_request else { return true };
    let elapsed = now.saturating_duration_since(last);
    match state {
        QuotaState::Ready(_) => elapsed >= REFRESH,
        QuotaState::Error(_) => elapsed >= retry_delay(failures),
        QuotaState::Loading | QuotaState::Disabled => false,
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

impl Monitor {
    fn active(&self) -> bool {
        self.enabled && (self.tab_open || self.component_enabled)
    }

    fn refresh(&mut self, tx: &EventSender, manual: bool) -> bool {
        if self.waiting || !self.enabled || (!manual && !automatic_due(self.last_request, Instant::now(), &self.state, self.failures)) {
            return false;
        }
        self.waiting = true;
        self.last_request = Some(Instant::now());
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.state = QuotaState::Loading;
        let tx = tx.clone();
        let spawned = std::thread::Builder::new().name("magpie-quota".into()).spawn(move || {
            let result = super::fetch();
            tx.send(AppEvent::CodexQuota { generation, result });
        });
        if let Err(e) = spawned {
            log::debug(&format!("magpie quota thread failed: {e}"));
            self.waiting = false;
            self.failures = self.failures.saturating_add(1);
            self.state = QuotaState::Error(Trouble::Unreachable);
        }
        true
    }

    fn configure(&mut self, enabled: bool, component: bool, tx: &EventSender) {
        let was_active = self.active();
        self.enabled = enabled;
        self.component_enabled = component;
        if !enabled {
            self.generation = self.generation.wrapping_add(1);
            self.waiting = false;
            self.last_request = None;
            self.failures = 0;
            self.state = QuotaState::Disabled;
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
        if self.active() && !self.waiting && automatic_due(self.last_request, Instant::now(), &self.state, self.failures) {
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
        if !self.enabled {
            self.state = QuotaState::Disabled;
        } else {
            self.state = match result {
                Ok(quota) => {
                    self.failures = 0;
                    QuotaState::Ready(quota)
                }
                Err(trouble) => {
                    self.failures = self.failures.saturating_add(1);
                    QuotaState::Error(trouble)
                }
            };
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
    fn automatic_refresh_stays_rate_limited_when_the_page_is_reopened() {
        let now = Instant::now();
        let state = QuotaState::Ready(CodexQuota { remaining_percent: 78.0, resets_at: Utc::now(), read_at: None });
        assert!(!automatic_due(Some(now), now + Duration::from_secs(59), &state, 0));
        assert!(automatic_due(Some(now), now + REFRESH, &state, 0));
        let mut monitor = Monitor { tab_open: true, enabled: true, last_request: Some(now), state, ..Monitor::default() };
        monitor.tab_open = false;
        monitor.tab_open = true;
        assert!(!automatic_due(monitor.last_request, now + Duration::from_secs(10), &monitor.state, monitor.failures));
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
        assert!(!automatic_due(Some(now), now + Duration::from_secs(9), &error, 1));
        assert!(automatic_due(Some(now), now + Duration::from_secs(10), &error, 1));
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
        assert!(matches!(monitor.state, QuotaState::Ready(ref quota) if quota.remaining_percent == 40.0));
    }

    #[test]
    fn a_collapsed_component_keeps_the_monitor_active_without_the_codex_tab() {
        let monitor = Monitor { enabled: true, component_enabled: true, ..Monitor::default() };
        assert!(monitor.active());
        assert!(!Monitor { enabled: false, component_enabled: true, ..Monitor::default() }.active());
        assert!(!Monitor { enabled: true, ..Monitor::default() }.active());
    }
}
