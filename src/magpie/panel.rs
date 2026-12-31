//! The Codex tab: the five-hour allowance Magpie read from Codex.

use std::time::{Duration, Instant};

use chrono::{DateTime, Local, Utc};

use super::{CodexQuota, Trouble};
use crate::config::{Rgba, Theme};
use crate::events::AppEvent;
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const REFRESH: Duration = Duration::from_secs(60);
const RETRY_FIRST: Duration = Duration::from_secs(10);
const RETRY_MAX: Duration = Duration::from_secs(60);
const RADIUS: f32 = 16.0;
const TILE_ALPHA: u8 = 0x12;
const GLYPH_CODEX: char = '\u{E756}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodexAction {
    Refresh,
}

#[derive(Debug, PartialEq)]
enum State {
    Disabled,
    Loading,
    Ready(CodexQuota),
    Error(Trouble),
}

pub struct CodexPanel {
    open: bool,
    enabled: bool,
    waiting: bool,
    generation: u64,
    last_request: Option<Instant>,
    failures: u32,
    state: State,
}

impl Default for CodexPanel {
    fn default() -> Self {
        Self {
            open: false,
            enabled: false,
            waiting: false,
            generation: 0,
            last_request: None,
            failures: 0,
            state: State::Disabled,
        }
    }
}

fn retry_delay(failures: u32) -> Duration {
    match failures {
        0 | 1 => RETRY_FIRST,
        2 => Duration::from_secs(20),
        3 => Duration::from_secs(40),
        _ => RETRY_MAX,
    }
}

