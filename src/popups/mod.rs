//! Short popups (volume, mic, caps lock, brightness, Bluetooth, errors,
//! notifications), one at a time: levels and single words in a small pill,
//! the rest at `SizeClass::Popup`.

pub mod osd;
pub mod sources;
pub mod volume_keys;

use std::collections::VecDeque;
use std::mem::discriminant;

use crate::i18n::{tr, trf};
use crate::config::Rgba;
use crate::layout::{RectF, SizeClass};
use crate::ui::painter::{Align, Painter, TextStyle};

#[derive(Clone, Debug, PartialEq)]
pub enum PopupKind {
    Volume { level: f32, muted: bool },
    Mic(bool),
    Caps(bool),
    Brightness(BrightnessPopup),
    Bluetooth { name: String, battery: Option<u8> },
    /// A Bluetooth device went away (#74).
    BluetoothGone { name: String },
    /// A Wi-Fi network joined, or left (#74).
    Wifi { name: String, connected: bool },
    Error(String),
    /// The Widgets tab's timer ran out.
    Timer { minutes: u32 },
    /// The Codex 5-hour quota window has reset.
    CodexReset,
    /// Less than 10% remains in the Codex 5-hour window.
    CodexLow { remaining: u8, reset: String },
    /// Fifteen minutes before the Codex 5-hour window resets.
    CodexBeforeReset { reset: String },
    /// A reminder from the Calendar tab.
    Reminder { what: String, when: String },
    /// `aumid`: the app it came from, opened by a click (empty: unknown).
    Notification { app: String, title: String, body: String, aumid: String },
    /// Asks once for a rating in the Store, or a star on GitHub; a click opens
    /// the page for it (`rating.rs`).
    Rate,
    /// Something the Tools tab has done (or couldn't do).
    Note { glyph: char, title: String, detail: String },
}

/// Recent brightness adjustments shown together. Windows' power broadcast
/// carries only the new percentage and no monitor identity, so one rapid
/// stream of changes updates its newest row; a new adjustment after a short
/// pause adds another row. Keeping a small bound avoids an endless list.
#[derive(Clone, Debug, PartialEq)]
pub struct BrightnessPopup {
    levels: Vec<u8>,
    last_at_ms: u64,
}

const BRIGHTNESS_BURST_MS: u64 = 500;
pub const MAX_BRIGHTNESS_ROWS: usize = 4;

impl BrightnessPopup {
    pub fn new(level: u8, now_ms: u64) -> Self {
        BrightnessPopup { levels: vec![level.min(100)], last_at_ms: now_ms }
    }

    pub fn levels(&self) -> &[u8] {
        &self.levels
    }

    fn merge(&mut self, next: &BrightnessPopup, now_ms: u64) {
        let Some(&level) = next.levels.last() else { return };
        if now_ms.saturating_sub(self.last_at_ms) <= BRIGHTNESS_BURST_MS {
            if let Some(last) = self.levels.last_mut() {
                *last = level;
            }
        } else {
            if self.levels.len() >= MAX_BRIGHTNESS_ROWS {
                self.levels.remove(0);
            }
            self.levels.push(level);
        }
        self.last_at_ms = now_ms;
    }
}

const ERROR_MS: u64 = 5000;
const TIMER_MS: u64 = 8000;
const REMINDER_MS: u64 = 12_000;
const LONG_MS: u64 = 3000;

impl PopupKind {
    /// How long this kind shows; `configured` is `popups.duration_ms`, and
    /// `notification` is the notification popup's own time.
    fn duration(&self, configured: u64, notification: u64) -> u64 {
        match self {
            PopupKind::Error(_) => ERROR_MS,
            PopupKind::Timer { .. } => TIMER_MS,
            PopupKind::Reminder { .. } | PopupKind::Rate | PopupKind::CodexReset | PopupKind::CodexLow { .. } | PopupKind::CodexBeforeReset { .. } => REMINDER_MS,
            PopupKind::Notification { .. } => notification,
            PopupKind::Bluetooth { .. } | PopupKind::BluetoothGone { .. } | PopupKind::Wifi { .. } | PopupKind::Note { .. } => LONG_MS,
            _ => configured,
        }
    }

    /// The island's size for it.
    pub fn size(&self) -> SizeClass {
        match self {
            PopupKind::Volume { .. } | PopupKind::Mic(_) | PopupKind::Caps(_) => SizeClass::Level,
            PopupKind::Brightness(b) => {
                let rows = b.levels.len().clamp(1, MAX_BRIGHTNESS_ROWS) as u8;
                if rows == 1 { SizeClass::Level } else { SizeClass::Levels(rows) }
            }
            PopupKind::Bluetooth { .. } | PopupKind::BluetoothGone { .. } | PopupKind::Wifi { .. } | PopupKind::Error(_) | PopupKind::Timer { .. } | PopupKind::CodexReset | PopupKind::CodexLow { .. } | PopupKind::CodexBeforeReset { .. } | PopupKind::Reminder { .. } | PopupKind::Notification { .. } | PopupKind::Rate | PopupKind::Note { .. } => {
                SizeClass::Popup
            },
        }
    }

