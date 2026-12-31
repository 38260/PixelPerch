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
const RADIUS: f32 = 16.0;
const TILE_ALPHA: u8 = 0x12;
const GLYPH_CODEX: char = '\u{E756}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodexAction {
    Refresh,
}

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
            state: State::Disabled,
        }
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
    let top = r.y + 80.0;
    let st = TextStyle { size: 18.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
    p.text(title, RectF { x: r.x + 18.0, y: top, w: r.w - 36.0, h: 28.0 }, &st);
    if let Some(sub) = sub {
        let sub_st = TextStyle { size: 12.5, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
        p.text(sub, RectF { x: r.x + 18.0, y: top + 32.0, w: r.w - 36.0, h: 20.0 }, &sub_st);
    }
}

impl CodexPanel {
    fn refresh(&mut self, ctx: &mut Ctx) {
        if self.waiting || !self.enabled {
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
            self.state = State::Error(Trouble::Unreachable);
        }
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
            self.refresh(ctx);
        } else {
            self.state = State::Disabled;
        }
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.open = false;
    }

    fn on_tick(&mut self, ctx: &mut Ctx) {
        if !self.open || !self.enabled || self.waiting || !matches!(self.state, State::Ready(_)) {
            return;
        }
        if self.last_request.is_none_or(|at| at.elapsed() >= REFRESH) {
            self.refresh(ctx);
        }
    }

    fn tick_ms(&self) -> Option<u32> {
        (self.open && self.enabled && matches!(self.state, State::Ready(_))).then_some(1000)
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
                let x = area.x + 20.0;
                let w = area.w - 40.0;
                p.text(&main, RectF { x, y: area.y + 64.0, w, h: 30.0 }, &style(21.0, 600, theme.text));
                p.text(&reset, RectF { x, y: area.y + 96.0, w, h: 18.0 }, &style(13.0, 400, theme.subtext));
                p.text(&used, RectF { x, y: area.y + 118.0, w, h: 17.0 }, &style(12.0, 400, theme.subtext));
                let bar = RectF { x, y: area.y + 143.0, w, h: 6.0 };
                p.round_rect(bar, 3.0, faint(theme.text, 0x18));
                let fill = RectF { w: w * (quota.used_percent.clamp(0.0, 100.0) / 100.0), ..bar };
                if fill.w > 0.0 {
                    p.round_rect(fill, 3.0, theme.accent);
                }
            }
        }
    }

    fn on_action(&mut self, action: &Action, ctx: &mut Ctx) -> bool {
        if matches!(action, Action::Codex(CodexAction::Refresh)) && self.enabled && !self.waiting {
            self.refresh(ctx);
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
                    self.state = State::Disabled;
                } else if !was && self.open {
                    self.refresh(ctx);
                }
                true
            }
            AppEvent::CodexQuota { generation, result } if *generation == self.generation => {
                self.waiting = false;
                if !self.enabled {
                    self.state = State::Disabled;
                } else {
                    self.state = match result {
                        Ok(q) => State::Ready(q.clone()),
                        Err(t) => State::Error(*t),
                    };
                }
                true
            }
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
}