fn automatic_due(last_request: Option<Instant>, now: Instant, state: &State, failures: u32) -> bool {
    let Some(last) = last_request else { return true };
    let elapsed = now.saturating_duration_since(last);
    match state {
        State::Ready(_) => elapsed >= REFRESH,
        State::Error(_) => elapsed >= retry_delay(failures),
        State::Loading | State::Disabled => false,
    }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn style(size: f32, weight: u16, color: Rgba) -> TextStyle {
    TextStyle { size, weight, color, ..TextStyle::default() }
}

/// Minutes left, rounded up so a fraction of a minute never reads as zero.
fn minutes_left(now: DateTime<Utc>, reset: DateTime<Utc>) -> i64 {
    let seconds = (reset - now).num_seconds();
    if seconds <= 0 { 0 } else { (seconds + 59) / 60 }
}

fn duration_text(minutes: i64) -> String {
    let hours = minutes / 60;
    let mins = minutes % 60;
    if hours > 0 {
        trf("{} h {} min", &[&hours, &mins])
    } else {
        trf("{} min", &[&minutes.max(1)])
    }
}

fn time_of(reset: DateTime<Utc>) -> String {
    reset.with_timezone(&Local).format("%H:%M").to_string()
}

fn refresh_button(p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
    let look = p.theme.clone();
    p.round_rect(r, 8.0, faint(look.text, 0x1C));
    let st = TextStyle { size: 12.0, weight: 600, color: look.text, align: Align::Center, ..TextStyle::default() };
    p.text(tr("Refresh"), r, &st);
    hits.push(HitRegion { rect: r, action: Action::Codex(CodexAction::Refresh), drag: false });
}

fn draw_message(p: &mut Painter, r: RectF, title: &str, sub: Option<&str>, theme: &Theme) {
    let top = r.y + if r.h < 160.0 { 48.0 } else { 80.0 };
    let st = TextStyle { size: 18.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
    p.text(title, RectF { x: r.x + 18.0, y: top, w: r.w - 36.0, h: 28.0 }, &st);
    if let Some(sub) = sub {
        let sub_st = TextStyle { size: 12.5, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
        p.text(sub, RectF { x: r.x + 18.0, y: top + 32.0, w: r.w - 36.0, h: 20.0 }, &sub_st);
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct ReadyLayout {
    main: RectF,
    reset: RectF,
    used: RectF,
    bar: RectF,
}

fn ready_layout(area: RectF) -> ReadyLayout {
    if area.h < 160.0 {
        ReadyLayout {
            main: RectF { x: area.x + 20.0, y: area.y + 54.0, w: area.w - 40.0, h: 24.0 },
            reset: RectF { x: area.x + 20.0, y: area.y + 79.0, w: area.w - 40.0, h: 15.0 },
            used: RectF { x: area.x + 20.0, y: area.y + 95.0, w: area.w - 40.0, h: 14.0 },
            bar: RectF { x: area.x + 20.0, y: area.y + 113.0, w: area.w - 40.0, h: 5.0 },
        }
    } else {
        ReadyLayout {
            main: RectF { x: area.x + 20.0, y: area.y + 64.0, w: area.w - 40.0, h: 30.0 },
            reset: RectF { x: area.x + 20.0, y: area.y + 96.0, w: area.w - 40.0, h: 18.0 },
            used: RectF { x: area.x + 20.0, y: area.y + 118.0, w: area.w - 40.0, h: 17.0 },
            bar: RectF { x: area.x + 20.0, y: area.y + 143.0, w: area.w - 40.0, h: 6.0 },
        }
    }
}

impl CodexPanel {
    fn refresh(&mut self, ctx: &mut Ctx, manual: bool) {
        if self.waiting || !self.enabled || (!manual && !automatic_due(self.last_request, Instant::now(), &self.state, self.failures)) {
            return;
        }
        self.waiting = true;
        self.last_request = Some(Instant::now());
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.state = State::Loading;
        let tx = ctx.tx.clone();
        let spawned = std::thread::Builder::new().name("magpie-quota".into()).spawn(move || {
            let result = super::fetch();
            tx.send(AppEvent::CodexQuota { generation, result });
        });
        if let Err(e) = spawned {
            log::debug(&format!("magpie quota thread failed: {e}"));
            self.waiting = false;
            self.failures = self.failures.saturating_add(1);
            self.state = State::Error(Trouble::Unreachable);
        }
    }

    fn refresh_automatic(&mut self, ctx: &mut Ctx) {
        self.refresh(ctx, false);
    }

    fn accept_quota(&mut self, generation: u64, result: Result<CodexQuota, Trouble>) -> bool {
        if generation != self.generation {
            return false;
        }
        self.waiting = false;
        if !self.enabled {
            self.state = State::Disabled;
        } else {
            self.state = match result {
                Ok(q) => {
                    self.failures = 0;
                    State::Ready(q)
                }
                Err(t) => {
                    self.failures = self.failures.saturating_add(1);
                    State::Error(t)
                }
            };
        }
        true
    }
}

impl Panel for CodexPanel {
    fn id(&self) -> PanelId {
        PanelId::Codex
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.open = true;
        self.enabled = ctx.cfg.magpie.enabled;
        if self.enabled {
            self.refresh_automatic(ctx);
        } else {
            self.state = State::Disabled;
        }
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.open = false;
    }

    fn on_tick(&mut self, ctx: &mut Ctx) {
        if !self.open || !self.enabled || self.waiting {
            return;
        }
        if automatic_due(self.last_request, Instant::now(), &self.state, self.failures) {
            self.refresh_automatic(ctx);
        }
    }

    fn tick_ms(&self) -> Option<u32> {
        (self.open && self.enabled && !self.waiting).then_some(1000)
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.round_rect(area, RADIUS, faint(theme.text, TILE_ALPHA));
        let icon = RectF { x: area.x + 18.0, y: area.y + 15.0, w: 28.0, h: 28.0 };
        p.icon(GLYPH_CODEX, icon, 18.0, theme.accent);
        p.text(tr("Codex"), RectF { x: area.x + 54.0, y: area.y + 12.0, w: 180.0, h: 24.0 }, &style(15.0, 600, theme.text));
        p.text(
            tr("5-hour quota"),
            RectF { x: area.x + 54.0, y: area.y + 32.0, w: 180.0, h: 17.0 },
            &style(11.5, 400, theme.subtext),
        );

        if self.enabled && !self.waiting && matches!(self.state, State::Ready(_) | State::Error(_)) {
            let button = RectF { x: area.x + area.w - 96.0, y: area.y + 16.0, w: 78.0, h: 28.0 };
            refresh_button(p, button, hits);
        }

        match &self.state {
            State::Disabled => {
                draw_message(p, area, tr("Magpie integration is off"), Some(tr("Turn it on in Settings, AI")), &theme);
            }
            State::Loading => {
                draw_message(p, area, tr("Reading Codex quota…"), None, &theme);
            }
            State::Error(trouble) => {
                let sub = match trouble {
                    Trouble::NoMagpie | Trouble::Unreachable => tr("Magpie isn't running"),
                    Trouble::NoCodex | Trouble::NoFiveHour => tr("No 5-hour Codex quota was found"),
                    _ => tr("Check Magpie's local gateway and refresh"),
                };
                draw_message(p, area, tr("Can't read the Codex quota from Magpie"), Some(sub), &theme);
            }
            State::Ready(quota) => {
                let now = Utc::now();
                let mins = minutes_left(now, quota.resets_at);
                let main = if mins > 0 {
                    trf("Resets in {}", &[&duration_text(mins)])
                } else {
                    tr("Reset time has passed").to_string()
                };
                let reset = trf("Reset at {}", &[&time_of(quota.resets_at)]);
                let percent = quota.used_percent.round() as i32;
                let used = trf("Used {}%", &[&percent]);
                let layout = ready_layout(area);
                let compact = area.h < 160.0;
                p.text(&main, layout.main, &style(if compact { 18.0 } else { 21.0 }, 600, theme.text));
                p.text(&reset, layout.reset, &style(if compact { 11.5 } else { 13.0 }, 400, theme.subtext));
                p.text(&used, layout.used, &style(if compact { 11.0 } else { 12.0 }, 400, theme.subtext));
                let bar = layout.bar;
                p.round_rect(bar, 3.0, faint(theme.text, 0x18));
                let fill = RectF { w: bar.w * (quota.used_percent.clamp(0.0, 100.0) / 100.0), ..bar };
                if fill.w > 0.0 {
                    p.round_rect(fill, 3.0, theme.accent);
                }
            }
        }
    }

    fn on_action(&mut self, action: &Action, ctx: &mut Ctx) -> bool {
        if matches!(action, Action::Codex(CodexAction::Refresh)) && self.enabled && !self.waiting {
            self.refresh(ctx, true);
            return true;
        }
        false
    }

    fn on_event(&mut self, event: &AppEvent, ctx: &mut Ctx) -> bool {
        match event {
            AppEvent::ConfigChanged => {
                let was = self.enabled;
                self.enabled = ctx.cfg.magpie.enabled;
                if !self.enabled {
                    self.generation = self.generation.wrapping_add(1);
                    self.waiting = false;
                    self.last_request = None;
                    self.failures = 0;
                    self.state = State::Disabled;
                } else if !was && self.open {
                    self.refresh_automatic(ctx);
                }
                true
            }
            AppEvent::CodexQuota { generation, result } => self.accept_quota(*generation, result.clone()),
            _ => false,
        }
    }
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
    fn the_codex_tab_draws_and_offers_refresh_when_ready() {
        let mut panel = CodexPanel::default();
        panel.enabled = true;
        panel.state = State::Ready(CodexQuota {
            used_percent: 22.0,
            resets_at: Utc::now() + chrono::Duration::minutes(90),
            read_at: None,
        });
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("codex-quota", 560, 202, |p| {
            panel.draw(p, RectF { x: 0.0, y: 0.0, w: 560.0, h: 202.0 }, &mut hits);
        });
        assert!(hits.iter().any(|h| matches!(h.action, Action::Codex(CodexAction::Refresh))));
    }

    #[test]
    fn automatic_refresh_stays_rate_limited_when_the_page_is_reopened() {
        let now = Instant::now();
        let state = State::Ready(CodexQuota {
            used_percent: 22.0,
            resets_at: Utc::now(),
            read_at: None,
        });
        assert!(!automatic_due(Some(now), now + Duration::from_secs(59), &state, 0));
        assert!(automatic_due(Some(now), now + REFRESH, &state, 0));
        let mut panel = CodexPanel {
            open: true,
            enabled: true,
            last_request: Some(now),
            state,
            ..CodexPanel::default()
        };
        panel.open = false;
        panel.open = true;
        assert!(!automatic_due(panel.last_request, now + Duration::from_secs(10), &panel.state, panel.failures));
    }

    #[test]
    fn failed_requests_retry_with_a_bounded_backoff() {
        assert_eq!(retry_delay(1), Duration::from_secs(10));
        assert_eq!(retry_delay(2), Duration::from_secs(20));
        assert_eq!(retry_delay(3), Duration::from_secs(40));
        assert_eq!(retry_delay(4), RETRY_MAX);
        assert_eq!(retry_delay(100), RETRY_MAX);
        let now = Instant::now();
        let error = State::Error(Trouble::Unreachable);
        assert!(!automatic_due(Some(now), now + Duration::from_secs(9), &error, 1));
        assert!(automatic_due(Some(now), now + Duration::from_secs(10), &error, 1));
        let panel = CodexPanel { open: true, enabled: true, last_request: Some(now), failures: 1, state: error, ..CodexPanel::default() };
        assert_eq!(panel.tick_ms(), Some(1000), "an error keeps polling so recovery needs no page change");
    }

    #[test]
    fn quota_details_and_progress_bar_fit_the_minimum_expanded_height() {
        let area = RectF { x: 0.0, y: 0.0, w: 560.0, h: 122.0 };
        let layout = ready_layout(area);
        for rect in [layout.main, layout.reset, layout.used, layout.bar] {
            assert!(rect.y >= area.y);
            assert!(rect.y + rect.h <= area.y + area.h + 0.01, "{rect:?}");
            assert!(rect.x >= area.x && rect.x + rect.w <= area.x + area.w);
        }
        assert!(layout.main.y + layout.main.h < layout.reset.y);
        assert!(layout.reset.y + layout.reset.h < layout.used.y);
        assert!(layout.used.y + layout.used.h < layout.bar.y);
        let mut panel = CodexPanel {
            enabled: true,
            state: State::Ready(CodexQuota {
                used_percent: 89.0,
                resets_at: Utc::now() + chrono::Duration::minutes(90),
                read_at: None,
            }),
            ..CodexPanel::default()
        };
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("codex-quota-min-height", 560, 122, |p| {
            panel.draw(p, area, &mut hits);
        });
        assert!(hits.iter().all(|hit| hit.rect.y + hit.rect.h <= area.h));
    }

    #[test]
    fn responses_from_an_older_generation_are_ignored() {
        let reset = Utc::now() + chrono::Duration::minutes(30);
        let current = CodexQuota { used_percent: 42.0, resets_at: reset, read_at: None };
        let mut panel = CodexPanel {
            enabled: true,
            waiting: true,
            generation: 5,
            state: State::Ready(current.clone()),
            ..CodexPanel::default()
        };
        assert!(!panel.accept_quota(4, Err(Trouble::Unreachable)));
        assert!(panel.waiting);
        assert_eq!(panel.state, State::Ready(current));
        assert!(panel.accept_quota(5, Ok(CodexQuota { used_percent: 60.0, resets_at: reset, read_at: None })));
        assert!(!panel.waiting);
        assert!(matches!(panel.state, State::Ready(ref quota) if quota.used_percent == 60.0));
    }
}