    /// Windows has a popup of its own for it.
    pub fn doubles_windows(&self) -> bool {
        matches!(self, PopupKind::Volume { .. } | PopupKind::Brightness(_))
    }

    /// Waits until it can be seen, when the island is hidden or open.
    pub fn can_wait(&self) -> bool {
        matches!(
            self,
            PopupKind::Reminder { .. }
                | PopupKind::Rate
                | PopupKind::CodexReset
                | PopupKind::CodexLow { .. }
                | PopupKind::CodexBeforeReset { .. }
        )
    }

    /// `other` takes its place; two reminders both show.
    fn same_variant(&self, other: &PopupKind) -> bool {
        discriminant(self) == discriminant(other) && (!self.can_wait() || self == other)
    }
}

/// One popup at a time. A popup of the same kind replaces the showing one
/// (or a waiting one) and restarts its timer; other kinds wait in order. A
/// waiting popup's time starts when the one before it ends.
#[derive(Default)]
pub struct PopupQueue {
    showing: Option<(PopupKind, u64)>,
    waiting: VecDeque<(PopupKind, u64)>,
}

impl PopupQueue {
    pub fn push(&mut self, k: PopupKind, now_ms: u64, duration_ms: u64, notification_duration_ms: u64) {
        let dur = k.duration(duration_ms, notification_duration_ms);
        if let Some((cur, deadline)) = &mut self.showing {
            if let (PopupKind::Brightness(cur), PopupKind::Brightness(next)) = (&mut *cur, &k) {
                cur.merge(next, now_ms);
                *deadline = now_ms + dur;
                return;
            }
            if cur.same_variant(&k) {
                *cur = k;
                *deadline = now_ms + dur;
                return;
            }
        } else {
            self.showing = Some((k, now_ms + dur));
            return;
        }
        if let Some((slot, duration)) = self.waiting.iter_mut().find(|(w, _)| w.same_variant(&k)) {
            if let (PopupKind::Brightness(cur), PopupKind::Brightness(next)) = (&mut *slot, &k) {
                cur.merge(next, now_ms);
            } else {
                *slot = k;
            }
            *duration = dur;
        } else {
            self.waiting.push_back((k, dur));
        }
    }

    /// The popup to show at `now_ms`, advancing past expired ones.
    pub fn current(&mut self, now_ms: u64) -> Option<&PopupKind> {
        self.current_allowed(now_ms, |_| true)
    }

    /// As `current`, but checks `allow` before a waiting popup starts showing:
    /// Do Not Disturb may have come on while a notification waited. One dropped
    /// takes none of the time of the next. Already-showing popups are not
    /// re-checked on every redraw frame.
    pub fn current_allowed(&mut self, now_ms: u64, mut allow: impl FnMut(&PopupKind) -> bool) -> Option<&PopupKind> {
        while let Some((_, deadline)) = self.showing {
            if now_ms < deadline {
                break;
            }
            while self.waiting.front().is_some_and(|(k, _)| !allow(k)) {
                self.waiting.pop_front();
            }
            self.showing = self.waiting.pop_front().map(|(k, d)| (k, deadline + d));
        }
        self.showing()
    }

    /// The popup that shows, as `current` last left it.
    pub fn showing(&self) -> Option<&PopupKind> {
        self.showing.as_ref().map(|(k, _)| k)
    }

    /// When the showing popup ends (for arming a one-shot timer).
    pub fn deadline(&self) -> Option<u64> {
        self.showing.as_ref().map(|(_, d)| *d)
    }

    /// Drops notification banners after their setting is turned off. A
    /// different popup that was waiting takes the screen immediately; a
    /// reminder or timer keeps its place.
    pub fn remove_notifications(&mut self, now_ms: u64) -> bool {
        let waiting_before = self.waiting.len();
        self.waiting.retain(|(k, _)| !matches!(k, PopupKind::Notification { .. }));
        let removed_waiting = self.waiting.len() != waiting_before;
        let removed_showing = self.showing.as_ref().is_some_and(|(k, _)| matches!(k, PopupKind::Notification { .. }));
        if removed_showing {
            self.showing = self.waiting.pop_front().map(|(k, d)| (k, now_ms + d));
        }
        removed_showing || removed_waiting
    }

    /// Empties it; those that hadn't shown yet and must be seen come back.
    pub fn clear(&mut self) -> Vec<PopupKind> {
        self.showing = None;
        self.waiting.drain(..).map(|(k, _)| k).filter(PopupKind::can_wait).collect()
    }
}

