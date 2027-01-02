//! The row of panel tabs at the top of the expanded island.

use crate::i18n::tr;
use crate::layout::RectF;
use crate::panels::PanelId;
use crate::ui::hit::{Action, HitRegion};
use crate::config::Rgba;
use crate::ui::painter::{Align, Painter, TextStyle, mirror_x};

pub const TAB_ROW_HEIGHT: f32 = 56.0;
const TAB_SIZE: f32 = 32.0;
const TAB_ICON: f32 = 18.0;
const TAB_LABEL_SIZE: f32 = 8.0;
const TAB_DOT_Y: f32 = 45.0;
/// The room between a tab's content and the island's sides and bottom.
const PANEL_INSET: f32 = 16.0;
const TAB_GAP: f32 = 4.0;
/// The corners of the light around a tab's icon.
const TAB_LIGHT_R: f32 = 9.0;

/// Kept free on both sides of the tabs: an arrow to update with fits there.
const SIDE: f32 = 44.0;

const UPDATE_W: f32 = 64.0;
const ARROW_W: f32 = 24.0;
const INK: Rgba = Rgba(0x10, 0x10, 0x12, 0xFF);

/// Where `tabs` tabs go at `scale`: the first one's left edge, and how far it
/// is from one to the next. Many move closer together.
fn row(full: RectF, tabs: usize, scale: f32) -> (f32, f32) {
    let n = tabs.max(1) as f32;
    let step = ((full.w - 2.0 * SIDE) / n).min(TAB_SIZE * scale + TAB_GAP);
    (full.x + (full.w - n * step) / 2.0, step)
}

/// The update button's place right of `tabs` tabs: a word, or only an arrow
/// where there is little room.
fn update_place(full: RectF, tabs: usize, word_w: f32, scale: f32) -> RectF {
    let free = row(full, tabs, scale).0 - full.x - 14.0;
    let wide = word_w.max(UPDATE_W);
    let w = if free >= wide + 4.0 { wide } else { ARROW_W };
    RectF { x: full.x + full.w - 14.0 - w, y: full.y + (TAB_ROW_HEIGHT - 24.0) / 2.0, w, h: 24.0 }
}

