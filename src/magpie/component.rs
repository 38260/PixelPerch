//! The Codex quota ring shown on the closed island when selected.

use std::f32::consts::TAU;

use chrono::Utc;
use windows::Foundation::Numerics::Vector2;

use super::Trouble;
use super::monitor::{self, QuotaState, QuotaView};
use crate::config::{Rgba, Theme};
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::ui::painter::{Align, Painter, TextStyle};

const GLYPH_CODEX: char = '\u{E756}';

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComponentLayout {
    pub ring: RectF,
    pub top: RectF,
    pub bottom: RectF,
}

fn faint(color: Rgba, alpha: u8) -> Rgba {
    Rgba(color.0, color.1, color.2, alpha)
}

pub fn layout(area: RectF) -> ComponentLayout {
    let diameter = (area.h - 10.0).clamp(14.0, 24.0).min((area.w * 0.25).max(14.0));
    let ring = RectF {
        x: area.x + 10.0,
        y: area.y + (area.h - diameter) / 2.0,
        w: diameter,
        h: diameter,
    };
    let x = ring.x + ring.w + 8.0;
    let w = (area.x + area.w - 10.0 - x).max(0.0);
    let compact = area.h < 32.0;
    let line_h = if compact { 12.5 } else { 14.0 };
    let top_y = area.y + (area.h - 2.0 * line_h) / 2.0;
    ComponentLayout {
        ring,
        top: RectF { x, y: top_y, w, h: line_h },
        bottom: RectF { x, y: top_y + line_h, w, h: line_h },
    }
}

fn ring_points(center: Vector2, radius: f32, fraction: f32) -> Vec<Vector2> {
    let fraction = if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 };
    let segments = ((fraction * 48.0).ceil() as usize).max(1);
    (0..=segments)
        .map(|step| {
            let angle = -TAU / 4.0 + TAU * fraction * step as f32 / segments as f32;
            Vector2 {
                x: center.x + radius * angle.cos(),
                y: center.y + radius * angle.sin(),
            }
        })
        .collect()
}

fn draw_ring(p: &mut Painter, ring: RectF, used: Option<f32>, theme: &Theme) {
    let center = Vector2 { x: ring.x + ring.w / 2.0, y: ring.y + ring.h / 2.0 };
    let radius = (ring.w.min(ring.h) / 2.0 - 1.8).max(1.0);
    p.stroke(&ring_points(center, radius, 1.0), 3.0, faint(theme.text, 0x28));
    if let Some(used) = used.filter(|used| used.is_finite() && *used > 0.0) {
        p.stroke(&ring_points(center, radius, used / 100.0), 3.0, theme.accent);
    }
}

fn fitted_label(p: &mut Painter, width: f32, full: &str, short: &str, style: &TextStyle) -> String {
    if p.text_width(full, style).ceil() <= width {
        full.to_string()
    } else {
        short.to_string()
    }
}

fn placeholder(view: &QuotaView) -> (String, Option<String>, Option<f32>) {
    match &view.state {
        QuotaState::Disabled => (tr("Magpie integration is off").into(), Some(tr("Turn it on in Settings, AI").into()), None),
        QuotaState::Loading => (tr("Reading Codex quota…").into(), None, None),
        QuotaState::Error(Trouble::NoMagpie | Trouble::Unreachable) => (tr("Magpie isn't running").into(), None, None),
        QuotaState::Error(Trouble::NoCodex | Trouble::NoFiveHour) => (tr("No 5-hour Codex quota was found").into(), None, None),
        QuotaState::Error(_) => (tr("Check Magpie's local gateway and refresh").into(), None, None),
        QuotaState::Ready(quota) => {
            let now = Utc::now();
            let minutes = monitor::minutes_left(now, quota.resets_at);
            let remaining = quota.remaining_percent.clamp(0.0, 100.0);
            let reset = monitor::reset_datetime(quota.resets_at);
            let full_top = trf("Reset at {}", &[&reset]);
            let full_bottom = if minutes > 0 {
                trf("Resets in {}", &[&monitor::duration_text(minutes)])
            } else {
                tr("Reset time has passed").to_string()
            };
            (full_top, Some(full_bottom), Some(remaining))
        }
    }
}