/// What a popup shows: an icon, a title, a detail line and optionally a level bar.
#[derive(Clone, Debug, PartialEq)]
pub struct PopupContent {
    pub glyph: char,
    pub title: String,
    pub detail: String,
    /// 0..=1 for level popups (volume, brightness).
    pub level: Option<f32>,
    /// Muted: its level bar is dimmed.
    pub muted: bool,
}

fn on_off(b: bool) -> String {
    if b { tr("On").into() } else { tr("Off").into() }
}

/// A notification's two lines: who it is from, and what it says (#284).
fn notification_lines(app: &str, title: &str, body: &str) -> (String, String) {
    let said = body.lines().map(str::trim).find(|l| !l.is_empty());
    match said {
        None => (app.into(), title.into()),
        Some(said) if title.is_empty() || title == app => (app.into(), said.into()),
        Some(said) => (format!("{app} · {title}"), said.into()),
    }
}

pub fn popup_content(k: &PopupKind) -> PopupContent {
    let (glyph, title, detail, level) = match k {
        PopupKind::Volume { level, muted } => {
            let glyph = match (*muted, *level) {
                (true, _) => '\u{E74F}',
                (_, l) if l < 0.01 => '\u{E992}',
                (_, l) if l < 0.34 => '\u{E993}',
                (_, l) if l < 0.67 => '\u{E994}',
                _ => '\u{E995}',
            };
            let detail = if *muted { tr("Muted").into() } else { format!("{}%", (level * 100.0).round() as u32) };
            (glyph, tr("Volume").into(), detail, Some(*level))
        }
        PopupKind::Mic(muted) => {
            let glyph = if *muted { '\u{EC54}' } else { '\u{E720}' };
            (glyph, tr("Microphone").into(), if *muted { tr("Muted").into() } else { tr("On").into() }, None)
        }
        PopupKind::Caps(on) => ('\u{E765}', tr("Caps Lock").into(), on_off(*on), None),
        PopupKind::Brightness(popup) => {
            let b = popup.levels.last().copied().unwrap_or(0);
            ('\u{E706}', tr("Brightness").into(), format!("{b}%"), Some(b as f32 / 100.0))
        }
        PopupKind::Bluetooth { name, battery } => {
            let detail = match battery {
                Some(b) => format!("{} · {b}%", tr("Connected")),
                None => tr("Connected").into(),
            };
            ('\u{E702}', name.clone(), detail, None)
        }
        PopupKind::BluetoothGone { name } => ('\u{E702}', name.clone(), tr("Disconnected").into(), None),
        PopupKind::Wifi { name, connected } => {
            let word = if *connected { tr("Connected") } else { tr("Disconnected") };
            ('\u{E701}', name.clone(), word.into(), None)
        }
        PopupKind::Error(msg) => ('\u{E783}', tr("Settings error").into(), msg.clone(), None),
        PopupKind::Timer { minutes } => ('\u{E916}', tr("Time's up").into(), trf("Your {} minute timer", &[minutes]), None),
        PopupKind::CodexReset => ('\u{E756}', tr("Codex quota reset").into(), tr("The 5-hour limit has reset").into(), None),
        PopupKind::CodexLow { remaining, reset } => {
            ('\u{E756}', tr("Codex quota is low").into(), trf("{}% left; resets at {}", &[remaining, reset]), None)
        }
        PopupKind::CodexBeforeReset { reset } => {
            ('\u{E756}', tr("Codex resets in 15 minutes").into(), trf("The 5-hour limit resets at {}", &[reset]), None)
        }
        PopupKind::Reminder { what, when } => ('\u{E787}', what.clone(), when.clone(), None),
        PopupKind::Notification { app, title, body, .. } => {
            let (head, line) = notification_lines(app, title, body);
            ('\u{EA8F}', head, line, None)
        }
        PopupKind::Rate => {
            let ask = if crate::store::STORE { tr("Click here to rate it in the Microsoft Store") } else { tr("Click here to give it a star on GitHub") };
            ('\u{E734}', tr("Do you like PixelPerch?").into(), ask.into(), None)
        }
        PopupKind::Note { glyph, title, detail } => (*glyph, title.clone(), detail.clone(), None),
    };
    let muted = matches!(k, PopupKind::Volume { muted: true, .. });
    PopupContent { glyph, title, detail, level, muted }
}

