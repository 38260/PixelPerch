//! The Codex tab: the five-hour allowance Magpie read from Codex.

use chrono::{DateTime, Local, Utc};

use super::Trouble;
use super::monitor::{self, QuotaState, QuotaView};
use crate::config::{Rgba, Theme};
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};

const RADIUS: f32 = 16.0;
const TILE_ALPHA: u8 = 0x12;
const GLYPH_CODEX: char = '\u{E756}';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodexAction {
    Refresh,
}

#[derive(Default)]
pub struct CodexPanel;

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn style(size: f32, weight: u16, color: Rgba) -> TextStyle {
    TextStyle { size, weight, color, ..TextStyle::default() }
}

fn refresh_button(p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
    let look = p.theme.clone();
    p.round_rect(r, 8.0, faint(look.text, 0x1C));
    let st = TextStyle { size: 12.0, weight: 600, color: look.text, align: Align::Center, ..TextStyle::default() };
    p.text(tr("Refresh"), r, &st);
    hits.push(HitRegion { rect: r, action: Action::Codex(CodexAction::Refresh), drag: false });
}

const RESET_STEP_HOURS: i64 = 5;
const RESET_WINDOW_HOURS: i64 = 20;

/// The reset moments from `now` through the next 20 hours, every five hours
/// from the window's reset time, oldest first. Times already past are left out.
fn next_reset_points(resets_at: DateTime<Utc>, now: DateTime<Utc>) -> Vec<String> {
    let step = chrono::Duration::hours(RESET_STEP_HOURS);
    let end = now + chrono::Duration::hours(RESET_WINDOW_HOURS);
    let delta = now - resets_at;
    let mut at = resets_at + chrono::Duration::seconds(delta.num_seconds().div_euclid(step.num_seconds()) * step.num_seconds());
    if at <= now {
        at += step;
    }
    let mut times = Vec::new();
    while at <= end {
        times.push(at.with_timezone(&Local).format("%H:%M").to_string());
        at += step;
    }
    times
}

fn next_resets_text(resets_at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let times = next_reset_points(resets_at, now).join(" · ");
    trf("Next 20 hours resets {}", &[&times])
}

