//! Settings' app pickers (#27): which assistants the AI tab shows, adding
//! the user's own, and the music player the island follows.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

use super::widgets::{self, INSET, Pointer, faint};
use crate::ai::{self, LINKS};
use crate::config::{AiApp, AiCfg, Config};
use crate::i18n::tr;
use crate::layout::RectF;
use crate::log;
use crate::ui::painter::{Painter, TextStyle};

/// What a press does here.
#[derive(Clone, Debug, PartialEq)]
pub enum AppsHit {
    /// A built-in assistant shown (true) or hidden.
    Show(&'static str, bool),
    /// Takes the user's own assistant number `n` away.
    Remove(usize),
    Add(AiApp),
    Paste,
    /// The player to follow; "" = the one playing.
    Player(String),
    /// Remove website icons kept in the local cache.
    ClearFavicons,
}

/// From the row's top to the first chip; chips' least width, height and gap.
pub(super) const TOP: f32 = 60.0;
const CHIP_W: f32 = 150.0;
const CHIP_H: f32 = 42.0;
const GAP: f32 = 10.0;
pub(super) const LINE_H: f32 = 20.0;
const BUTTON_H: f32 = 30.0;
/// Under the last thing in a row.
pub(super) const BOTTOM: f32 = 20.0;

fn in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + GAP) / (CHIP_W + GAP)).max(1.0) as usize
}

/// Chip number `i`, the chips sharing the card's width.
pub(super) fn chip_at(r: RectF, top: f32, i: usize) -> RectF {
    let n = in_row(r.w);
    let w = (r.w - 2.0 * INSET - (n - 1) as f32 * GAP) / n as f32;
    RectF { x: r.x + INSET + (i % n) as f32 * (w + GAP), y: top + (i / n) as f32 * (CHIP_H + GAP), w, h: CHIP_H }
}

pub(super) fn grid_h(count: usize, w: f32) -> f32 {
    if count == 0 { 0.0 } else { count.div_ceil(in_row(w)) as f32 * (CHIP_H + GAP) - GAP }
}

pub(super) fn note(p: &mut Painter, r: RectF, y: f32, words: &str) {
    let st = TextStyle { size: 12.0, color: faint(0x80), ..TextStyle::default() };
    p.text(words, RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: LINE_H }, &st);
}

// --- Which assistants the AI tab shows ---------------------------------

pub fn assistants_height(cfg: &Config, w: f32) -> f32 {
    let hidden = hidden_links(cfg).len();
    let shown = visible_assistants(cfg);
    let hidden_h = if hidden > 0 { 10.0 + LINE_H + 8.0 + grid_h(hidden, w) } else { 0.0 };
    TOP + grid_h(shown, w) + if full_note(cfg) { 10.0 + LINE_H } else { 0.0 } + hidden_h + BOTTOM
}

fn full_note(cfg: &Config) -> bool {
    ai::tiles(&cfg.ai).len() >= ai::MAX_TILES && LINKS.iter().any(|link| ai::is_hidden(&cfg.ai, link.id))
}

fn visible_assistants(cfg: &Config) -> usize {
    LINKS.iter().filter(|link| !ai::is_hidden(&cfg.ai, link.id)).count() + cfg.ai.apps.len()
}

fn hidden_links(cfg: &Config) -> Vec<&'static ai::Link> {
    LINKS.iter().filter(|link| ai::is_hidden(&cfg.ai, link.id)).collect()
}

/// An explicit checkbox makes it clear whether a built-in assistant is shown.
fn assistant_chip(p: &mut Painter, ptr: &Pointer, r: RectF, name: &str, shown: bool) {
    let look = ptr.look(r);
    let accent = p.theme.accent;
    if shown {
        p.round_rect(r, widgets::R_CONTROL, crate::config::Rgba(accent.0, accent.1, accent.2, if look == widgets::Look::Pressed { 0x20 } else { 0x2C }));
        p.round_rect_stroke(r, widgets::R_CONTROL, 1.5, accent);
    } else {
        p.round_rect(r, widgets::R_CONTROL, widgets::lit(0x0B, look));
        p.round_rect_stroke(r, widgets::R_CONTROL, 1.0, faint(if look == widgets::Look::Idle { 0x10 } else { 0x20 }));
    }
    let tick = RectF { x: r.x + 12.0, w: 18.0, ..r };
    p.icon(if shown { '\u{E73A}' } else { '\u{E739}' }, tick, 14.0, if shown { accent } else { faint(0xD0) });
    let st = TextStyle { size: 12.5, weight: if shown { 600 } else { 400 }, color: if shown { widgets::ink() } else { faint(0xD8) }, ..TextStyle::default() };
    p.text(name, RectF { x: r.x + 38.0, w: (r.w - 72.0).max(0.0), ..r }, &st);
}

