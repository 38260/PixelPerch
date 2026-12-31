//! The File shelf tab: what is on it, and where to drop while files are
//! dragged over the island.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use windows::Win32::Graphics::Direct2D::ID2D1Bitmap1;
use windows::Win32::System::Ole::{DROPEFFECT_COPY, DROPEFFECT_NONE};

use super::{Group, GroupError, GroupView, Item, News, Shelf, add_group, delete_group, look, move_item, rename_group, same, visible_indices, with, without_moved, GROUP_NAME_MAX};
use crate::clipboard::dragout::{self, DragPayload};
use crate::config::{Rgba, data_dir};
use crate::events::{AppEvent, EventSender};
use crate::i18n::{tr, trf};
use crate::layout::RectF;
use crate::panels::{Ctx, Panel, PanelId};
use crate::render::image::upload_pbgra;
use crate::search::shell::show_in_folder;
use crate::tools::panel::fitted;
use crate::ui::hit::{Action, HitRegion};
use crate::ui::field::Field;
use crate::ui::painter::{Align, Painter, TextStyle};
use crate::{kept, log, tools};

const HEAD: f32 = 26.0;
const GROUP_ROW_H: f32 = 30.0;
const GROUP_GAP: f32 = 5.0;
const TILE_H: f32 = 81.0;
const MIN_TILE_VIEW: f32 = 56.0;
/// Tiles are at least this wide; they share what is left.
const TILE_MIN: f32 = 80.0;
const GAP: f32 = 6.0;
const PICTURE: f32 = 44.0;
const SWITCH_W: f32 = 112.0;
const RADIUS: f32 = 14.0;
/// How much of the width the shelf has while files that can be converted are
/// over the island.
const KEEP_PART: f32 = 0.6;
/// Explorer moves files after the drop.
const MOVED_AFTER: Duration = Duration::from_millis(1500);

const GLYPH_SHELF: char = '\u{E7B8}';
const GLYPH_CONVERT: char = '\u{E90F}';
const GLYPH_FILE: char = '\u{E7C3}';
const GLYPH_REMOVE: char = '\u{E711}';
const GLYPH_ALL: char = '\u{E7C2}';
const GLYPH_DRAG: char = '\u{E700}';

#[derive(Clone, Debug, PartialEq)]
pub enum ShelfAction {
    /// Show it in its folder; held and moved, it is dragged out.
    Show(String),
    Drag(String),
    Remove(String),
    /// Held and moved, all of them are dragged out.
    All,
    DragAll,
    /// Move what is dragged out, or copy it.
    Moves(bool),
    Clear,
    View(GroupView),
    GroupNew,
    GroupRename(u32),
    GroupDelete(u32),
    /// A tile's drag handle; the panel keeps this drag inside the shelf.
    Handle(String),
}

#[derive(Clone, Debug, PartialEq)]
enum DropTarget {
    Group(GroupView),
    Tile { path: String, after: bool },
}

struct GroupEdit {
    target: Option<u32>,
    field: Field,
}

struct GroupDrag {
    path: String,
    target: Option<DropTarget>,
}

struct GroupSlot {
    rect: RectF,
    label: String,
    action: ShelfAction,
    selected: bool,
    accent: bool,
}

#[derive(Default)]
pub struct ShelfPanel {
    items: Vec<Item>,
    moves: bool,
    groups: Vec<Group>,
    view: GroupView,
    /// Where they are kept, once read.
    file: Option<PathBuf>,
    pictures: HashMap<String, ID2D1Bitmap1>,
    gone: HashSet<String>,
    /// Files are over the island (and can be converted).
    dragged: Option<bool>,
    /// Where the pointer is, and the tab as drawn last.
    at: (f32, f32),
    area: RectF,
    scroll: f32,
    trouble: Option<&'static str>,
    group_edit: Option<GroupEdit>,
    group_rects: Vec<(RectF, GroupView)>,
    group_buttons: Vec<(RectF, ShelfAction)>,
    tile_rects: Vec<(RectF, String)>,
    handles: Vec<(RectF, String)>,
    group_h: f32,
    group_content_h: f32,
    group_scroll: f32,
    drag: Option<GroupDrag>,
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn group_message(e: GroupError) -> &'static str {
    match e {
        GroupError::Empty => k!("Group name can't be empty"),
        GroupError::TooLong => k!("Group name is too long"),
        GroupError::Duplicate => k!("A group with that name already exists"),
        GroupError::Missing => k!("That group no longer exists"),
    }
}

fn group_edit_field(target: Option<u32>, name: String) -> Field {
    let mut field = Field::with_room(GROUP_NAME_MAX);
    field.text = name;
    if target.is_some() {
        // Renaming starts with the old name selected, so typing replaces it.
        field.on_char('\u{1}', windows::Win32::Foundation::HWND::default());
    }
    field
}

fn layout_groups(
    p: &Painter,
    area: RectF,
    view: GroupView,
    groups: &[Group],
    editing: bool,
) -> (Vec<GroupSlot>, Option<RectF>, f32) {
    let st = TextStyle { size: 12.0, weight: 600, align: Align::Center, ..TextStyle::default() };
    let top = area.y + HEAD + 4.0;
    let (mut x, mut y) = (area.x, top);
    let mut slots = Vec::new();
    let mut place = |label: String, action: ShelfAction, selected: bool, accent: bool| {
        let width = p.text_width(&label, &st).ceil() + 22.0;
        if x > area.x && x + width > area.x + area.w {
            x = area.x;
            y += GROUP_ROW_H;
        }
        let rect = RectF { x, y: y + 2.0, w: width, h: 26.0 };
        x += width + GROUP_GAP;
        slots.push(GroupSlot { rect, label, action, selected, accent });
    };
    let mut chips = vec![(tr("All").to_string(), GroupView::All), (tr("Ungrouped").to_string(), GroupView::Ungrouped)];
    chips.extend(groups.iter().map(|group| (group.name.clone(), GroupView::Group(group.id))));
    for (label, target) in chips {
        place(label, ShelfAction::View(target), view == target, false);
    }
    place(tr("New group").into(), ShelfAction::GroupNew, false, true);
    if let GroupView::Group(id) = view {
        place(tr("Rename").into(), ShelfAction::GroupRename(id), false, false);
        place(tr("Delete").into(), ShelfAction::GroupDelete(id), false, false);
    }
    let edit_rect = editing.then(|| {
        if x > area.x {
            x = area.x;
            y += GROUP_ROW_H;
        }
        let rect = RectF { x, y: y + 1.0, w: 230.0, h: 26.0 };
        y += GROUP_ROW_H;
        rect
    });
    let height = (y + GROUP_ROW_H - top).max(GROUP_ROW_H + 2.0);
    (slots, edit_rect, height)
}