/// The small pill: an icon, then a bar and its number, or a name and a word.
fn draw_small(p: &mut Painter, r: RectF, c: &PopupContent) {
    let theme = p.theme.clone();
    let icon = RectF { x: r.x + 12.0, y: r.y, w: 20.0, h: r.h };
    p.icon(c.glyph, icon, 15.0, theme.text);
    let word = TextStyle { size: 12.5, weight: 600, color: theme.text, align: Align::Right, ..TextStyle::default() };
    let (left, right) = (icon.x + icon.w + 10.0, r.x + r.w - 16.0);
    // Room for the word, however long it is in this language.
    let word_w = (p.text_width(&c.detail, &word).ceil() + 2.0).clamp(46.0, (right - left) / 2.0);
    p.text(&c.detail, RectF { x: right - word_w, y: r.y, w: word_w, h: r.h }, &word);
    let rest = RectF { x: left, y: r.y, w: right - word_w - 8.0 - left, h: r.h };
    match c.level {
        Some(level) => {
            let color = if c.muted { theme.subtext } else { theme.accent };
            p.progress(RectF { y: r.y + (r.h - 5.0) / 2.0, h: 5.0, ..rest }, level, color);
        }
        None => p.text(&c.title, rest, &TextStyle { align: Align::Left, ..word }),
    }
}

fn brightness_row(r: RectF, index: usize) -> RectF {
    RectF { x: r.x, y: r.y + 4.0 + index as f32 * 30.0, w: r.w, h: 30.0 }
}

fn draw_brightness(p: &mut Painter, r: RectF, popup: &BrightnessPopup) {
    if popup.levels.len() <= 1 {
        let content = popup_content(&PopupKind::Brightness(popup.clone()));
        draw_small(p, r, &content);
        return;
    }
    let theme = p.theme.clone();
    let divider = Rgba(theme.subtext.0, theme.subtext.1, theme.subtext.2, 0x30);
    for (i, &level) in popup.levels.iter().enumerate() {
        let row = brightness_row(r, i);
        let content = PopupContent {
            glyph: '\u{E706}',
            title: tr("Brightness").into(),
            detail: format!("{level}%"),
            level: Some(level as f32 / 100.0),
            muted: false,
        };
        draw_small(p, row, &content);
        if i + 1 < popup.levels.len() {
            p.round_rect(RectF { x: r.x + 12.0, y: row.y + row.h - 0.5, w: r.w - 24.0, h: 1.0 }, 0.5, divider);
        }
    }
}