/// Shown assistants with checkboxes and × controls, then a restore area for
/// hidden built-ins and the user's own entries with ×.
pub fn draw_assistants(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &Config, hits: &mut Vec<(RectF, AppsHit)>) {
    let top = r.y + TOP;
    let mut i = 0;
    for entry in ai::ordered_entries(&cfg.ai) {
        if let ai::Entry::BuiltIn(link) = entry
            && ai::is_hidden(&cfg.ai, link.id)
        {
            continue;
        }
        let chip = chip_at(r, top, i);
        i += 1;
        match entry {
            ai::Entry::BuiltIn(link) => {
                assistant_chip(p, ptr, chip, link.name, true);
                hits.push((chip, AppsHit::Show(link.id, false)));
                let x = RectF { x: chip.x + chip.w - 30.0, w: 26.0, ..chip };
                widgets::cross(p, ptr, x, 9.0);
                hits.push((x, AppsHit::Show(link.id, false)));
            }
            ai::Entry::Own(j, app) => {
                let kind = if ai::is_site(&app.target) { tr("Website") } else { tr("App") };
                widgets::own_chip(p, ptr, chip, &app.name, Some(kind));
                let x = RectF { x: chip.x + chip.w - 30.0, w: 26.0, ..chip };
                widgets::cross(p, ptr, x, 9.0);
                hits.push((x, AppsHit::Remove(j)));
            }
        }
    }
    if full_note(cfg) {
        let y = top + grid_h(visible_assistants(cfg), r.w) + 10.0;
        note(p, r, y, tr("The AI tab is full. Hide or remove another assistant first."));
    }
    let hidden = hidden_links(cfg);
    if !hidden.is_empty() {
        let mut y = top + grid_h(visible_assistants(cfg), r.w);
        if full_note(cfg) {
            y += 10.0 + LINE_H;
        }
        y += 10.0;
        let st = TextStyle { size: 12.0, weight: 600, color: faint(0xA8), ..TextStyle::default() };
        p.text(tr("Hidden assistants"), RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: LINE_H }, &st);
        y += LINE_H + 8.0;
        for (index, link) in hidden.into_iter().enumerate() {
            let chip = chip_at(r, y, index);
            widgets::chip(p, ptr, chip, link.name, Some(tr("Click to show again")), false);
            hits.push((chip, AppsHit::Show(link.id, true)));
        }
    }
}

fn keeps_a_tile(cfg: &Config, apps: Vec<AiApp>, hidden: Vec<String>) -> bool {
    let next = AiCfg { apps, hidden, ..cfg.ai.clone() };
    !ai::tiles(&next).is_empty()
}

/// `ai.hidden` after showing or hiding `id`; the last tile shown stays.
pub fn hidden_after(cfg: &Config, id: &str, show: bool) -> Option<Vec<String>> {
    let was_hidden = ai::is_hidden(&cfg.ai, id);
    if show && was_hidden && !ai::has_room(&cfg.ai) {
        return None;
    }
    let list: Vec<String> = if show {
        cfg.ai.hidden.iter().filter(|h| *h != id).cloned().collect()
    } else if was_hidden {
        cfg.ai.hidden.clone()
    } else {
        cfg.ai.hidden.iter().cloned().chain([id.to_string()]).collect()
    };
    (show || keeps_a_tile(cfg, cfg.ai.apps.clone(), list.clone())).then_some(list)
}

/// `ai.apps` without `index`, unless that would leave the AI tab empty.
pub fn apps_after_removing(cfg: &Config, index: usize) -> Option<Vec<AiApp>> {
    let mut apps = cfg.ai.apps.clone();
    if index >= apps.len() {
        return None;
    }
    apps.remove(index);
    keeps_a_tile(cfg, apps.clone(), cfg.ai.hidden.clone()).then_some(apps)
}

// --- Adding one's own ---------------------------------------------------