fn trouble_reason(trouble: Trouble) -> String {
    match trouble {
        Trouble::NoMagpie => tr("Magpie's gateway.json was not found").into(),
        Trouble::BadAddress => tr("Magpie's gateway.json has an invalid address").into(),
        Trouble::Unreachable => tr("Magpie isn't running").into(),
        Trouble::Timeout => tr("Magpie didn't answer in time").into(),
        Trouble::Http(code) => trf("Magpie answered with HTTP {}", &[&code]),
        Trouble::BadResponse => tr("Magpie's answer wasn't valid").into(),
        Trouble::NoCodex => tr("No Codex account was found in Magpie").into(),
        Trouble::NoFiveHour => tr("No 5-hour Codex quota was found").into(),
    }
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

fn draw_quota(p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>, view: &QuotaView) {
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

    if view.enabled && !view.waiting && matches!(view.state, QuotaState::Ready(_) | QuotaState::Error(_)) {
        let button = RectF { x: area.x + area.w - 96.0, y: area.y + 16.0, w: 78.0, h: 28.0 };
        refresh_button(p, button, hits);
    }

    match &view.state {
        QuotaState::Disabled => {
            draw_message(p, area, tr("Magpie integration is off"), Some(tr("Turn it on in Settings, AI")), &theme);
        }
        QuotaState::Loading => {
            draw_message(p, area, tr("Reading Codex quota…"), None, &theme);
        }
        QuotaState::Error(trouble) => {
            let sub = trouble_reason(*trouble);
            draw_message(p, area, tr("Can't read the Codex quota from Magpie"), Some(&sub), &theme);
        }
        QuotaState::Ready(quota) => {
            let now = Utc::now();
            let mins = monitor::minutes_left(now, quota.resets_at);
            let main = if mins > 0 {
                trf("Resets in {}", &[&monitor::duration_text(mins)])
            } else {
                tr("Reset time has passed").to_string()
            };
            let reset = trf("Reset at {}", &[&monitor::time_of(quota.resets_at)]);
            let resets = next_resets_text(quota.resets_at, now);
            let percent = quota.remaining_percent.round() as i32;
            let remaining = trf("Remaining {}%", &[&percent]);
            let layout = ready_layout(area);
            let compact = area.h < 160.0;
            p.text(&main, layout.main, &style(if compact { 18.0 } else { 21.0 }, 600, theme.text));
            p.text(&reset, layout.reset, &style(if compact { 11.5 } else { 13.0 }, 400, theme.subtext));
            let remain_w = (layout.used.w * 0.34).floor();
            p.text(&remaining, RectF { w: remain_w, ..layout.used }, &style(if compact { 11.0 } else { 12.0 }, 400, theme.subtext));
            p.text(
                &resets,
                RectF { x: layout.used.x + remain_w + 8.0, w: layout.used.w - remain_w - 8.0, ..layout.used },
                &TextStyle {
                    align: Align::Right,
                    ellipsis: true,
                    ..style(if compact { 11.0 } else { 12.0 }, 400, theme.subtext)
                },
            );
            let bar = layout.bar;
            p.round_rect(bar, 3.0, faint(theme.text, 0x18));
            let fill = RectF { w: bar.w * (quota.remaining_percent.clamp(0.0, 100.0) / 100.0), ..bar };
            if fill.w > 0.0 {
                p.round_rect(fill, 3.0, theme.accent);
            }
        }
    }
}

impl Panel for CodexPanel {
    fn id(&self) -> PanelId {
        PanelId::Codex
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        monitor::configure(
            ctx.cfg.magpie.enabled,
            ctx.cfg.components.collapsed == crate::config::CollapsedComponent::CodexQuota,
            &ctx.cfg.magpie,
            ctx.tx,
        );
        monitor::set_tab_open(true, ctx.tx);
    }

    fn on_close(&mut self, ctx: &mut Ctx) {
        monitor::set_tab_open(false, ctx.tx);
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        draw_quota(p, area, hits, &monitor::view());
    }

    fn on_action(&mut self, action: &Action, ctx: &mut Ctx) -> bool {
        if matches!(action, Action::Codex(CodexAction::Refresh)) && monitor::refresh(ctx.tx, true) {
            return true;
        }
        false
    }

    fn on_event(&mut self, _event: &crate::events::AppEvent, _ctx: &mut Ctx) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::magpie::CodexQuota;

    fn ready_view() -> QuotaView {
        QuotaView {
            enabled: true,
            waiting: false,
            state: QuotaState::Ready(CodexQuota {
                remaining_percent: 78.0,
                resets_at: Utc::now() + chrono::Duration::minutes(90),
                read_at: None,
            }),
        }
    }

    #[test]
    fn the_codex_tab_draws_and_offers_refresh_when_ready() {
        let view = ready_view();
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("codex-quota", 560, 202, |p| {
            draw_quota(p, RectF { x: 0.0, y: 0.0, w: 560.0, h: 202.0 }, &mut hits, &view);
        });
        assert!(hits.iter().any(|h| matches!(h.action, Action::Codex(CodexAction::Refresh))));
    }

    #[test]
    fn every_read_trouble_explains_itself_below_the_title() {
        for trouble in [
            Trouble::NoMagpie,
            Trouble::BadAddress,
            Trouble::Unreachable,
            Trouble::Timeout,
            Trouble::Http(502),
            Trouble::BadResponse,
            Trouble::NoCodex,
            Trouble::NoFiveHour,
        ] {
            assert!(!trouble_reason(trouble).is_empty(), "{trouble:?}");
        }
        assert!(trouble_reason(Trouble::Http(503)).contains("503"));
    }

    #[test]
    fn next_reset_points_cover_only_the_next_twenty_hours() {
        use chrono::TimeZone;
        let day = Local::now().date_naive();
        let local = |offset_days: i64, hour: u32, minute: u32| {
            Local
                .from_local_datetime(&((day + chrono::Duration::days(offset_days)).and_hms_opt(hour, minute, 0).unwrap()))
                .unwrap()
        };
        let now = local(0, 20, 0).with_timezone(&Utc);
        let reset = local(0, 19, 5).with_timezone(&Utc);
        assert_eq!(next_reset_points(reset, now), ["00:05", "05:05", "10:05", "15:05"]);
        assert!(next_resets_text(reset, now).contains("00:05 · 05:05 · 10:05 · 15:05"));

        // A future reset inside the window keeps its own point and drops the
        // one that would fall beyond 20 hours.
        let earlier = local(0, 18, 0).with_timezone(&Utc);
        assert_eq!(next_reset_points(reset, earlier), ["19:05", "00:05", "05:05", "10:05"]);

        // At the exact reset moment it has just happened; the next 20 hours
        // start with the following point.
        let at_reset = reset;
        assert_eq!(next_reset_points(reset, at_reset), ["00:05", "05:05", "10:05", "15:05"]);
    }

    #[test]
    fn next_reset_points_follow_a_changed_reading_and_the_clock() {
        use chrono::TimeZone;
        let day = Local::now().date_naive();
        let local = |offset_days: i64, hour: u32, minute: u32| {
            Local
                .from_local_datetime(&((day + chrono::Duration::days(offset_days)).and_hms_opt(hour, minute, 0).unwrap()))
                .unwrap()
        };
        let now = local(0, 20, 0).with_timezone(&Utc);
        let old_reset = local(0, 19, 5).with_timezone(&Utc);
        let new_reset = local(0, 20, 30).with_timezone(&Utc);
        assert_eq!(next_reset_points(old_reset, now), ["00:05", "05:05", "10:05", "15:05"]);
        assert_eq!(next_reset_points(new_reset, now), ["20:30", "01:30", "06:30", "11:30"]);

        let later = local(1, 0, 0).with_timezone(&Utc);
        assert_eq!(next_reset_points(new_reset, later), ["01:30", "06:30", "11:30", "16:30"]);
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
        let view = QuotaView {
            state: QuotaState::Ready(CodexQuota {
                remaining_percent: 11.0,
                resets_at: Utc::now() + chrono::Duration::minutes(90),
                read_at: None,
            }),
            ..ready_view()
        };
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("codex-quota-min-height", 560, 122, |p| {
            draw_quota(p, area, &mut hits, &view);
        });
        assert!(hits.iter().all(|hit| hit.rect.y + hit.rect.h <= area.h));
    }

}