/// Where to drop to keep files, and to convert them.
fn zones(area: RectF, convert: bool) -> (RectF, Option<RectF>) {
    if !convert {
        return (area, None);
    }
    let w = (area.w - GAP) * KEEP_PART;
    (RectF { w, ..area }, Some(RectF { x: area.x + w + GAP, w: area.w - w - GAP, ..area }))
}

fn visible_part(rect: RectF, clip: RectF) -> Option<RectF> {
    let left = rect.x.max(clip.x);
    let top = rect.y.max(clip.y);
    let right = (rect.x + rect.w).min(clip.x + clip.w);
    let bottom = (rect.y + rect.h).min(clip.y + clip.h);
    (right > left && bottom > top).then_some(RectF { x: left, y: top, w: right - left, h: bottom - top })
}

/// A glyph, a title and a line below it, in the middle of `r`.
/// How wide the Copy / Move switch is: each half fits the longer word.
fn switch_w(p: &Painter) -> f32 {
    let st = TextStyle { size: 12.0, weight: 600, ..TextStyle::default() };
    let words = [tr("Copy"), tr("Move")].map(|w| p.text_width(w, &st).ceil() + 16.0);
    (2.0 * words[0].max(words[1])).max(SWITCH_W)
}

fn sign(p: &mut Painter, r: RectF, glyph: char, color: Rgba, title: &str, detail: &str) {
    let theme = p.theme.clone();
    let mid = r.y + r.h / 2.0;
    p.icon(glyph, RectF { y: mid - 45.0, h: 33.0, ..r }, 27.0, color);
    let st = TextStyle { size: 14.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
    p.text(title, RectF { y: mid - 4.0, h: 20.0, ..r }, &st);
    p.text(detail, RectF { y: mid + 17.0, h: 18.0, ..r }, &TextStyle { size: 12.0, weight: 400, color: theme.subtext, ..st });
}

impl ShelfPanel {
    pub fn new() -> Self {
        Self::default()
    }

    fn load(&mut self, file: PathBuf) {
        if self.file.is_none() {
            Shelf { items: self.items, moves: self.moves, groups: self.groups } = kept::load(&file);
            self.file = Some(file);
        }
    }

    fn write(&self, items: &[Item], groups: &[Group], moves: bool) -> bool {
        let Some(file) = &self.file else { return true };
        match kept::save(file, &Shelf { items: items.to_vec(), moves, groups: groups.to_vec() }) {
            Ok(()) => true,
            Err(e) => {
                log::debug(&format!("keeping the shelf failed: {e}"));
                false
            }
        }
    }

    fn commit(&mut self, items: Vec<Item>, groups: Vec<Group>) -> bool {
        if items == self.items && groups == self.groups {
            return true;
        }
        if !self.write(&items, &groups, self.moves) {
            self.trouble = Some(k!("Couldn't save the shelf"));
            return false;
        }
        self.items = items;
        self.groups = groups;
        self.pictures.retain(|p, _| self.items.iter().any(|i| i.path == *p));
        true
    }

    fn set(&mut self, items: Vec<Item>) {
        let groups = self.groups.clone();
        self.commit(items, groups);
    }

    fn save_moves(&mut self, moves: bool) -> bool {
        if !self.write(&self.items, &self.groups, moves) {
            self.trouble = Some(k!("Couldn't save the shelf"));
            return false;
        }
        self.moves = moves;
        true
    }

    fn look(&self, wait: Duration, tx: &EventSender) {
        if self.items.is_empty() {
            return;
        }
        let all: Vec<String> = self.items.iter().map(|i| i.path.clone()).collect();
        let bare = all.iter().filter(|p| !self.pictures.contains_key(*p)).cloned().collect();
        look(all, bare, wait, tx.clone());
    }

    /// The pointer is where files are converted, not kept.
    fn for_tools(&self, convert: bool) -> bool {
        zones(self.area, convert).1.is_some_and(|z| z.contains(self.at.0, self.at.1))
    }

    fn visible(&self) -> Vec<usize> {
        visible_indices(&self.items, &self.groups, self.view)
    }

    fn visible_paths(&self) -> Vec<String> {
        self.visible().into_iter().map(|i| self.items[i].path.clone()).collect()
    }

    fn take(&mut self, files: &[String]) {
        let old: HashSet<String> = self.items.iter().map(|i| i.path.to_lowercase()).collect();
        let (mut items, all) = with(&self.items, files);
        let group = match self.view {
            GroupView::Group(id) if self.groups.iter().any(|g| g.id == id) => Some(id),
            _ => None,
        };
        for f in files {
            if !old.contains(&f.to_lowercase()) {
                if let Some(item) = items.iter_mut().find(|i| same(&i.path, f)) {
                    item.group = group;
                }
            }
        }
        self.trouble = (!all).then_some(k!("The shelf is full"));
        self.gone.retain(|g| !files.contains(g));
        self.set(items);
    }

    /// Drags files out. Copied ones stay for the next place; moved ones leave
    /// the shelf.
    fn drag(&mut self, files: Vec<String>, tx: &EventSender) {
        let files: Vec<String> = files.into_iter().filter(|f| !self.gone.contains(f)).collect();
        if files.is_empty() {
            return;
        }
        self.trouble = None;
        let ours = |i: &Item| files.iter().any(|f| same(f, &i.path));
        match dragout::drag(DragPayload::Files(&files), if self.moves { dragout::MOVE } else { DROPEFFECT_COPY }) {
            // Also when Explorer moves them itself: then they are gone soon.
            Ok(Some(DROPEFFECT_NONE)) => {
                let items = self.items.iter().map(|i| Item { out: i.out || ours(i), ..i.clone() }).collect();
                self.set(items);
                self.look(MOVED_AFTER, tx);
            }
            Ok(None) => {}
            Ok(_) if !self.moves => {}
            Ok(Some(_)) => {
                let items = self.items.iter().filter(|i| !ours(i)).cloned().collect();
                self.set(items);
            }
            Err(e) => log::debug(&format!("drag out of the shelf failed: {e}")),
        }
    }

    fn draw_zones(&self, p: &mut Painter, area: RectF, convert: bool) {
        let theme = p.theme.clone();
        let (keep, to_tools) = zones(area, convert);
        let for_tools = self.for_tools(convert);
        let mut zone = |r: RectF, glyph, title: &str, detail: &str, on: bool| {
            p.round_rect(r, RADIUS, if on { faint(theme.accent, 0x3A) } else { faint(theme.text, 0x12) });
            sign(p, r, glyph, if on { theme.accent } else { theme.subtext }, title, detail);
        };
        zone(keep, GLYPH_SHELF, tr("Keep on the shelf"), tr("To drag out again anywhere"), !for_tools);
        if let Some(r) = to_tools {
            zone(r, GLYPH_CONVERT, tr("Convert"), tr("Into another format"), for_tools);
        }
    }

    fn draw_head(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let st = TextStyle { size: 12.5, weight: 600, color: theme.text, ..TextStyle::default() };
        let mut right = r.x + r.w;
        let all_view = self.view == GroupView::All;
        let visible = self.visible().len();
        let mut pill = |p: &mut Painter, glyph: Option<char>, label: &str, a: ShelfAction| {
            let mid = TextStyle { size: 12.0, align: Align::Center, ..st };
            let icon = if glyph.is_some() { 20.0 } else { 0.0 };
            let tw = p.text_width(label, &mid).ceil() + 1.0;
            let b = RectF { x: right - tw - icon - 24.0, w: tw + icon + 24.0, ..r };
            p.round_rect(b, b.h / 2.0, faint(theme.text, 0x1C));
            if let Some(g) = glyph {
                p.icon(g, RectF { x: b.x + 12.0, w: 14.0, ..b }, 12.0, theme.accent);
            }
            p.text(label, RectF { x: b.x + 12.0 + icon, w: tw, ..b }, &mid);
            hits.push(HitRegion { rect: b, action: Action::Shelf(a), drag: false });
            right = b.x - GAP;
        };
        pill(p, None, if all_view { tr("Clear") } else { tr("Clear group") }, ShelfAction::Clear);
        if visible > 1 {
            pill(p, Some(GLYPH_ALL), if all_view { tr("Drag all") } else { tr("Drag group") }, ShelfAction::All);
        }
        self.draw_switch(p, RectF { w: right - r.x, ..r }, hits);
        right -= switch_w(p) + GAP;
        let words = trf("{} on the shelf", &[&visible]);
        p.text(self.trouble.map_or(words.as_str(), tr), RectF { x: r.x + 2.0, w: right - r.x - 4.0, ..r }, &st);
    }

    /// Group chips and management buttons. Returns the height they use so the
    /// tiles start below them.
    fn draw_groups(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) -> f32 {
        self.group_rects.clear();
        self.group_buttons.clear();
        let theme = p.theme.clone();
        let st = TextStyle { size: 12.0, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() };
        let (slots, edit_rect, content_h) = layout_groups(p, area, self.view, &self.groups, self.group_edit.is_some());
        let max_h = (area.h - HEAD - 8.0 - MIN_TILE_VIEW).max(GROUP_ROW_H + 2.0);
        self.group_h = content_h.min(max_h).max(GROUP_ROW_H + 2.0);
        self.group_content_h = content_h;
        self.group_scroll = self.group_scroll.clamp(0.0, (content_h - self.group_h).max(0.0));
        let viewport = RectF { x: area.x, y: area.y + HEAD + 4.0, w: area.w, h: self.group_h };
        p.push_clip(viewport);
        let visible_hit = |rect: RectF| {
            let top = rect.y.max(viewport.y);
            let bottom = (rect.y + rect.h).min(viewport.y + viewport.h);
            (bottom > top).then_some(RectF { y: top, h: bottom - top, ..rect })
        };
        for slot in slots {
            let r = RectF { y: slot.rect.y - self.group_scroll, ..slot.rect };
            let Some(hit_rect) = visible_hit(r) else { continue };
            if let ShelfAction::View(view) = &slot.action {
                p.round_rect(r, 13.0, if slot.selected { faint(theme.accent, 0x42) } else { faint(theme.text, 0x12) });
                p.text(&slot.label, r, &TextStyle { color: if slot.selected { theme.text } else { theme.subtext }, ..st });
                self.group_rects.push((hit_rect, *view));
            } else {
                p.round_rect(r, 13.0, faint(if slot.accent { theme.accent } else { theme.text }, if slot.accent { 0x2C } else { 0x12 }));
                p.text(&slot.label, r, &TextStyle { color: if slot.accent { theme.accent } else { theme.subtext }, ..st });
                self.group_buttons.push((hit_rect, slot.action.clone()));
            }
            hits.push(HitRegion { rect: hit_rect, action: Action::Shelf(slot.action), drag: false });
        }
        if let Some(rect) = edit_rect {
            let r = RectF { y: rect.y - self.group_scroll, ..rect };
            if visible_hit(r).is_some() {
                p.round_rect(r, 8.0, faint(theme.text, 0x18));
                if let Some(edit) = &self.group_edit {
                    edit.field.draw(p, RectF { x: r.x + 8.0, w: r.w - 16.0, ..r }, tr("Group name"), 12.0);
                }
            }
        }
        p.pop_clip();
        if content_h > self.group_h {
            let track = RectF { x: area.x + area.w - 3.0, y: viewport.y, w: 3.0, h: self.group_h };
            let thumb_h = (self.group_h * self.group_h / content_h).max(12.0);
            let travel = (self.group_h - thumb_h).max(0.0);
            let progress = self.group_scroll / (content_h - self.group_h);
            p.round_rect(track, 1.5, faint(theme.text, 0x14));
            p.round_rect(RectF { y: viewport.y + travel * progress, h: thumb_h, ..track }, 1.5, faint(theme.text, 0x55));
        }
        self.group_h
    }

    fn draw_drag_marker(&self, p: &mut Painter) {
        let Some(drag) = &self.drag else { return };
        let accent = p.theme.accent;
        match drag.target.as_ref() {
            Some(DropTarget::Group(view)) if *view != GroupView::All => {
                if let Some((r, _)) = self.group_rects.iter().find(|(_, v)| v == view) {
                    p.round_rect_stroke(*r, 13.0, 2.0, accent);
                }
            }
            Some(DropTarget::Tile { path, after }) => {
                if let Some((r, _)) = self.tile_rects.iter().find(|(_, p)| p == path) {
                    let x = if *after { r.x + r.w + 2.0 } else { r.x - 3.0 };
                    p.round_rect(RectF { x, y: r.y, w: 3.0, h: r.h }, 1.5, accent);
                }
            }
            _ => {}
        }
    }

    fn start_group_edit(&mut self, target: Option<u32>, ctx: &mut Ctx) {
        let name = target.and_then(|id| self.groups.iter().find(|g| g.id == id).map(|g| g.name.clone())).unwrap_or_default();
        let mut field = group_edit_field(target, name);
        field.focus(ctx.hwnd);
        self.group_edit = Some(GroupEdit { target, field });
        self.group_scroll = self.group_content_h;
        self.trouble = None;
    }

    fn commit_group_edit(&mut self) {
        let Some(mut edit) = self.group_edit.take() else { return };
        let mut groups = self.groups.clone();
        let result = match edit.target {
            Some(id) => rename_group(&mut groups, id, &edit.field.text),
            None => add_group(&mut groups, &edit.field.text).map(|_| ()),
        };
        match result {
            Ok(()) => {
                if self.commit(self.items.clone(), groups) {
                    edit.field.release();
                    self.group_scroll = 0.0;
                } else {
                    self.group_edit = Some(edit);
                }
            }
            Err(e) => {
                self.trouble = Some(group_message(e));
                self.group_edit = Some(edit);
            }
        }
    }

    fn cancel_group_edit(&mut self) {
        if let Some(mut edit) = self.group_edit.take() {
            edit.field.release();
        }
        self.trouble = None;
    }

    fn effective_group(&self, item: &Item) -> Option<u32> {
        item.group.filter(|id| self.groups.iter().any(|g| g.id == *id))
    }

    fn next_in_group(&self, path: &str, group: Option<u32>) -> Option<String> {
        let at = self.items.iter().position(|i| same(&i.path, path))?;
        self.items.iter().skip(at + 1).find(|i| self.effective_group(i) == group).map(|i| i.path.clone())
    }

    fn drop_target(&self, x: f32, y: f32) -> Option<DropTarget> {
        if let Some((_, view)) = self.group_rects.iter().find(|(r, view)| *view != GroupView::All && r.contains(x, y)) {
            return Some(DropTarget::Group(*view));
        }
        self.tile_rects
            .iter()
            .find(|(r, _)| r.contains(x, y))
            .map(|(r, path)| DropTarget::Tile { path: path.clone(), after: y > r.y + r.h / 2.0 })
    }

    fn finish_drag(&mut self, let_go: bool) -> bool {
        let Some(drag) = self.drag.take() else { return false };
        if !let_go {
            return true;
        }
        let Some(target) = drag.target else { return true };
        let (group, before) = match target {
            DropTarget::Group(GroupView::Ungrouped) => (None, None),
            DropTarget::Group(GroupView::Group(id)) => (Some(id), None),
            DropTarget::Group(GroupView::All) => return true,
            DropTarget::Tile { path, after } => {
                if same(&path, &drag.path) {
                    return true;
                }
                let Some(item) = self.items.iter().find(|i| same(&i.path, &path)) else { return true };
                let group = self.effective_group(item);
                let before = if after { self.next_in_group(&path, group) } else { Some(path) };
                (group, before)
            }
        };
        let mut items = self.items.clone();
        if move_item(&mut items, &drag.path, group, before.as_deref()) {
            self.commit(items, self.groups.clone());
        }
        true
    }

    /// Copy or Move, at the right end of `r`.
    fn draw_switch(&self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let sw = switch_w(p);
        let whole = RectF { x: r.x + r.w - sw, w: sw, ..r };
        p.round_rect(whole, whole.h / 2.0, faint(theme.text, 0x12));
        let w = sw / 2.0;
        for (i, (label, moves)) in [(tr("Copy"), false), (tr("Move"), true)].into_iter().enumerate() {
            let half = RectF { x: whole.x + i as f32 * w, w, ..whole };
            let on = self.moves == moves;
            let (mark, radius) = (half.inset(2.0), half.h / 2.0 - 2.0);
            if on {
                p.round_rect(mark, radius, faint(theme.accent, 0x40));
            }
            // The other half lights up in the same shape.
            p.light_as(mark, radius);
            let color = if on { theme.text } else { theme.subtext };
            p.text(label, half, &TextStyle { size: 12.0, weight: 600, color, align: Align::Center, ..TextStyle::default() });
            hits.push(HitRegion { rect: half, action: Action::Shelf(ShelfAction::Moves(moves)), drag: false });
        }
    }

    fn draw_tile(&mut self, p: &mut Painter, r: RectF, clip: RectF, i: &Item, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let gone = self.gone.contains(&i.path);
        let dragging = self.drag.as_ref().is_some_and(|d| d.path == i.path);
        p.round_rect(r, 10.0, faint(theme.text, if gone || dragging { 0x08 } else { 0x12 }));
        let place = RectF { x: r.x + (r.w - PICTURE) / 2.0, y: r.y + 9.0, w: PICTURE, h: PICTURE };
        match self.pictures.get(&i.path).filter(|_| !gone) {
            Some(b) => {
                let px = unsafe { b.GetPixelSize() };
                p.image(b, fitted((px.width, px.height), place), 4.0);
            }
            None => p.icon(GLYPH_FILE, place, 26.0, theme.subtext),
        }
        let st = TextStyle { size: 11.0, color: if gone { theme.subtext } else { theme.text }, align: Align::Center, ..TextStyle::default() };
        let words = if gone { tr("Not there now").into() } else { i.name() };
        p.text(&words, RectF { x: r.x + 6.0, y: r.y + r.h - 24.0, w: r.w - 12.0, h: 18.0 }, &st);
        hits.push(HitRegion { rect: r, action: Action::Shelf(ShelfAction::Show(i.path.clone())), drag: false });
        let handle = RectF { x: r.x + 3.0, y: r.y + 3.0, w: 20.0, h: 20.0 };
        p.icon(GLYPH_DRAG, handle, 9.0, theme.subtext);
        hits.push(HitRegion { rect: handle, action: Action::Shelf(ShelfAction::Handle(i.path.clone())), drag: false });
        if let Some(visible) = visible_part(handle, clip) {
            self.handles.push((visible, i.path.clone()));
        }
        let x = RectF { x: r.x + r.w - 21.0, y: r.y + 1.0, w: 20.0, h: 20.0 };
        p.icon(GLYPH_REMOVE, x, 8.0, theme.subtext);
        hits.push(HitRegion { rect: x, action: Action::Shelf(ShelfAction::Remove(i.path.clone())), drag: false });
    }

    fn draw_tiles(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let across = (((r.w + GAP) / (TILE_MIN + GAP)) as usize).max(1);
        let w = (r.w + GAP) / across as f32 - GAP;
        let visible = self.visible();
        let rows = visible.len().div_ceil(across) as f32;
        self.scroll = self.scroll.min(rows * (TILE_H + GAP) - GAP - r.h).max(0.0);
        crate::ui::scroll::report(r, self.scroll, rows * (TILE_H + GAP) - GAP, false, TILE_H + GAP);
        p.push_clip(r);
        let mut mine = Vec::new();
        self.tile_rects.clear();
        self.handles.clear();
        for (n, index) in visible.into_iter().enumerate() {
            let (col, row) = ((n % across) as f32, (n / across) as f32);
            let t = RectF { x: r.x + col * (w + GAP), y: r.y + row * (TILE_H + GAP) - self.scroll, w, h: TILE_H };
            if let Some(visible) = visible_part(t, r) {
                let item = self.items[index].clone();
                self.tile_rects.push((visible, item.path.clone()));
                self.draw_tile(p, t, r, &item, &mut mine);
            }
        }
        p.pop_clip();
        // Only what can be seen can be clicked.
        hits.extend(mine.into_iter().filter_map(|h| {
            let top = h.rect.y.max(r.y);
            let low = (h.rect.y + h.rect.h).min(r.y + r.h);
            (low > top).then_some(HitRegion { rect: RectF { y: top, h: low - top, ..h.rect }, ..h })
        }));
    }
}

impl Panel for ShelfPanel {
    fn id(&self) -> PanelId {
        PanelId::Shelf
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.load(data_dir().join("shelf.json"));
        self.look(Duration::ZERO, ctx.tx);
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.dragged = None;
        self.drag = None;
        if let Some(mut edit) = self.group_edit.take() {
            edit.field.release();
        }
        self.trouble = None;
        self.scroll = 0.0;
        self.group_scroll = 0.0;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        self.area = area;
        self.tile_rects.clear();
        self.handles.clear();
        if let Some(convert) = self.dragged {
            self.draw_zones(p, area, convert);
            return;
        }
        self.draw_head(p, RectF { h: HEAD, ..area }, hits);
        let group_h = self.draw_groups(p, area, hits);
        let tiles = RectF { y: area.y + HEAD + group_h + 8.0, h: area.h - HEAD - group_h - 8.0, ..area };
        if self.visible().is_empty() {
            let theme = p.theme.clone();
            p.round_rect(tiles, RADIUS, faint(theme.text, 0x0C));
            sign(p, tiles, GLYPH_SHELF, theme.subtext, tr("Drop files here"), tr("Then go to another folder or app and drag them out again"));
            return;
        }
        self.draw_tiles(p, tiles, hits);
        self.draw_drag_marker(p);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Shelf(a) = a else { return false };
        match a {
            ShelfAction::Show(path) => {
                if !self.gone.contains(path) {
                    show_in_folder(path);
                }
            }
            ShelfAction::Drag(path) => self.drag(vec![path.clone()], ctx.tx),
            ShelfAction::DragAll => self.drag(self.visible_paths(), ctx.tx),
            ShelfAction::Remove(path) => {
                let items = self.items.iter().filter(|i| i.path != *path).cloned().collect();
                self.trouble = None;
                self.set(items);
            }
            ShelfAction::Moves(on) => {
                self.trouble = None;
                self.save_moves(*on);
            }
            ShelfAction::All => self.trouble = Some(k!("Hold it down and drag")),
            ShelfAction::Clear => {
                self.trouble = None;
                let keep: HashSet<String> = self.visible_paths().into_iter().map(|p| p.to_lowercase()).collect();
                let items = self.items.iter().filter(|i| !keep.contains(&i.path.to_lowercase())).cloned().collect();
                self.set(items);
            }
            ShelfAction::View(view) => {
                self.view = *view;
                self.scroll = 0.0;
                self.group_scroll = 0.0;
                self.drag = None;
                self.trouble = None;
            }
            ShelfAction::GroupNew => self.start_group_edit(None, ctx),
            ShelfAction::GroupRename(id) => self.start_group_edit(Some(*id), ctx),
            ShelfAction::GroupDelete(id) => {
                let mut groups = self.groups.clone();
                let mut items = self.items.clone();
                if delete_group(&mut groups, &mut items, *id) && self.commit(items, groups) {
                    if self.view == GroupView::Group(*id) {
                        self.view = GroupView::All;
                    }
                    self.trouble = None;
                }
            }
            ShelfAction::Handle(_) => {}
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        let AppEvent::Shelf(news) = e else { return false };
        match news {
            News::Over { convert, .. } => self.dragged = Some(*convert),
            News::Left => return self.dragged.take().is_some(),
            News::Dropped { files, convert, .. } => {
                self.dragged = None;
                if self.for_tools(*convert) {
                    ctx.tx.send(AppEvent::Tool(tools::News::Files(files.clone())));
                    return true;
                }
                self.load(data_dir().join("shelf.json"));
                self.take(files);
                self.look(Duration::ZERO, ctx.tx);
            }
            News::Looked(looked) => {
                self.gone = looked.iter().filter(|(_, there)| !there).map(|(p, _)| p.clone()).collect();
                let items = without_moved(&self.items, looked);
                self.set(items);
            }
            News::Picture { of, size, pixels } => match upload_pbgra(ctx.dev, size.0, size.1, pixels) {
                Ok(b) => {
                    self.pictures.insert(of.clone(), b);
                }
                Err(e) => log::debug(&format!("shelf picture failed: {e}")),
            },
        }
        true
    }

    fn field(&mut self) -> Option<&mut Field> {
        self.group_edit.as_mut().map(|edit| &mut edit.field)
    }

    fn holds_open(&self) -> bool {
        self.group_edit.is_some()
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        if self.group_edit.is_none() {
            return false;
        }
        match c {
            '\r' | '\n' => self.commit_group_edit(),
            '\u{1b}' => self.cancel_group_edit(),
            _ => {
                if let Some(edit) = &mut self.group_edit {
                    edit.field.on_char(c, ctx.hwnd);
                }
                self.trouble = None;
            }
        }
        true
    }

    fn on_press(&mut self, x: f32, y: f32, _ctx: &mut Ctx) -> bool {
        let Some((_, path)) = self.handles.iter().find(|(r, _)| r.contains(x, y)).cloned() else { return false };
        self.drag = Some(GroupDrag { path, target: None });
        self.trouble = None;
        true
    }

    fn on_press_move(&mut self, x: f32, y: f32) {
        let target = self.drop_target(x, y);
        if let Some(drag) = &mut self.drag {
            drag.target = target;
        }
    }

    fn on_press_end(&mut self, let_go: bool, _ctx: &mut Ctx) -> bool {
        self.finish_drag(let_go)
    }

    fn on_hover(&mut self, x: f32, y: f32) {
        self.at = (x, y);
    }

    fn smooth_wheel(&self) -> bool {
        true
    }

    fn set_scroll(&mut self, v: f32) {
        self.scroll = v;
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        if self.group_content_h > self.group_h
            && self.at.0 >= self.area.x
            && self.at.0 <= self.area.x + self.area.w
            && self.at.1 >= self.area.y + HEAD
            && self.at.1 <= self.area.y + HEAD + self.group_h + 4.0
        {
            self.group_scroll = (self.group_scroll - delta as f32 / 120.0 * GROUP_ROW_H)
                .clamp(0.0, self.group_content_h - self.group_h);
            return true;
        }
        self.scroll -= delta as f32 / 120.0 * (TILE_H + GAP);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::painter::shot;

    #[test]
    fn what_is_dropped_is_there_again_next_time() {
        let file = kept::test_file("shelf");
        let mut s = ShelfPanel::new();
        s.load(file.clone());
        assert!(!s.moves, "files are only moved once that was chosen");
        s.moves = true;
        s.take(&["D:/a.txt".into(), "D:/b".into()]);
        let mut again = ShelfPanel::new();
        again.load(file.clone());
        assert_eq!(again.items, s.items);
        assert_eq!((again.items.len(), again.moves), (2, true));
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn where_it_is_dropped_says_what_for() {
        let mut s = ShelfPanel { area: RectF { x: 0.0, y: 40.0, w: 500.0, h: 200.0 }, ..ShelfPanel::default() };
        s.on_hover(450.0, 100.0);
        assert!(s.for_tools(true) && !s.for_tools(false));
        s.on_hover(100.0, 100.0);
        assert!(!s.for_tools(true));
    }

    #[test]
    fn copy_and_move_light_up_in_the_shape_of_the_chosen_one() {
        let area = RectF { x: 0.0, y: 0.0, w: 500.0, h: 200.0 };
        shot::take("shelf-light", 500, 200, |p| {
            for moves in [false, true] {
                let s = ShelfPanel { moves, ..ShelfPanel::default() };
                let mut hits = Vec::new();
                p.keep_shapes();
                s.draw_switch(p, RectF { h: HEAD, ..area }, &mut hits);
                let shapes = p.take_shapes();
                for h in &hits {
                    let (x, y) = (h.rect.x + h.rect.w / 2.0, h.rect.y + h.rect.h / 2.0);
                    let light = crate::ui::hover::target(&hits, &shapes, area, x, y);
                    assert_eq!(light, Some((h.rect.inset(2.0), HEAD / 2.0 - 2.0)), "{:?}", h.action);
                }
            }
        });
    }

    fn grouped() -> ShelfPanel {
        let item = |p: &str, group| Item { path: p.into(), out: false, group };
        ShelfPanel {
            items: vec![item("D:/a", Some(1)), item("D:/b", Some(2)), item("D:/c", Some(1))],
            groups: vec![Group { id: 1, name: "Course".into() }, Group { id: 2, name: "Intern".into() }],
            ..ShelfPanel::default()
        }
    }

    #[test]
    fn a_group_view_only_shows_its_members_and_drag_moves_between_groups() {
        let mut s = grouped();
        s.view = GroupView::Group(1);
        assert_eq!(s.visible_paths(), ["D:/a", "D:/c"]);
        s.drag = Some(GroupDrag { path: "D:/c".into(), target: Some(DropTarget::Group(GroupView::Group(2))) });
        let before = s.items.clone();
        assert!(s.finish_drag(false));
        assert_eq!(s.items, before, "cancelling a drag restores the original order");
        s.drag = Some(GroupDrag { path: "D:/c".into(), target: Some(DropTarget::Group(GroupView::Group(2))) });
        assert!(s.finish_drag(true));
        assert_eq!(s.items.iter().find(|i| i.path == "D:/c").unwrap().group, Some(2));
        assert_eq!(s.visible_paths(), ["D:/a"]);
        assert!(s.drag.is_none());
    }

    #[test]
    fn dropping_a_tile_at_its_own_position_does_not_move_it_to_the_end() {
        let mut s = grouped();
        for item in &mut s.items {
            item.group = None;
        }
        let before = s.items.clone();
        s.drag = Some(GroupDrag {
            path: "D:/b".into(),
            target: Some(DropTarget::Tile { path: "D:/b".into(), after: false }),
        });
        assert!(s.finish_drag(true));
        assert_eq!(s.items, before);
        s.drag = Some(GroupDrag {
            path: "D:/b".into(),
            target: Some(DropTarget::Tile { path: "D:/a".into(), after: true }),
        });
        assert!(s.finish_drag(true));
        assert_eq!(s.items, before);
    }

    #[test]
    fn dropping_a_tile_on_its_own_lower_half_keeps_interleaved_groups() {
        let mut s = grouped();
        let before = s.items.clone();
        s.drag = Some(GroupDrag {
            path: "D:/a".into(),
            target: Some(DropTarget::Tile { path: "D:/a".into(), after: true }),
        });
        assert!(s.finish_drag(true));
        assert_eq!(s.items, before);
    }

    #[test]
    fn scrolled_tiles_do_not_leave_hidden_handles_or_drop_targets() {
        let mut s = grouped();
        s.view = GroupView::All;
        let area = RectF { x: 0.0, y: 0.0, w: 520.0, h: 122.0 };
        s.scroll = 25.0;
        let mut hits = Vec::new();
        shot::take("shelf-scrolled-handles", 520, 122, |p| s.draw(p, area, &mut hits));
        let tiles_top = area.y + HEAD + s.group_h + 8.0;
        assert!(s.handles.is_empty(), "the scrolled-away handles must not survive the clip");
        assert!(!s.tile_rects.is_empty(), "the visible tile area still has targets");
        assert!(s.handles.iter().all(|(r, _)| r.y >= tiles_top && r.y + r.h <= area.y + area.h + 0.01));
        assert!(s.tile_rects.iter().all(|(r, _)| r.y >= tiles_top && r.y + r.h <= area.y + area.h + 0.01));
        let group_hits: Vec<RectF> = hits.iter().filter(|h| matches!(h.action, Action::Shelf(ShelfAction::View(_)))).map(|h| h.rect).collect();
        assert!(s.handles.iter().all(|(handle, _)| group_hits.iter().all(|group| visible_part(*handle, *group).is_none())));
    }

    #[test]
    fn groups_and_order_survive_a_reload() {
        let file = kept::test_file("shelf-groups");
        let mut s = grouped();
        s.file = Some(file.clone());
        assert!(s.write(&s.items, &s.groups, s.moves));
        let mut again = ShelfPanel::new();
        again.load(file.clone());
        assert_eq!(again.items, s.items);
        assert_eq!(again.groups, s.groups);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn renaming_a_group_starts_with_the_old_name_selected() {
        let mut field = group_edit_field(Some(1), "Course".into());
        assert!(field.all_selected());
        field.on_char('S', windows::Win32::Foundation::HWND::default());
        assert_eq!(field.text, "S", "typing replaces the old name");
        let fresh = group_edit_field(None, String::new());
        assert!(!fresh.all_selected());
        assert!(fresh.text.is_empty());
    }

    #[test]
    fn group_editing_holds_the_island_open_and_releases_focus_on_success() {
        let mut s = grouped();
        s.group_edit = Some(GroupEdit { target: None, field: Field::typed("Lab") });
        assert!(s.holds_open());
        s.commit_group_edit();
        assert!(s.groups.iter().any(|group| group.name == "Lab"));
        assert!(s.group_edit.is_none());
        assert!(!s.holds_open());
    }

    #[test]
    fn a_failed_group_save_keeps_the_draft_and_holds_the_island_open() {
        let file = std::env::temp_dir().join(format!("pixelperch-no-group-save-{}", std::process::id())).join("shelf.json");
        let mut s = grouped();
        s.file = Some(file);
        s.group_edit = Some(GroupEdit { target: None, field: Field::typed("Lab") });
        s.commit_group_edit();
        assert!(s.holds_open());
        assert_eq!(s.group_edit.as_ref().unwrap().field.text, "Lab");
        assert!(!s.groups.iter().any(|group| group.name == "Lab"));
    }

    #[test]
    fn a_failed_save_keeps_the_old_group_and_items() {
        let file = std::env::temp_dir().join(format!("pixelperch-no-shelf-{}", std::process::id())).join("shelf.json");
        let mut s = grouped();
        s.file = Some(file);
        let before_items = s.items.clone();
        let before_groups = s.groups.clone();
        let mut items = s.items.clone();
        items[0].group = Some(2);
        let mut groups = s.groups.clone();
        groups.push(Group { id: 3, name: "New".into() });
        assert!(!s.commit(items, groups));
        assert_eq!(s.items, before_items);
        assert_eq!(s.groups, before_groups);
        assert_eq!(s.trouble, Some(k!("Couldn't save the shelf")));
    }

    #[test]
    fn the_group_bar_draws_view_chips_new_group_and_tile_handles() {
        let mut s = grouped();
        let area = RectF { x: 0.0, y: 0.0, w: 520.0, h: 260.0 };
        let mut hits = Vec::new();
        shot::take("shelf-groups", 520, 260, |p| s.draw(p, area, &mut hits));
        assert!(hits.iter().any(|h| matches!(h.action, Action::Shelf(ShelfAction::View(GroupView::All)))));
        assert!(hits.iter().any(|h| matches!(h.action, Action::Shelf(ShelfAction::View(GroupView::Group(1))))));
        assert!(hits.iter().any(|h| matches!(h.action, Action::Shelf(ShelfAction::GroupNew))));
        assert!(hits.iter().any(|h| matches!(h.action, Action::Shelf(ShelfAction::Handle(ref p)) if p == "D:/a")));
        s.view = GroupView::Group(1);
        hits.clear();
        shot::take("shelf-groups-selected", 520, 260, |p| s.draw(p, area, &mut hits));
        assert!(hits.iter().any(|h| matches!(h.action, Action::Shelf(ShelfAction::GroupRename(1)))));
        assert!(hits.iter().any(|h| matches!(h.action, Action::Shelf(ShelfAction::GroupDelete(1)))));
        s.group_edit = Some(GroupEdit { target: None, field: Field::typed("New group") });
        hits.clear();
        shot::take("shelf-group-edit", 520, 260, |p| s.draw(p, area, &mut hits));
    }

    #[test]
    fn wrapped_groups_scroll_independently_and_leave_a_usable_tile_area() {
        let mut s = grouped();
        s.groups = (1..=10)
            .map(|id| Group { id, name: format!("Long course group {id}") })
            .collect();
        s.view = GroupView::All;
        let area = RectF { x: 0.0, y: 0.0, w: 520.0, h: 122.0 };
        let mut hits = Vec::new();
        shot::take("shelf-groups-min-height", 520, 122, |p| s.draw(p, area, &mut hits));
        let tile_view = area.h - HEAD - s.group_h - 8.0;
        assert!(tile_view >= MIN_TILE_VIEW - 0.01, "{tile_view}");
        assert!(s.group_content_h > s.group_h);
        assert!(s.handles.iter().any(|(_, path)| path == "D:/a"));

        let tile_scroll = s.scroll;
        s.on_hover(20.0, area.y + HEAD + 10.0);
        assert!(s.on_wheel(-120));
        assert!(s.group_scroll > 0.0);
        assert_eq!(s.scroll, tile_scroll);
        assert!(s.group_scroll <= s.group_content_h - s.group_h);
    }

    #[test]
    fn an_empty_group_clears_hidden_tile_handles_from_the_previous_view() {
        let mut s = grouped();
        s.groups.push(Group { id: 3, name: "Empty".into() });
        let area = RectF { x: 0.0, y: 0.0, w: 520.0, h: 260.0 };
        let mut hits = Vec::new();
        shot::take("shelf-group-before-empty", 520, 260, |p| s.draw(p, area, &mut hits));
        assert!(!s.handles.is_empty());
        assert!(hits.iter().any(|hit| matches!(hit.action, Action::Shelf(ShelfAction::Handle(_)))));

        s.view = GroupView::Group(3);
        hits.clear();
        shot::take("shelf-empty-group", 520, 260, |p| s.draw(p, area, &mut hits));
        assert!(s.handles.is_empty());
        assert!(s.tile_rects.is_empty());
        assert!(!hits.iter().any(|hit| matches!(hit.action, Action::Shelf(ShelfAction::Handle(_) | ShelfAction::Show(_)))));
    }

    fn filled(p: &mut Painter) -> ShelfPanel {
        let mut s = ShelfPanel::new();
        let names = ["Holiday photo.jpg", "Report 2026.docx", "Budget.xlsx", "Song.mp3", "Sunset.png", "Trip plan.pdf", "Project", "A very long name of a file.txt"];
        s.items = names.iter().map(|n| Item { path: format!("D:/{n}"), out: false, group: None }).collect();
        let looks = [
            (1, '\u{E8A5}', Rgba(0x2B, 0x7C, 0xD3, 0xFF)),
            (2, '\u{E80A}', Rgba(0x21, 0x8C, 0x5A, 0xFF)),
            (3, '\u{E8D6}', Rgba(0xE0, 0x5A, 0x8A, 0xFF)),
            (5, '\u{EA90}', Rgba(0xD2, 0x3B, 0x3B, 0xFF)),
            (6, '\u{E8B7}', Rgba(0xE8, 0xA8, 0x38, 0xFF)),
            (7, '\u{E8A5}', Rgba(0x6C, 0x74, 0x80, 0xFF)),
        ];
        for (i, glyph, c) in looks {
            let icon = shot::app_icon(p, 88, glyph, c);
            s.pictures.insert(s.items[i].path.clone(), icon);
        }
        for (i, kind) in [(0, 1), (4, 3)] {
            let photo = shot::landscape(p, 112, 76, kind);
            s.pictures.insert(s.items[i].path.clone(), photo);
        }
        s
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_shelf() {
        shot::tab(PanelId::Shelf, |p, area, hits| filled(p).draw(p, area, hits));
    }

    /// A file over the island, and then on the shelf.
    #[test]
    #[ignore = "for scripts/film.py"]
    fn film_shelf() {
        let mut over = ShelfPanel { dragged: Some(true), at: (150.0, 130.0), ..ShelfPanel::default() };
        shot::tab_as("film-shelf-000", PanelId::Shelf, |p, area, hits| over.draw(p, area, hits));
        shot::tab_as("film-shelf-001", PanelId::Shelf, |p, area, hits| {
            let mut s = filled(p);
            s.items.truncate(1);
            s.draw(p, area, hits);
        });
    }

    /// Its other looks: empty at the small width, files over it at the usual.
    #[test]
    #[ignore = "pictures to look at"]
    fn look_shelf() {
        let small = std::env::var("NP_WIDTH").is_ok_and(|w| w == "520");
        let mut s = ShelfPanel { dragged: (!small).then_some(true), at: (450.0, 100.0), ..ShelfPanel::default() };
        shot::tab(PanelId::Shelf, |p, area, hits| s.draw(p, area, hits));
    }
}