/// Draws a popup filling `r` (the island at the popup's size).
pub fn draw(p: &mut Painter, r: RectF, k: &PopupKind) {
    if let PopupKind::Brightness(popup) = k {
        draw_brightness(p, r, popup);
        return;
    }
    let c = popup_content(k);
    if k.size() == SizeClass::Level {
        return draw_small(p, r, &c);
    }
    let theme = p.theme.clone();
    let accent = if matches!(k, PopupKind::Error(_)) { Rgba(0xFF, 0x6B, 0x6B, 0xFF) } else { theme.accent };
    let tile = RectF { x: r.x + 12.0, y: r.y + (r.h - 40.0) / 2.0, w: 40.0, h: 40.0 };
    // A notification shows its app's own picture once it is ready (#24).
    let app = match k {
        PopupKind::Notification { aumid, .. } => crate::ui::app_icons::get(aumid),
        _ => None,
    };
    match app {
        Some(bmp) => p.scaled_image(&bmp, RectF { x: tile.x + 4.0, y: tile.y + 4.0, w: 32.0, h: 32.0 }),
        None => {
            p.round_rect(tile, 12.0, Rgba(accent.0, accent.1, accent.2, 0x2E));
            p.icon(c.glyph, tile, 18.0, accent);
        }
    }

    let text_x = tile.x + tile.w + 12.0;
    let text_w = r.x + r.w - 16.0 - text_x;
    let title = TextStyle { size: 13.0, weight: 600, color: theme.text, ..TextStyle::default() };
    let sub = TextStyle { size: 12.0, weight: 400, color: theme.subtext, ..TextStyle::default() };
    p.text(&c.title, RectF { x: text_x, y: r.y + 10.0, w: text_w, h: 20.0 }, &title);
    p.text(&c.detail, RectF { x: text_x, y: r.y + 30.0, w: text_w, h: 18.0 }, &sub);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notification_says_who_it_is_from_and_what() {
        let lines = |title, body| {
            let (a, b) = notification_lines("QQ", title, body);
            format!("{a}|{b}")
        };
        assert_eq!(lines("My phone", "123"), "QQ · My phone|123");
        assert_eq!(lines("My phone", "\n first \nsecond"), "QQ · My phone|first");
        assert_eq!(lines("My phone", ""), "QQ|My phone");
        assert_eq!(lines("QQ", "123"), "QQ|123");
        assert_eq!(lines("", "123"), "QQ|123");
    }

    #[test]
    fn volume_content_shows_percent_and_mute_glyph() {
        let c = popup_content(&PopupKind::Volume { level: 0.42, muted: false });
        assert_eq!((c.title.as_str(), c.detail.as_str(), c.level), ("Volume", "42%", Some(0.42)));
        let m = popup_content(&PopupKind::Volume { level: 0.42, muted: true });
        assert_eq!((m.glyph, m.detail.as_str()), ('\u{E74F}', "Muted"));
    }

    #[test]
    fn a_device_or_network_that_goes_away_says_disconnected() {
        // #74, with names made up here.
        let b = popup_content(&PopupKind::BluetoothGone { name: "Buds".into() });
        assert_eq!((b.glyph, b.title.as_str(), b.detail.as_str()), ('\u{E702}', "Buds", "Disconnected"));
        let on = popup_content(&PopupKind::Wifi { name: "Home".into(), connected: true });
        assert_eq!((on.title.as_str(), on.detail.as_str()), ("Home", "Connected"));
        let off = popup_content(&PopupKind::Wifi { name: "Home".into(), connected: false });
        assert_eq!(off.detail, "Disconnected");
        for k in [PopupKind::BluetoothGone { name: "x".into() }, PopupKind::Wifi { name: "x".into(), connected: true }] {
            assert_eq!(k.size(), SizeClass::Popup);
        }
    }

    #[test]
    fn bluetooth_content_shows_battery_when_known() {
        let c = popup_content(&PopupKind::Bluetooth { name: "Buds".into(), battery: Some(80) });
        assert_eq!((c.title.as_str(), c.detail.as_str(), c.level), ("Buds", "Connected · 80%", None));
        let n = popup_content(&PopupKind::Bluetooth { name: "Mouse".into(), battery: None });
        assert_eq!(n.detail, "Connected");
    }

    #[test]
    fn caps_and_mic_content() {
        assert_eq!(popup_content(&PopupKind::Caps(true)).detail, "On");
        assert_eq!(popup_content(&PopupKind::Mic(true)).glyph, '\u{EC54}');
        assert_eq!(popup_content(&PopupKind::Brightness(BrightnessPopup::new(70, 0))).level, Some(0.7));
    }

    #[test]
    fn rapid_brightness_changes_update_one_row() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Brightness(BrightnessPopup::new(20, 0)), 0, 1000, 5000);
        q.push(PopupKind::Brightness(BrightnessPopup::new(30, 100)), 100, 1000, 5000);
        q.push(PopupKind::Brightness(BrightnessPopup::new(45, 300)), 300, 1000, 5000);
        let p = match q.current(1299) {
            Some(PopupKind::Brightness(p)) => p.clone(),
            _ => panic!("brightness should be showing"),
        };
        assert_eq!(p.levels(), [45]);
        assert_eq!(q.deadline(), Some(1300));
        assert_eq!(PopupKind::Brightness(p).size(), SizeClass::Level);
    }

    #[test]
    fn separate_brightness_adjustments_show_together_and_stay_bounded() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Brightness(BrightnessPopup::new(20, 0)), 0, 1000, 5000);
        q.push(PopupKind::Brightness(BrightnessPopup::new(30, 700)), 700, 1000, 5000);
        let p = match q.current(1699) {
            Some(PopupKind::Brightness(p)) => p.clone(),
            _ => panic!("brightness should be showing"),
        };
        assert_eq!(p.levels(), [20, 30]);
        assert_eq!(PopupKind::Brightness(p).size(), SizeClass::Levels(2));
        assert_eq!(q.deadline(), Some(1700));

        for (at, level) in [(1400, 40), (2100, 50), (2800, 60)] {
            q.push(PopupKind::Brightness(BrightnessPopup::new(level, at)), at, 1000, 5000);
        }
        let p = match q.current(3799) {
            Some(PopupKind::Brightness(p)) => p.clone(),
            _ => panic!("brightness should be showing"),
        };
        assert_eq!(p.levels(), [30, 40, 50, 60]);
        assert_eq!(PopupKind::Brightness(p).size(), SizeClass::Levels(4));
    }

    #[test]
    fn brightness_rows_fit_the_dynamic_height_without_overlap() {
        let r = RectF { x: 10.0, y: 20.0, w: 230.0, h: 128.0 };
        let rows: Vec<RectF> = (0..MAX_BRIGHTNESS_ROWS).map(|i| brightness_row(r, i)).collect();
        assert_eq!(rows[0].y, r.y + 4.0);
        assert_eq!(rows.last().unwrap().y + rows.last().unwrap().h, r.y + r.h - 4.0);
        for pair in rows.windows(2) {
            assert_eq!(pair[0].y + pair[0].h, pair[1].y);
        }
        for row in rows {
            assert!(row.x >= r.x && row.x + row.w <= r.x + r.w);
            assert!(row.y >= r.y && row.y + row.h <= r.y + r.h);
        }
    }

    #[test]
    fn a_waiting_brightness_popup_also_merges_its_adjustments() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1000, 5000);
        q.push(PopupKind::Brightness(BrightnessPopup::new(10, 100)), 100, 1000, 5000);
        q.push(PopupKind::Brightness(BrightnessPopup::new(25, 200)), 200, 1000, 5000);
        q.push(PopupKind::Brightness(BrightnessPopup::new(80, 800)), 800, 1000, 5000);
        let p = match q.current(1800) {
            Some(PopupKind::Brightness(p)) => p.clone(),
            _ => panic!("brightness should follow caps lock"),
        };
        assert_eq!(p.levels(), [25, 80]);
    }

    #[test]
    fn same_kind_replaces_and_extends() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Volume { level: 0.2, muted: false }, 0, 1500, 5000);
        q.push(PopupKind::Volume { level: 0.4, muted: false }, 1000, 1500, 5000);
        assert_eq!(q.current(2400), Some(&PopupKind::Volume { level: 0.4, muted: false }));
        assert_eq!(q.current(2600), None);
    }

    #[test]
    fn different_kind_queues_fifo() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1500, 5000);
        q.push(PopupKind::Mic(true), 100, 1500, 5000);
        assert_eq!(q.current(200), Some(&PopupKind::Caps(true)));
        assert_eq!(q.current(1600), Some(&PopupKind::Mic(true)));
        assert_eq!(q.current(3200), None);
    }

    #[test]
    fn two_reminders_for_the_same_time_both_show() {
        let r = |what: &str| PopupKind::Reminder { what: what.into(), when: "Today, 18:00".into() };
        let mut q = PopupQueue::default();
        q.push(r("a"), 0, 1000, 5000);
        q.push(r("b"), 0, 1000, 5000);
        q.push(r("c"), 0, 1000, 5000);
        assert_eq!(q.current(REMINDER_MS - 1), Some(&r("a")));
        assert_eq!(q.current(REMINDER_MS + 1), Some(&r("b")));
        assert_eq!(q.current(2 * REMINDER_MS + 1), Some(&r("c")));
    }

    #[test]
    fn opening_the_island_keeps_the_reminders_not_shown_yet() {
        let r = |what: &str| PopupKind::Reminder { what: what.into(), when: "Today, 18:00".into() };
        let mut q = PopupQueue::default();
        q.push(r("seen"), 0, 1000, 5000);
        q.push(PopupKind::Timer { minutes: 5 }, 0, 1000, 5000);
        q.push(r("next"), 0, 1000, 5000);
        assert_eq!(q.clear(), [r("next")]);
        assert_eq!(q.current(0), None);
    }

    #[test]
    fn the_rating_question_waits_until_it_can_be_seen_and_stays_long_enough_to_click() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1000, 5000);
        q.push(PopupKind::Rate, 0, 1000, 5000);
        assert_eq!(q.clear(), [PopupKind::Rate]);
        q.push(PopupKind::Rate, 0, 1000, 5000);
        assert_eq!(q.current(REMINDER_MS - 1), Some(&PopupKind::Rate));
        assert_eq!(q.current(REMINDER_MS + 1), None);
        assert_eq!(PopupKind::Rate.size(), SizeClass::Popup);
    }

    /// Run alone with NP_SHOTS set: it changes the app's language.
    #[test]
    #[ignore = "pictures to look at"]
    fn picture_the_rating_question_in_every_language() {
        use crate::i18n::{Lang, set};
        const H: f32 = 64.0;
        let rows = Lang::ALL.len() as f32 / 2.0;
        crate::ui::painter::shot::take("popup-rate", 780, (rows * H) as u32, |p| {
            for (i, lang) in Lang::ALL.into_iter().enumerate() {
                set(lang);
                let r = RectF { x: (i % 2) as f32 * 390.0 + 5.0, y: (i / 2) as f32 * H + 2.0, w: 380.0, h: 60.0 };
                p.round_rect(r, 28.0, Rgba(0, 0, 0, 0xFF));
                draw(p, r, &PopupKind::Rate);
            }
        });
        set(Lang::En);
    }

    #[test]
    fn the_codex_reset_popup_waits_and_keeps_the_codex_words() {
        let k = PopupKind::CodexReset;
        assert_eq!(k.size(), SizeClass::Popup);
        assert!(k.can_wait());
        assert!(!k.doubles_windows());
        let c = popup_content(&k);
        assert_eq!((c.glyph, c.title.as_str(), c.detail.as_str()), ('\u{E756}', "Codex quota reset", "The 5-hour limit has reset"));

        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1000, 5000);
        q.push(PopupKind::CodexReset, 100, 1000, 5000);
        q.push(PopupKind::CodexReset, 200, 1000, 5000);
        assert_eq!(q.clear(), [PopupKind::CodexReset], "waiting while the island is open, kept once");
        q.push(PopupKind::CodexReset, 0, 1000, 5000);
        assert_eq!(q.current(REMINDER_MS - 1), Some(&PopupKind::CodexReset));
        assert_eq!(q.current(REMINDER_MS + 1), None);
        assert!(!q.remove_notifications(REMINDER_MS + 2));
    }

    #[test]
    fn the_codex_low_and_pre_reset_popups_show_their_times_and_waits_their_turn() {
        let low = PopupKind::CodexLow { remaining: 8, reset: "17:01".into() };
        let before = PopupKind::CodexBeforeReset { reset: "17:01".into() };
        for k in [&low, &before] {
            assert_eq!(k.size(), SizeClass::Popup);
            assert!(k.can_wait());
            assert!(!k.doubles_windows());
        }
        let low_c = popup_content(&low);
        assert_eq!(
            (low_c.glyph, low_c.title.as_str(), low_c.detail.as_str()),
            ('\u{E756}', "Codex quota is low", "8% left; resets at 17:01")
        );
        let before_c = popup_content(&before);
        assert_eq!(
            (before_c.glyph, before_c.title.as_str(), before_c.detail.as_str()),
            ('\u{E756}', "Codex resets in 15 minutes", "The 5-hour limit resets at 17:01")
        );
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1000, 5000);
        q.push(low.clone(), 100, 1000, 5000);
        q.push(before.clone(), 100, 1000, 5000);
        assert_eq!(q.clear(), [low, before]);
    }

    #[test]
    fn the_codex_reset_popup_draws_in_the_popup_size() {
        let r = RectF { x: 0.0, y: 0.0, w: 380.0, h: 60.0 };
        crate::ui::painter::shot::take("popup-codex-reset", 380, 60, |p| {
            p.round_rect(r, 28.0, Rgba(0, 0, 0, 0xFF));
            draw(p, r, &PopupKind::CodexReset);
        });
    }

    /// Run alone with NP_SHOTS set: it changes the app's language.
    #[test]
    #[ignore = "pictures to look at"]
    fn picture_the_codex_reset_popup_in_every_language() {
        use crate::i18n::{Lang, set};
        const H: f32 = 64.0;
        let rows = Lang::ALL.len() as f32 / 2.0;
        crate::ui::painter::shot::take("popup-codex-reset-langs", 780, (rows * H) as u32, |p| {
            for (i, lang) in Lang::ALL.into_iter().enumerate() {
                set(lang);
                let r = RectF { x: (i % 2) as f32 * 390.0 + 5.0, y: (i / 2) as f32 * H + 2.0, w: 380.0, h: 60.0 };
                p.round_rect(r, 28.0, Rgba(0, 0, 0, 0xFF));
                draw(p, r, &PopupKind::CodexReset);
            }
        });
        set(Lang::En);
    }

    #[test]
    fn expired_popup_advances() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Brightness(BrightnessPopup::new(50, 0)), 0, 1000, 5000);
        q.push(PopupKind::Caps(false), 0, 1000, 5000);
        assert_eq!(q.current(1001), Some(&PopupKind::Caps(false)));
        assert!(q.deadline().is_some());
    }

    #[test]
    fn error_uses_5000ms() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Error("bad".into()), 0, 1500, 5000);
        assert!(q.current(4999).is_some());
        assert!(q.current(5001).is_none());
    }

    #[test]
    fn bluetooth_keeps_its_3000ms() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Bluetooth { name: "Buds".into(), battery: Some(80) }, 0, 1500, 5000);
        assert!(q.current(2999).is_some());
        assert!(q.current(3001).is_none());
    }

    #[test]
    fn notification_uses_its_own_time_and_a_replacement_restarts_it() {
        let notice = |title: &str| PopupKind::Notification { app: "Mail".into(), title: title.into(), body: String::new(), aumid: "a.b".into() };
        let mut q = PopupQueue::default();
        q.push(notice("first"), 0, 1500, 5000);
        assert_eq!(q.current(4999), Some(&notice("first")));
        q.push(notice("second"), 2000, 1500, 5000);
        assert_eq!(q.current(6999), Some(&notice("second")));
        assert_eq!(q.current(7000), None);

        q.push(notice("short"), 10_000, 1500, 1000);
        assert_eq!(q.current(10_999), Some(&notice("short")));
        assert_eq!(q.current(11_000), None);
        q.push(notice("long"), 20_000, 1500, 15_000);
        assert_eq!(q.current(34_999), Some(&notice("long")));
        assert_eq!(q.current(35_000), None);
    }

    #[test]
    fn queued_notification_starts_its_own_time_when_the_previous_popup_ends() {
        let notice = PopupKind::Notification { app: "Mail".into(), title: "Hello".into(), body: String::new(), aumid: "a.b".into() };
        let mut q = PopupQueue::default();
        q.push(PopupKind::Volume { level: 0.5, muted: false }, 0, 1500, 5000);
        q.push(notice.clone(), 100, 1500, 5000);
        assert_eq!(q.current(1500), Some(&notice));
        assert_eq!(q.deadline(), Some(6500));
        assert_eq!(q.current(6499), Some(&notice));
        assert_eq!(q.current(6500), None);
    }

    #[test]
    fn same_kind_waiting_in_queue_is_updated_in_place() {
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1000, 5000);
        q.push(PopupKind::Volume { level: 0.1, muted: false }, 0, 1000, 5000);
        q.push(PopupKind::Volume { level: 0.9, muted: false }, 10, 1000, 5000);
        assert_eq!(q.current(1001), Some(&PopupKind::Volume { level: 0.9, muted: false }));
    }

    #[test]
    fn replacing_a_waiting_notification_uses_the_new_duration() {
        let notice = |title: &str| PopupKind::Notification {
            app: "Mail".into(),
            title: title.into(),
            body: String::new(),
            aumid: "a.b".into(),
        };
        let reminder = PopupKind::Reminder { what: "Stand up".into(), when: "10:00".into() };
        let mut q = PopupQueue::default();
        q.push(reminder, 0, 1000, 5000);
        q.push(notice("first"), 100, 1000, 5000);
        q.push(notice("second"), 200, 1000, 1000);
        assert_eq!(q.current(REMINDER_MS), Some(&notice("second")));
        assert_eq!(q.deadline(), Some(REMINDER_MS + 1000));
    }

    #[test]
    fn waiting_notification_is_dropped_when_dnd_turns_on_while_reminders_stay() {
        let notice = PopupKind::Notification { app: "Mail".into(), title: "Private".into(), body: "Body".into(), aumid: "a.b".into() };
        let reminder = PopupKind::Reminder { what: "Stand up".into(), when: "10:00".into() };
        let mut q = PopupQueue::default();
        q.push(PopupKind::Volume { level: 0.5, muted: false }, 0, 1000, 5000);
        q.push(notice, 100, 1000, 5000);
        q.push(reminder.clone(), 200, 1000, 5000);

        let no_notices = |k: &PopupKind| !matches!(k, PopupKind::Notification { .. });
        // Still showing volume: no check yet.
        assert_eq!(q.current_allowed(999, no_notices), Some(&PopupKind::Volume { level: 0.5, muted: false }));
        // Volume expires after DND turned on: waiting notification is dropped,
        // and the waiting reminder shows right away with its full duration.
        assert_eq!(q.current_allowed(1000, no_notices), Some(&reminder));
        assert_eq!(q.deadline(), Some(1000 + REMINDER_MS));
    }

    #[test]
    fn waiting_notification_shows_when_dnd_stays_off_and_does_not_recheck_every_frame() {
        let notice = PopupKind::Notification { app: "Mail".into(), title: "Hello".into(), body: String::new(), aumid: "a.b".into() };
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1000, 5000);
        q.push(notice.clone(), 100, 1000, 5000);

        let mut checks = 0;
        assert_eq!(q.current_allowed(1000, |_| { checks += 1; true }), Some(&notice));
        assert_eq!(checks, 1);
        assert_eq!(q.deadline(), Some(1000 + 5000));
        // Redraw frames while showing must not re-query Windows.
        for t in [1016, 1500, 1000 + 5000 - 1] {
            assert_eq!(q.current_allowed(t, |_| { checks += 1; false }), Some(&notice));
        }
        assert_eq!(checks, 1);
    }

    #[test]
    fn waiting_notification_alone_leaves_queue_empty_when_suppressed() {
        let notice = PopupKind::Notification { app: "Mail".into(), title: "Private".into(), body: String::new(), aumid: "a.b".into() };
        let mut q = PopupQueue::default();
        q.push(PopupKind::Caps(true), 0, 1000, 5000);
        q.push(notice, 100, 1000, 5000);
        assert_eq!(q.current_allowed(1000, |k| !matches!(k, PopupKind::Notification { .. })), None);
        assert_eq!(q.deadline(), None);
    }

    #[test]
    fn disabling_notifications_removes_waiting_and_showing_banners_only() {
        let notice = PopupKind::Notification { app: "Mail".into(), title: "Private".into(), body: String::new(), aumid: "a.b".into() };
        let reminder = PopupKind::Reminder { what: "Stand up".into(), when: "10:00".into() };
        let mut q = PopupQueue::default();
        q.push(PopupKind::Volume { level: 0.5, muted: false }, 0, 1000, 5000);
        q.push(notice.clone(), 100, 1000, 5000);
        assert!(q.remove_notifications(500));
        assert_eq!(q.current(999), Some(&PopupKind::Volume { level: 0.5, muted: false }));
        assert_eq!(q.current(1000), None, "the queued notification was removed");

        let mut q = PopupQueue::default();
        q.push(notice, 0, 1000, 5000);
        q.push(reminder.clone(), 100, 1000, 5000);
        assert!(q.remove_notifications(700));
        assert_eq!(q.current(700), Some(&reminder));
        assert_eq!(q.deadline(), Some(700 + REMINDER_MS));
        assert!(!q.remove_notifications(701), "nothing is removed twice");
    }
}