/// A new version can be put in place.
pub fn draw_update(p: &mut Painter, full: RectF, tabs: usize, hits: &mut Vec<HitRegion>, scale: f32) {
    let st = TextStyle { size: 11.5, weight: 700, color: INK, align: Align::Center, ..TextStyle::default() };
    let word = tr("Update");
    let r = update_place(full, tabs, p.text_width(word, &st).ceil() + 20.0, scale);
    let accent = p.theme.accent;
    p.round_rect(r, r.h / 2.0, accent);
    if r.w < UPDATE_W {
        p.icon('\u{E896}', r, 11.0, INK);
    } else {
        p.text(word, r, &st);
    }
    hits.push(HitRegion { rect: r, action: Action::Update, drag: false });
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct TabMetrics {
    icon: f32,
    icon_center_y: f32,
    label_size: f32,
    label_y: f32,
    label_h: f32,
    light_r: f32,
    dot_y: f32,
}

fn metrics(scale: f32) -> TabMetrics {
    TabMetrics {
        icon: TAB_ICON * scale,
        icon_center_y: 14.0 + 2.0 * (scale - 1.0),
        label_size: TAB_LABEL_SIZE * scale,
        label_y: 26.0 + 5.0 * (scale - 1.0),
        label_h: 14.0 + 2.0 * (scale - 1.0),
        light_r: TAB_LIGHT_R * scale,
        dot_y: TAB_DOT_Y + 2.0 * (scale - 1.0),
    }
}

/// The dot under tab `index`, at rest. `mirrored` is the island's whole width
/// where it is drawn mirrored (Hebrew): `full` leaves out a hanging notch's
/// shoulders, and the content is mirrored with them.
pub fn tab_dot_rect(full: RectF, tabs: usize, index: usize, mirrored: Option<f32>, scale: f32) -> RectF {
    let (left, step) = row(full, tabs, scale);
    let y = full.y + metrics(scale).dot_y;
    let center = left + (index as f32 + 0.5) * step;
    let dot = RectF { x: center - 2.0, y, w: 4.0, h: 4.0 };
    mirrored.map_or(dot, |width| mirror_x(dot, width))
}

/// Draws each tab's icon and short name in the top row (the active one
/// bright; its dot is the compositor's, see `tab_dot_rect`) and returns the
/// remaining area.
pub fn draw_tabs(
    p: &mut Painter,
    full: RectF,
    order: &[PanelId],
    active: PanelId,
    ai_label: Option<&str>,
    hits: &mut Vec<HitRegion>,
    scale: f32,
) -> RectF {
    let (mut x, step) = row(full, order.len(), scale);
    let m = metrics(scale);
    let theme = p.theme.clone();
    for &id in order {
        let r = RectF { x, y: full.y + 2.0, w: step, h: TAB_ROW_HEIGHT - 4.0 };
        let selected = id == active;
        let color = if selected { theme.text } else { theme.subtext };
        let icon = RectF { x, y: full.y + m.icon_center_y - 10.0 * scale, w: step, h: 20.0 * scale };
        p.icon(id.glyph(), icon, m.icon, color);
        p.light_as(RectF { x: icon.x + 1.0, w: icon.w - 2.0, ..icon }, m.light_r);
        let label = RectF { x: x + 1.0, y: full.y + m.label_y, w: (step - 2.0).max(0.0), h: m.label_h };
        let style = TextStyle { size: m.label_size, weight: if selected { 600 } else { 400 }, color, align: Align::Center, ..TextStyle::default() };
        let text = if id == PanelId::Ai { ai_label.unwrap_or_else(|| tr(id.tab_title())) } else { tr(id.tab_title()) };
        p.text(text, label, &style);
        hits.push(HitRegion { rect: r, action: Action::SelectTab(id), drag: false });
        x += step;
    }
    // The same room at the sides and below (#22).
    RectF { x: full.x + PANEL_INSET, y: full.y + TAB_ROW_HEIGHT + 6.0, w: full.w - 2.0 * PANEL_INSET, h: full.h - TAB_ROW_HEIGHT - 6.0 - PANEL_INSET }
}

/// One wheel notch (Windows' WHEEL_DELTA).
const NOTCH: i32 = 120;

/// Turns wheel and touchpad steps into tab moves: one tab per notch, so a
/// swipe goes as far as the fingers do.
#[derive(Default)]
pub struct TabWheel {
    acc: i32,
}

impl TabWheel {
    /// Adds `delta` (positive: towards the next tab); returns how many tabs
    /// to move.
    pub fn turn(&mut self, delta: i32) -> i32 {
        // Turning back drops what was left of the other way.
        if delta.signum() == -self.acc.signum() {
            self.acc = 0;
        }
        self.acc += delta;
        let steps = self.acc / NOTCH;
        self.acc -= steps * NOTCH;
        steps
    }
}

/// The tab `step` away from `active` among `count`, stopping at the ends.
pub fn step_tab(active: usize, count: usize, step: i32) -> usize {
    (active as i64 + step as i64).clamp(0, count.saturating_sub(1) as i64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_update_button_stays_clear_of_the_tabs() {
        let full = |w| RectF { x: 0.0, y: 0.0, w, h: 260.0 };
        for scale in [0.8, 1.0, 1.5] {
            for (w, n) in [(560.0, 14), (520.0, 14), (800.0, 14), (520.0, 6), (520.0, 1)] {
                let (x, step) = row(full(w), n, scale);
                let r = update_place(full(w), n, UPDATE_W, scale);
                assert!(r.x >= x + n as f32 * step && r.x + r.w <= w, "{w} {n} {scale}");
            }
        }
        assert_eq!(update_place(full(560.0), 6, UPDATE_W, 1.0).w, UPDATE_W);
    }

    #[test]
    fn many_tabs_move_together_and_few_dont_spread() {
        let full = RectF { x: 10.0, y: 0.0, w: 520.0, h: 260.0 };
        let (x, step) = row(full, 14, 1.0);
        assert!(step > 28.0 && step < TAB_SIZE && x >= 10.0 + SIDE);
        assert_eq!(row(full, 4, 1.0).1, TAB_SIZE + TAB_GAP);
    }

    #[test]
    fn tab_size_scales_icons_labels_and_cells_inside_the_row() {
        let normal = metrics(1.0);
        let large = metrics(1.5);
        let small = metrics(0.8);
        assert!(large.icon > normal.icon && large.label_size > normal.label_size);
        assert!(small.icon < normal.icon && small.label_size < normal.label_size);
        for m in [small, normal, large] {
            assert!(m.icon_center_y - m.icon / 2.0 >= 0.0, "{m:?}");
            assert!(m.icon_center_y + m.icon / 2.0 <= m.label_y, "{m:?}");
            assert!(m.label_y + m.label_h < m.dot_y, "{m:?}");
            assert!(m.dot_y + 4.0 <= TAB_ROW_HEIGHT, "{m:?}");
        }
        let full = RectF { x: 0.0, y: 0.0, w: 800.0, h: 260.0 };
        assert_eq!(row(full, 4, 1.5).1, TAB_SIZE * 1.5 + TAB_GAP);
        let (left, step) = row(RectF { w: 520.0, ..full }, 16, 1.5);
        assert!(left >= SIDE && left + 16.0 * step <= 520.0 - SIDE + 0.01);
    }

    #[test]
    fn tab_size_changes_the_drawn_icons_and_labels() {
        let order: Vec<PanelId> = crate::config::PANELS.iter().filter_map(|n| PanelId::from_config_name(n)).collect();
        let full = RectF { x: 0.0, y: 0.0, w: 800.0, h: TAB_ROW_HEIGHT };
        let render = |scale: f32| {
            let dev = crate::ui::painter::shot::device();
            let mut hits = Vec::new();
            let px = crate::ui::painter::shot::drawn(&dev, (800, TAB_ROW_HEIGHT as u32), 1.0, (0, 0), Rgba(0, 0, 0, 0), |p| {
                draw_tabs(p, full, &order, order[0], None, &mut hits, scale);
            });
            (px, hits)
        };
        let (normal, hits_normal) = render(1.0);
        let (large, hits_large) = render(1.5);
        assert_ne!(normal, large, "a larger tab bar draws larger icons and labels");
        assert_eq!(hits_normal.len(), order.len());
        assert_eq!(hits_large.len(), order.len());
        assert!(hits_large.iter().all(|h| h.rect.h >= TAB_ROW_HEIGHT - 4.0));
    }

    #[test]
    fn one_wheel_notch_moves_one_tab_and_stops_at_the_ends() {
        let mut w = TabWheel::default();
        assert_eq!(w.turn(120), 1);
        assert_eq!(step_tab(0, 5, 1), 1);
        assert_eq!(step_tab(4, 5, 1), 4);
        assert_eq!(step_tab(0, 5, -1), 0);
        assert_eq!(step_tab(3, 5, -1), 2);
    }

    #[test]
    fn a_touchpad_swipe_moves_as_far_as_the_fingers_go() {
        let mut w = TabWheel::default();
        // 750 in small steps: six tabs, as six wheel notches would.
        let moved: i32 = (0..30).map(|_| w.turn(-25)).sum();
        assert_eq!(moved, -6);
        // Turning back starts afresh, without the rest of the last swipe.
        let back: i32 = (0..10).map(|_| w.turn(25)).sum();
        assert_eq!(back, 2);
    }

    #[test]
    fn a_fast_wheel_spin_moves_one_tab_per_notch() {
        let mut w = TabWheel::default();
        let moved: i32 = (0..5).map(|_| w.turn(120)).sum();
        assert_eq!(moved, 5);
        // Windows may join a fast spin's notches into one message.
        assert_eq!(w.turn(360), 3);
        assert_eq!(w.turn(-120), -1);
        // A wheel notch right after a touchpad swipe still counts.
        let mut w = TabWheel::default();
        let _: i32 = (0..8).map(|_| w.turn(25)).sum();
        assert_eq!(w.turn(120), 1);
    }

    #[test]
    fn every_tab_has_a_short_label_and_a_full_height_hit_area() {
        use crate::panels::PanelId;
        let order: Vec<PanelId> = crate::config::PANELS.iter().filter_map(|n| PanelId::from_config_name(n)).collect();
        assert_eq!(order.len(), 16);
        for id in &order {
            assert!(!id.tab_title().is_empty(), "{id:?}");
        }
        let full = RectF { x: 0.0, y: 0.0, w: 520.0, h: TAB_ROW_HEIGHT };
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("tabs-520", 520, TAB_ROW_HEIGHT as u32, |p| {
            draw_tabs(p, full, &order, order[0], None, &mut hits, 1.0);
        });
        assert_eq!(hits.len(), order.len());
        assert!(hits.iter().all(|h| h.rect.h >= TAB_ROW_HEIGHT - 4.0));
        assert!(hits.windows(2).all(|w| w[0].rect.x <= w[1].rect.x));
        assert!(TAB_DOT_Y + 4.0 < TAB_ROW_HEIGHT, "the dot has room below the label");
    }

    #[test]
    fn a_custom_ai_label_changes_only_the_ai_tab_text() {
        let order: Vec<PanelId> = crate::config::PANELS.iter().filter_map(|n| PanelId::from_config_name(n)).collect();
        let full = RectF { x: 0.0, y: 0.0, w: 520.0, h: TAB_ROW_HEIGHT };
        let render = |label| {
            let dev = crate::ui::painter::shot::device();
            crate::ui::painter::shot::drawn(&dev, (520, TAB_ROW_HEIGHT as u32), 1.0, (0, 0), Rgba(0, 0, 0, 0), |p| {
                let mut hits = Vec::new();
                draw_tabs(p, full, &order, PanelId::Ai, label, &mut hits, 1.0);
            })
        };
        let default = render(None);
        let custom = render(Some("课程"));
        assert_ne!(default, custom, "the custom label is drawn under the AI icon");
        assert_eq!(render(Some("课程")), custom, "drawing is stable");
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_tab_labels_in_three_languages_and_widths() {
        use crate::i18n::{Lang, set};
        use crate::panels::PanelId;
        let order: Vec<PanelId> = crate::config::PANELS.iter().filter_map(|n| PanelId::from_config_name(n)).collect();
        for (lang, code) in [(Lang::En, "en"), (Lang::ZhCn, "zh"), (Lang::He, "he")] {
            set(lang);
            for width in [520.0, 560.0, 800.0] {
                let full = RectF { x: 0.0, y: 0.0, w: width, h: TAB_ROW_HEIGHT };
                crate::ui::painter::shot::take(&format!("tabs-{code}-{width}"), width as u32, TAB_ROW_HEIGHT as u32, |p| {
                    let mut hits = Vec::new();
                    draw_tabs(p, full, &order, order[0], None, &mut hits, 1.0);
                });
            }
        }
        set(Lang::En);
    }

    #[test]
    fn a_small_nudge_moves_no_tab() {
        let mut w = TabWheel::default();
        assert_eq!(w.turn(40) + w.turn(40), 0);
    }

    #[test]
    fn the_dot_is_under_its_tab_and_mirrored_with_the_notchs_shoulders() {
        // A floating island, and a hanging one with shoulders of 12.
        for (x, w) in [(0.0, 400.0), (12.0, 376.0)] {
            let full = RectF { x, y: 0.0, w, h: 200.0 };
            let (left, step) = row(full, 5, 1.0);
            for i in 0..5 {
                let middle = |r: RectF| r.x + r.w / 2.0;
                let tab = left + (i as f32 + 0.5) * step;
                assert!((middle(tab_dot_rect(full, 5, i, None, 1.0)) - tab).abs() < 0.01);
                assert!((middle(tab_dot_rect(full, 5, i, Some(400.0), 1.0)) - (400.0 - tab)).abs() < 0.01, "{x} {i}");
            }
        }
    }
}