/// The apps Windows lists (name, AppUserModelID), once read.
static APPS: Mutex<Option<Vec<(String, String)>>> = Mutex::new(None);
static LOOKING: AtomicBool = AtomicBool::new(false);

/// Reads the apps on this PC again, on a thread of its own.
pub fn look_again() {
    if LOOKING.swap(true, Ordering::SeqCst) {
        return;
    }
    if let Ok(mut a) = APPS.lock() {
        *a = None;
    }
    let spawned = std::thread::Builder::new().name("settings-apps".into()).spawn(|| {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let list = crate::search::shell::app_list();
        if let Ok(mut a) = APPS.lock() {
            *a = Some(list);
        }
        LOOKING.store(false, Ordering::SeqCst);
    });
    if let Err(e) = spawned {
        log::debug(&format!("settings apps: {e}"));
        LOOKING.store(false, Ordering::SeqCst);
    }
}

/// Whether the apps are still being read.
pub fn looking() -> bool {
    LOOKING.load(Ordering::SeqCst)
}

/// What shows in the found part: the apps not added yet, or a line saying why none.
#[derive(Debug, PartialEq)]
enum Found {
    Apps(Vec<AiApp>),
    Words(&'static str),
}

fn found_part(cfg: &Config) -> Found {
    if !ai::has_room(&cfg.ai) {
        return Found::Words(k!("The AI tab is full: hide one to add another."));
    }
    match APPS.lock().ok().as_deref() {
        Some(Some(apps)) => found_among(apps, &cfg.ai),
        _ => Found::Words(k!("Looking for apps on this PC\u{2026}")),
    }
}

fn found_among(apps: &[(String, String)], cfg: &AiCfg) -> Found {
    let new = ai::found(apps, cfg);
    if !new.is_empty() {
        return Found::Apps(new);
    }
    // Without the user's own list, those added already are found too.
    if ai::found(apps, &AiCfg::default()).is_empty() {
        Found::Words(k!("No AI apps found on this PC."))
    } else {
        Found::Words(k!("The AI apps on this PC are all in the AI tab."))
    }
}

pub fn add_height(cfg: &Config, w: f32) -> f32 {
    let part = match found_part(cfg) {
        Found::Apps(list) => grid_h(list.len(), w),
        Found::Words(_) => LINE_H,
    };
    TOP + part + GAP + LINE_H + 8.0 + BUTTON_H + BOTTOM
}

/// The assistants found on this PC, then Paste link; `said` is what the
/// last paste found wrong.
pub fn draw_add(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &Config, said: Option<&str>, hits: &mut Vec<(RectF, AppsHit)>) {
    let top = r.y + TOP;
    let mut y = top;
    match found_part(cfg) {
        Found::Apps(list) => {
            for (i, a) in list.iter().enumerate() {
                let chip = chip_at(r, top, i);
                widgets::chip(p, ptr, chip, &a.name, Some(tr("Click to add")), false);
                hits.push((chip, AppsHit::Add(a.clone())));
            }
            y += grid_h(list.len(), r.w);
        }
        Found::Words(w) => {
            note(p, r, y, tr(w));
            y += LINE_H;
        }
    }
    y += GAP;
    note(p, r, y, tr("Or copy a website's link or a program's path, then press Paste link."));
    y += LINE_H + 8.0;
    if ai::has_room(&cfg.ai) {
        let b = widgets::button(p, ptr, r.x + INSET, y, tr("Paste link"));
        hits.push((b, AppsHit::Paste));
        if let Some(said) = said {
            let st = TextStyle { size: 12.0, color: faint(0xB0), ..TextStyle::default() };
            p.text(said, RectF { x: b.x + b.w + 12.0, y: y + 5.0, w: r.x + r.w - INSET - b.x - b.w - 12.0, h: LINE_H }, &st);
        }
    }
}

/// `ai.apps` with `new` added at the end, unless it is there already or
/// the tab is full.
pub fn apps_after_adding(cfg: &Config, new: AiApp) -> Option<Vec<AiApp>> {
    let there = cfg.ai.apps.iter().any(|a| a.target.eq_ignore_ascii_case(&new.target));
    (!there && ai::has_room(&cfg.ai) && ai::opens(&new.target)).then(|| cfg.ai.apps.iter().cloned().chain([new]).collect())
}

// --- The music player to follow -----------------------------------------

/// The players to pick from: those seen with music, and the chosen one.
fn players(cfg: &Config) -> Vec<String> {
    let mut list = crate::music::session::players_seen();
    let chosen = &cfg.music.player;
    if !chosen.is_empty() && !list.iter().any(|p| p.eq_ignore_ascii_case(chosen)) {
        list.push(chosen.clone());
    }
    list
}

pub fn player_height(cfg: &Config, w: f32) -> f32 {
    let n = players(cfg).len();
    TOP + grid_h(n + 1, w) + if n == 0 { GAP + LINE_H } else { 0.0 } + BOTTOM
}

pub fn draw_player(p: &mut Painter, ptr: &Pointer, r: RectF, cfg: &Config, hits: &mut Vec<(RectF, AppsHit)>) {
    let top = r.y + TOP;
    let chosen = &cfg.music.player;
    let auto = chip_at(r, top, 0);
    widgets::chip(p, ptr, auto, tr("Automatic"), Some(tr("The one playing")), chosen.is_empty());
    hits.push((auto, AppsHit::Player(String::new())));
    let list = players(cfg);
    for (i, id) in list.iter().enumerate() {
        let chip = chip_at(r, top, i + 1);
        let name = crate::music::panel::app_name(id);
        widgets::chip(p, ptr, chip, &name, None, id.eq_ignore_ascii_case(chosen));
        hits.push((chip, AppsHit::Player(id.clone())));
    }
    if list.is_empty() {
        note(p, r, top + CHIP_H + GAP, tr("Apps show up here once they play something."));
    }
}

pub fn favicons_height() -> f32 {
    TOP + 2.0 * LINE_H + GAP + BUTTON_H + BOTTOM
}

/// Explains the website icon setting and clears only PixelPerch's local
/// icon cache. The network toggle itself is the ordinary switch above.
pub fn draw_favicons(p: &mut Painter, ptr: &Pointer, r: RectF, hits: &mut Vec<(RectF, AppsHit)>) {
    let top = r.y + TOP;
    note(p, r, top, tr("When on, only websites shown in the AI tab are contacted."));
    note(p, r, top + LINE_H, tr("Requests stay on each site's own address; icons are saved in data/favicons."));
    let button = widgets::button(p, ptr, r.x + INSET, top + 2.0 * LINE_H + GAP, tr("Clear icon cache"));
    hits.push((button, AppsHit::ClearFavicons));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hiding_and_showing_an_assistant_writes_the_list_once_each() {
        let mut cfg = Config::default();
        let hidden = hidden_after(&cfg, "poe", false).expect("hidden");
        assert_eq!(hidden, vec!["poe".to_string()]);
        cfg.ai.hidden = hidden;
        assert_eq!(hidden_after(&cfg, "poe", true), Some(vec![]));
    }

    #[test]
    fn the_last_assistant_shown_stays() {
        let mut cfg = Config::default();
        cfg.ai.hidden = LINKS.iter().skip(1).map(|l| l.id.to_string()).collect();
        assert_eq!(hidden_after(&cfg, LINKS[0].id, false), None);
    }

    #[test]
    fn removing_the_last_visible_custom_assistant_is_refused() {
        let mut cfg = Config::default();
        cfg.ai.hidden = LINKS.iter().map(|link| link.id.to_string()).collect();
        cfg.ai.apps.push(AiApp { name: "Mine".into(), target: "https://mine.example/".into() });
        assert_eq!(apps_after_removing(&cfg, 0), None);

        cfg.ai.hidden.pop();
        let remaining = apps_after_removing(&cfg, 0).expect("a built-in assistant remains");
        assert!(remaining.is_empty());
    }

    #[test]
    fn showing_at_capacity_does_not_displace_a_visible_tile() {
        let mut cfg = Config::default();
        cfg.ai.apps = (0..8).map(|i| AiApp { name: format!("S{i}"), target: format!("https://s{i}.example.com/") }).collect();
        cfg.ai.hidden = vec!["poe".into()];
        let before: Vec<String> = ai::tiles(&cfg.ai).into_iter().map(|tile| tile.key).collect();
        assert_eq!(before.len(), ai::MAX_TILES);
        assert_eq!(hidden_after(&cfg, "poe", true), None);
        let after: Vec<String> = ai::tiles(&cfg.ai).into_iter().map(|tile| tile.key).collect();
        assert_eq!(after, before);
        assert_eq!(hidden_after(&cfg, "poe", false), Some(vec!["poe".into()]));
    }

    #[test]
    fn an_assistant_is_added_once_and_only_while_there_is_room() {
        let mut cfg = Config::default();
        let jan = AiApp { name: "Jan".into(), target: r"shell:AppsFolder\Jan.ai!App".into() };
        let list = apps_after_adding(&cfg, jan.clone()).expect("added");
        cfg.ai.apps = list;
        assert_eq!(apps_after_adding(&cfg, jan), None, "already there");
        cfg.ai.apps = (0..7).map(|i| AiApp { name: format!("S{i}"), target: format!("https://s{i}.example.com/") }).collect();
        assert_eq!(apps_after_adding(&cfg, AiApp { name: "X".into(), target: "https://x.example.com/".into() }), None, "full");
        assert_eq!(apps_after_adding(&Config::default(), AiApp { name: "X".into(), target: "cmd /c x".into() }), None, "not openable");
    }

    #[test]
    fn no_ai_apps_and_all_of_them_added_are_told_apart() {
        let pc = |names: &[&str]| -> Vec<(String, String)> { names.iter().map(|n| (n.to_string(), format!("{n}.app!App"))).collect() };
        let mut cfg = AiCfg::default();
        assert_eq!(found_among(&pc(&["Notepad"]), &cfg), Found::Words("No AI apps found on this PC."));
        let Found::Apps(new) = found_among(&pc(&["Notepad", "Claude"]), &cfg) else { panic!("Claude is found") };
        cfg.apps = new;
        assert_eq!(found_among(&pc(&["Notepad", "Claude"]), &cfg), Found::Words("The AI apps on this PC are all in the AI tab."));
        assert!(matches!(found_among(&pc(&["Claude", "Jan"]), &cfg), Found::Apps(l) if l.len() == 1), "one is new");
    }

    #[test]
    fn chips_stay_inside_the_card_and_heights_grow_with_them() {
        let r = RectF { x: 0.0, y: 0.0, w: 600.0, h: 400.0 };
        for i in 0..20 {
            let c = chip_at(r, TOP, i);
            assert!(c.x >= INSET - 0.01 && c.x + c.w <= r.w - INSET + 0.01);
        }
        let mut cfg = Config::default();
        let before = assistants_height(&cfg, r.w);
        cfg.ai.apps = (0..4).map(|i| AiApp { name: format!("S{i}"), target: format!("https://s{i}.example.com/") }).collect();
        assert!(assistants_height(&cfg, r.w) > before);
        cfg.ai.apps = (0..8).map(|i| AiApp { name: format!("S{i}"), target: format!("https://s{i}.example.com/") }).collect();
        cfg.ai.hidden = vec!["poe".into()];
        assert_eq!(
            assistants_height(&cfg, r.w),
            TOP + grid_h(21, r.w) + 10.0 + LINE_H + 10.0 + LINE_H + 8.0 + grid_h(1, r.w) + BOTTOM
        );
    }

    #[test]
    fn hidden_builtins_move_to_the_restore_area_and_visible_cards_have_crosses() {
        let mut cfg = Config::default();
        cfg.ai.hidden = vec!["claude".into(), "gemini".into()];
        let area = RectF { x: 0.0, y: 0.0, w: 600.0, h: assistants_height(&cfg, 600.0) };
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("settings-ai-hidden-assistants", 600, area.h.ceil() as u32, |p| {
            draw_assistants(p, &Pointer::default(), area, &cfg, &mut hits);
        });
        assert!(hits.iter().any(|(_, hit)| matches!(hit, AppsHit::Show("claude", true))));
        assert!(hits.iter().any(|(_, hit)| matches!(hit, AppsHit::Show("gemini", true))));
        assert!(!hits.iter().any(|(_, hit)| matches!(hit, AppsHit::Show("claude", false))));
        let chatgpt: Vec<RectF> = hits
            .iter()
            .filter_map(|(rect, hit)| matches!(hit, AppsHit::Show("chatgpt", false)).then_some(*rect))
            .collect();
        assert_eq!(chatgpt.len(), 2, "one card checkbox and one cross control");
        assert_ne!(chatgpt[0], chatgpt[1]);
        assert!(chatgpt[1].x > chatgpt[0].x && chatgpt[1].w < chatgpt[0].w);
    }
}