pub fn draw(p: &mut Painter, area: RectF, theme: &Theme, view: &QuotaView) {
    let layout = layout(area);
    let (full_top, bottom, remaining) = placeholder(view);
    let (short_top, short_bottom) = match &view.state {
        QuotaState::Ready(quota) => {
            let minutes = monitor::minutes_left(Utc::now(), quota.resets_at);
            (
                monitor::reset_datetime(quota.resets_at),
                if minutes > 0 { monitor::duration_text(minutes) } else { tr("Reset time has passed").to_string() },
            )
        }
        _ => (full_top.clone(), bottom.clone().unwrap_or_default()),
    };
    draw_ring(p, layout.ring, remaining, theme);
    if let Some(remaining) = remaining {
        let percent = remaining.round() as i32;
        let size = if layout.ring.w < 20.0 { 6.5 } else { 7.5 };
        let style = TextStyle { size, weight: 700, color: theme.text, align: Align::Center, ..TextStyle::default() };
        p.text(&format!("{percent}%"), layout.ring, &style);
    } else {
        p.icon(GLYPH_CODEX, layout.ring, layout.ring.w * 0.42, theme.accent);
    }

    let compact = area.h < 32.0;
    let top_style = TextStyle { size: if compact { 9.5 } else { 11.0 }, weight: 600, color: theme.text, ..TextStyle::default() };
    let bottom_style = TextStyle { size: if compact { 9.0 } else { 10.0 }, weight: 400, color: theme.subtext, ..TextStyle::default() };
    let top = fitted_label(p, layout.top.w, &full_top, &short_top, &top_style);
    if let Some(full_bottom) = bottom {
        let bottom = fitted_label(p, layout.bottom.w, &full_bottom, &short_bottom, &bottom_style);
        let total_h = layout.top.h + layout.bottom.h;
        let top_y = area.y + (area.h - total_h) / 2.0;
        p.text(&top, RectF { y: top_y, ..layout.top }, &top_style);
        p.text(&bottom, RectF { y: top_y + layout.top.h, ..layout.bottom }, &bottom_style);
    } else {
        p.text(&top, RectF { y: area.y + (area.h - layout.top.h) / 2.0, ..layout.top }, &top_style);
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
                remaining_percent: 11.0,
                resets_at: Utc::now() + chrono::Duration::hours(2),
                read_at: None,
            }),
        }
    }

    #[test]
    fn the_ring_component_fits_a_minimum_collapsed_pill() {
        let area = RectF { x: 0.0, y: 0.0, w: 140.0, h: 26.0 };
        let layout = layout(area);
        for rect in [layout.ring, layout.top, layout.bottom] {
            assert!(rect.x >= area.x && rect.x + rect.w <= area.x + area.w);
            assert!(rect.y >= area.y && rect.y + rect.h <= area.y + area.h + 0.01);
        }
        assert!(layout.ring.x + layout.ring.w < layout.top.x);
        assert!(layout.top.w > 0.0);
        crate::ui::painter::shot::take("codex-component-min", 140, 26, |p| {
            draw(p, area, &p.theme.clone(), &ready_view());
        });
    }

    #[test]
    fn ring_points_follow_the_remaining_fraction_and_guard_invalid_values() {
        let center = Vector2 { x: 10.0, y: 10.0 };
        assert_eq!(ring_points(center, 8.0, 0.0).len(), 2);
        assert_eq!(ring_points(center, 8.0, 0.5).len(), 25);
        assert_eq!(ring_points(center, 8.0, 1.0).len(), 49);
        assert_eq!(ring_points(center, 8.0, f32::NAN).len(), 2);
        let full = ring_points(center, 8.0, 1.0);
        assert!((full[0].x - full[48].x).abs() < 0.001);
        assert!((full[0].y - full[48].y).abs() < 0.001);
    }

    #[test]
    fn every_quota_state_has_a_visible_placeholder_or_reading() {
        for view in [
            QuotaView { state: QuotaState::Disabled, enabled: false, waiting: false },
            QuotaView { state: QuotaState::Loading, enabled: true, waiting: true },
            QuotaView { state: QuotaState::Error(Trouble::Unreachable), enabled: true, waiting: false },
            ready_view(),
        ] {
            let (top, bottom, used) = placeholder(&view);
            assert!(!top.is_empty());
            assert!(bottom.is_none_or(|text| !text.is_empty()));
            assert_eq!(used.is_some(), matches!(view.state, QuotaState::Ready(_)));
        }
    }
}
