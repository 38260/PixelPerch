//! The Todo tab: a line to write a task in, and the tasks under it. Done
//! ones fold away under "3 done".

use std::path::PathBuf;

use windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY;

use super::{MOST, Todo, format_due, ordered, overdue, parse, parse_due};
use crate::calendar::remind::{self, when_text};
use crate::clipboard::panel::now_unix_ms;
use crate::config::{Rgba, data_dir};
use crate::events::AppEvent;
use crate::i18n::{tr, trf};
use crate::kept;
use crate::layout::RectF;
use crate::log;
use crate::panels::{Ctx, Panel, PanelId};
use crate::ui::field::{Field, MAX_TEXT};
use crate::ui::hit::{Action, HitRegion};
use crate::ui::painter::{Align, Painter, TextStyle};
use crate::ui::textbox::{Clicked, TextBox};

const WRITE_H: f32 = 32.0;
const GAP: f32 = 8.0;
const ROW_H: f32 = 28.0;
const ROW_GAP: f32 = 2.0;
const BOX_W: f32 = 30.0;
const REMOVE_W: f32 = 26.0;
const DUE_W: f32 = 150.0;
const WHEEL_STEP: f32 = 30.0;
const DANGER: Rgba = Rgba(0xFF, 0x6B, 0x62, 0xFF);

const GLYPH_ADD: char = '\u{E710}';
const GLYPH_OPEN: char = '\u{E739}';
const GLYPH_TICKED: char = '\u{E73A}';
const GLYPH_REMOVE: char = '\u{E711}';
const GLYPH_FOLDED: char = '\u{E76C}';
const GLYPH_UNFOLDED: char = '\u{E70D}';
const GLYPH_EDIT: char = '\u{E70F}';
const GLYPH_DUE: char = '\u{E787}';
const TROUBLE_H: f32 = 22.0;

#[derive(Clone, Debug, PartialEq)]
pub enum TodoAction {
    /// Type a new one.
    Write,
    /// Tick a task off, or open it again (its place in the list).
    Toggle(usize),
    Remove(usize),
    /// Fold or unfold the done ones.
    ShowDone,
    ClearDone,
    /// Change the words or the due time of an existing task.
    EditTitle(usize),
    EditDue(usize),
    EditTitleMode,
    EditDueMode,
    SaveEdit,
    CancelEdit,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum TodoTrouble {
    EmptyTitle,
    TooLong,
    BadDue,
    SaveFailed,
}

impl TodoTrouble {
    fn text(self) -> &'static str {
        match self {
            Self::EmptyTitle => k!("A task needs some words"),
            Self::TooLong => k!("Keep the task to 64 characters"),
            Self::BadDue => k!("Use a date and time, such as 2026-12-31 15:00"),
            Self::SaveFailed => k!("Couldn't save the task"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum EditKind {
    Title,
    Due,
}

struct EditState {
    index: usize,
    original: Todo,
    title: String,
    due: String,
    input: TextBox,
    kind: EditKind,
    due_edited: bool,
}

impl EditState {
    fn new(index: usize, original: Todo, kind: EditKind) -> Self {
        let title = original.text.clone();
        let due = original.due.map(format_due).unwrap_or_default();
        let mut input = TextBox::default();
        input.single_line();
        input.set(if kind == EditKind::Title { &title } else { &due });
        Self { index, original, title, due, input, kind, due_edited: kind == EditKind::Due }
    }

    fn switch(&mut self, kind: EditKind) {
        if self.kind == kind {
            return;
        }
        match self.kind {
            EditKind::Title => self.title = self.input.text().to_string(),
            EditKind::Due => self.due = self.input.text().to_string(),
        }
        self.kind = kind;
        if kind == EditKind::Due {
            self.due_edited = true;
        }
        self.input.set(if kind == EditKind::Title { &self.title } else { &self.due });
    }
}

pub struct TodoPanel {
    /// Always in the order shown (`ordered`), so a row's number is its place.
    items: Vec<Todo>,
    /// Where they are kept, once read.
    file: Option<PathBuf>,
    field: Field,
    show_done: bool,
    scroll: f32,
    /// The list as drawn last, to know what the wheel is over.
    list: RectF,
    over_list: bool,
    hover: Option<(f32, f32)>,
    /// Read from `[todo] auto_time`, kept for previews drawn without `Ctx`.
    auto_time: bool,
    edit: Option<EditState>,
    trouble: Option<TodoTrouble>,
}

impl Default for TodoPanel {
    fn default() -> Self {
        Self { items: Vec::new(), file: None, field: Field::default(), show_done: false, scroll: 0.0, list: RectF::default(), over_list: false, hover: None, auto_time: true, edit: None, trouble: None }
    }
}

fn faint(c: Rgba, a: u8) -> Rgba {
    Rgba(c.0, c.1, c.2, a)
}

fn edit_button(p: &mut Painter, r: RectF, label: &str, strong: bool, action: TodoAction, hits: &mut Vec<HitRegion>) {
    let theme = p.theme.clone();
    p.round_rect(r, r.h / 2.0, if strong { theme.accent } else { faint(theme.text, 0x1C) });
    let ink = if strong { Rgba(0x10, 0x10, 0x12, 0xFF) } else { theme.text };
    p.text(label, r, &TextStyle { size: 11.5, weight: 600, color: ink, align: Align::Center, ..TextStyle::default() });
    hits.push(HitRegion { rect: r, action: Action::Todo(action), drag: false });
}

impl TodoPanel {
    pub fn new() -> Self {
        Self::default()
    }

    fn load(&mut self, file: PathBuf) {
        self.items = ordered(&kept::load::<Vec<Todo>>(&file));
        self.file = Some(file);
    }

    fn changed(&mut self) {
        self.items = ordered(&self.items);
        let Some(file) = &self.file else { return };
        if let Err(e) = kept::save(file, &self.items) {
            log::debug(&format!("keeping the tasks failed: {e}"));
        }
    }

    /// False when nothing was typed, or no more fit.
    fn add(&mut self, text: &str, now: i64) -> bool {
        let Some((text, due)) = parse(text, now, self.auto_time).filter(|_| self.items.len() < MOST) else { return false };
        // The newest wins ties, also when added within the same millisecond.
        let added_ms = (now_unix_ms() as u64).max(self.items.iter().map(|t| t.added_ms + 1).max().unwrap_or(0));
        self.items.push(Todo { text, due, done: false, added_ms });
        self.changed();
        true
    }

    fn toggle(&mut self, i: usize) {
        let Some(t) = self.items.get_mut(i) else { return };
        t.done = !t.done;
        self.changed();
    }

    fn remove(&mut self, i: usize) {
        if i < self.items.len() {
            self.items.remove(i);
            self.changed();
        }
    }

    fn clear_done(&mut self) {
        self.items.retain(|t| !t.done);
        self.show_done = false;
        self.changed();
    }

    fn begin_edit(&mut self, index: usize, kind: EditKind) -> bool {
        if self.edit.is_some() {
            return false;
        }
        let Some(original) = self.items.get(index).cloned() else { return false };
        self.field.let_go();
        self.trouble = None;
        self.edit = Some(EditState::new(index, original, kind));
        true
    }

    fn switch_edit(&mut self, kind: EditKind) {
        if let Some(edit) = &mut self.edit {
            edit.switch(kind);
        }
    }

    fn cancel_edit(&mut self) -> bool {
        let Some(mut edit) = self.edit.take() else { return false };
        edit.input.keys.release();
        self.trouble = None;
        true
    }

    fn save_edit(&mut self) -> bool {
        let Some(edit) = &self.edit else { return false };
        let title = if edit.kind == EditKind::Title { edit.input.text().trim() } else { edit.title.trim() }.to_string();
        if title.is_empty() {
            self.switch_edit(EditKind::Title);
            self.trouble = Some(TodoTrouble::EmptyTitle);
            return false;
        }
        if title.chars().count() > MAX_TEXT {
            self.switch_edit(EditKind::Title);
            self.trouble = Some(TodoTrouble::TooLong);
            return false;
        }
        let due_text = if edit.kind == EditKind::Due { edit.input.text().trim() } else { edit.due.trim() }.to_string();
        let (index, original, due_edited) = (edit.index, edit.original.clone(), edit.due_edited);
        let due = if due_edited {
            if due_text.chars().count() > MAX_TEXT {
                self.switch_edit(EditKind::Due);
                self.trouble = Some(TodoTrouble::BadDue);
                return false;
            }
            match parse_due(&due_text, remind::now()) {
                Ok(due) => due,
                Err(()) => {
                    self.switch_edit(EditKind::Due);
                    self.trouble = Some(TodoTrouble::BadDue);
                    return false;
                }
            }
        } else {
            original.due
        };
        let mut items = self.items.clone();
        let Some(current) = items.get_mut(index).filter(|current| **current == original) else {
            self.trouble = Some(TodoTrouble::SaveFailed);
            return false;
        };
        current.text = title;
        current.due = due;
        let items = ordered(&items);
        if let Some(file) = &self.file
            && let Err(e) = kept::save(file, &items)
        {
            log::debug(&format!("keeping the edited task failed: {e}"));
            self.trouble = Some(TodoTrouble::SaveFailed);
            return false;
        }
        self.items = items;
        if let Some(mut edit) = self.edit.take() {
            edit.input.keys.release();
        }
        self.trouble = None;
        true
    }

    fn open_count(&self) -> usize {
        self.items.iter().filter(|t| !t.done).count()
    }

    fn set_auto_time(&mut self, on: bool) -> bool {
        let changed = self.auto_time != on;
        self.auto_time = on;
        changed
    }

    fn when_hint(&self, now: i64) -> Option<String> {
        parse(&self.field.text, now, self.auto_time)
            .and_then(|(_, due)| due)
            .filter(|_| self.field.active())
            .map(|at| format!("{}  ·  Enter", when_text(at, now)))
    }

    fn write_hint(&self) -> &'static str {
        if self.auto_time { k!("Add a task, e.g. Pay rent friday") } else { k!("Add a task") }
    }

    fn draw_write(&self, p: &mut Painter, r: RectF, now: i64, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        p.round_rect(r, r.h / 2.0, faint(theme.text, if self.field.active() { 0x2A } else { 0x17 }));
        p.icon(GLYPH_ADD, RectF { x: r.x + 10.0, w: 14.0, ..r }, 10.0, theme.accent);
        // While typing, the day that is understood shows at the end.
        let when = self.when_hint(now);
        let st = TextStyle { size: 11.5, color: theme.subtext, align: Align::Right, ..TextStyle::default() };
        let when_w = when.as_ref().map_or(0.0, |w| p.text_width(w, &st).ceil() + 12.0);
        self.field.draw(p, RectF { x: r.x + 31.0, w: r.w - 43.0 - when_w, ..r }, tr(self.write_hint()), 12.5);
        if let Some(w) = &when {
            p.text(w, RectF { x: r.x + r.w - 14.0 - when_w, w: when_w, ..r }, &st);
        }
        hits.push(HitRegion { rect: r, action: Action::Todo(TodoAction::Write), drag: false });
    }

    fn draw_edit(&mut self, p: &mut Painter, r: RectF, hits: &mut Vec<HitRegion>) {
        let kind = self.edit.as_ref().expect("editing").kind;
        let theme = p.theme.clone();
        p.round_rect(r, r.h / 2.0, faint(theme.text, 0x2A));
        p.icon(if kind == EditKind::Title { GLYPH_EDIT } else { GLYPH_DUE }, RectF { x: r.x + 10.0, w: 14.0, ..r }, 10.0, theme.accent);

        let (switch, switch_action) = if kind == EditKind::Title { (k!("Date and time"), TodoAction::EditDueMode) } else { (k!("Title"), TodoAction::EditTitleMode) };
        let buttons = [(tr(switch), switch_action, false), (tr("Save"), TodoAction::SaveEdit, true), (tr("Cancel"), TodoAction::CancelEdit, false)];
        let st = TextStyle { size: 11.5, weight: 600, ..TextStyle::default() };
        let widths: Vec<f32> = buttons.iter().map(|(label, _, _)| p.text_width(label, &st).ceil() + 20.0).collect();
        let gaps = 2.0 * 5.0;
        let total = widths.iter().sum::<f32>() + gaps;
        let field_w = (r.w - 43.0 - total).max(80.0);
        let input = RectF { x: r.x + 31.0, y: r.y + 7.0, w: field_w, h: 18.0 };
        let hint = if kind == EditKind::Title { k!("Edit the task") } else { TodoTrouble::BadDue.text() };
        self.edit.as_mut().expect("editing").input.draw(p, input, tr(hint), 12.5);

        let mut x = input.x + input.w + 6.0;
        for ((label, action, strong), width) in buttons.into_iter().zip(widths) {
            let rect = RectF { x, y: r.y + 3.0, w: width, h: r.h - 6.0 };
            edit_button(p, rect, label, strong, action, hits);
            x += width + 5.0;
        }
    }

    fn draw_task(&self, p: &mut Painter, row: RectF, seen: RectF, i: usize, now: i64, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let t = &self.items[i];
        let tick = RectF { w: BOX_W, ..row };
        p.icon(if t.done { GLYPH_TICKED } else { GLYPH_OPEN }, tick, 14.0, if t.done { theme.accent } else { theme.text });
        let remove = RectF { x: row.x + row.w - REMOVE_W, w: REMOVE_W, ..row };
        p.icon(GLYPH_REMOVE, remove, 10.0, theme.subtext);
        let late = overdue(t, now);
        let due = t.due.filter(|_| !t.done).map(|at| when_text(at, now));
        let due_st = TextStyle { size: 11.5, color: if late { DANGER } else { theme.subtext }, align: Align::Right, ..TextStyle::default() };
        let due_w = due.as_ref().map_or(22.0, |d| (p.text_width(d, &due_st).ceil() + 8.0).min(DUE_W));
        let due_rect = RectF { x: remove.x - due_w - 4.0, w: due_w, ..row };
        let text_x = row.x + BOX_W + 4.0;
        let title_rect = RectF { x: row.x + BOX_W, w: (due_rect.x - row.x - BOX_W - 4.0).max(0.0), ..row };
        let hovering = self.hover.is_some_and(|(x, y)| title_rect.contains(x, y));
        let text_w = (due_rect.x - text_x - 6.0 - if hovering { 20.0 } else { 0.0 }).max(0.0);
        let st = TextStyle { size: 13.0, color: if t.done { theme.subtext } else { theme.text }, ..TextStyle::default() };
        p.text(&t.text, RectF { x: text_x, w: text_w, ..row }, &st);
        if hovering {
            p.icon(GLYPH_EDIT, RectF { x: due_rect.x - 20.0, w: 16.0, ..row }, 10.0, theme.subtext);
        }
        if let Some(d) = &due {
            p.text(d, due_rect, &due_st);
        } else {
            p.icon(GLYPH_DUE, RectF { x: due_rect.x + (due_rect.w - 16.0) / 2.0, w: 16.0, ..due_rect }, 11.0, theme.subtext);
        }
        // Only the parts on view are clickable.
        let clip = |r: RectF| RectF { y: seen.y, h: seen.h, ..r };
        hits.push(HitRegion { rect: clip(RectF { w: BOX_W, ..row }), action: Action::Todo(TodoAction::Toggle(i)), drag: false });
        hits.push(HitRegion { rect: clip(title_rect), action: Action::Todo(TodoAction::EditTitle(i)), drag: false });
        hits.push(HitRegion { rect: clip(due_rect), action: Action::Todo(TodoAction::EditDue(i)), drag: false });
        hits.push(HitRegion { rect: clip(remove), action: Action::Todo(TodoAction::Remove(i)), drag: false });
    }

    fn draw_done_line(&self, p: &mut Painter, row: RectF, seen: RectF, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        let done = self.items.len() - self.open_count();
        p.icon(if self.show_done { GLYPH_UNFOLDED } else { GLYPH_FOLDED }, RectF { w: BOX_W, ..row }, 10.0, theme.subtext);
        let st = TextStyle { size: 12.0, weight: 600, color: theme.subtext, ..TextStyle::default() };
        p.text(&trf("{} done", &[&done]), RectF { x: row.x + BOX_W + 4.0, w: row.w - BOX_W - 90.0, ..row }, &st);
        let fold = RectF { y: seen.y, h: seen.h, w: row.w - 80.0, ..row };
        hits.push(HitRegion { rect: fold, action: Action::Todo(TodoAction::ShowDone), drag: false });
        if self.show_done {
            let b = RectF { x: row.x + row.w - 70.0, y: row.y + 3.0, w: 66.0, h: row.h - 6.0 };
            p.round_rect(b, b.h / 2.0, faint(theme.text, 0x1C));
            p.text(tr("Clear"), b, &TextStyle { size: 11.5, weight: 600, color: theme.text, align: Align::Center, ..TextStyle::default() });
            hits.push(HitRegion { rect: RectF { y: seen.y.max(b.y), h: b.h.min(seen.h), ..b }, action: Action::Todo(TodoAction::ClearDone), drag: false });
        }
    }

    fn draw_list(&mut self, p: &mut Painter, list: RectF, now: i64, hits: &mut Vec<HitRegion>) {
        let theme = p.theme.clone();
        self.list = list;
        if self.items.is_empty() {
            let st = TextStyle { size: 12.5, color: theme.subtext, align: Align::Center, ..TextStyle::default() };
            p.text(tr("Nothing to do"), RectF { h: ROW_H, ..list }, &st);
            return;
        }
        let open = self.open_count();
        let done = self.items.len() - open;
        // The open tasks, the "done" line, and the done tasks while unfolded.
        let rows: Vec<Option<usize>> = (0..open).map(Some).chain((done > 0).then_some(None)).chain((open..self.items.len()).filter(|_| self.show_done).map(Some)).collect();
        let all = rows.len() as f32 * (ROW_H + ROW_GAP) - ROW_GAP;
        self.scroll = self.scroll.min(all - list.h).max(0.0);
        crate::ui::scroll::report(list, self.scroll, all, false, WHEEL_STEP);
        p.push_clip(list);
        for (k, what) in rows.iter().enumerate() {
            let row = RectF { y: list.y + k as f32 * (ROW_H + ROW_GAP) - self.scroll, h: ROW_H, ..list };
            if row.y + row.h <= list.y || row.y >= list.y + list.h {
                continue;
            }
            let top = row.y.max(list.y);
            let seen = RectF { y: top, h: (row.y + row.h).min(list.y + list.h) - top, ..row };
            match what {
                Some(i) => self.draw_task(p, row, seen, *i, now, hits),
                None => self.draw_done_line(p, row, seen, hits),
            }
        }
        p.pop_clip();
    }
}

impl Panel for TodoPanel {
    fn id(&self) -> PanelId {
        PanelId::Todo
    }

    fn on_open(&mut self, ctx: &mut Ctx) {
        self.set_auto_time(ctx.cfg.todo.auto_time);
        if self.file.is_none() {
            self.load(data_dir().join("todos.json"));
        }
        if let Some(edit) = &mut self.edit {
            edit.input.keys.focus(ctx.hwnd);
        }
    }

    fn on_close(&mut self, _ctx: &mut Ctx) {
        self.field.release();
        if let Some(edit) = &mut self.edit {
            edit.input.keys.release();
        }
        self.scroll = 0.0;
        self.hover = None;
    }

    fn draw(&mut self, p: &mut Painter, area: RectF, hits: &mut Vec<HitRegion>) {
        let now = remind::now();
        if self.edit.is_some() {
            self.draw_edit(p, RectF { h: WRITE_H, ..area }, hits);
        } else {
            self.draw_write(p, RectF { h: WRITE_H, ..area }, now, hits);
        }
        let trouble_h = if let Some(trouble) = self.trouble {
            p.text(tr(trouble.text()), RectF { y: area.y + WRITE_H + 2.0, h: 18.0, ..area }, &TextStyle { size: 11.5, color: DANGER, ..TextStyle::default() });
            TROUBLE_H
        } else {
            0.0
        };
        let top = WRITE_H + GAP + trouble_h;
        let list = RectF { y: area.y + top, h: area.h - top, ..area };
        self.draw_list(p, list, now, hits);
    }

    fn on_action(&mut self, a: &Action, ctx: &mut Ctx) -> bool {
        let Action::Todo(a) = a else { return false };
        match a {
            TodoAction::Write if self.edit.is_none() => self.field.focus(ctx.hwnd),
            TodoAction::Toggle(i) if self.edit.is_none() => self.toggle(*i),
            TodoAction::Remove(i) if self.edit.is_none() => self.remove(*i),
            TodoAction::ShowDone if self.edit.is_none() => self.show_done = !self.show_done,
            TodoAction::ClearDone if self.edit.is_none() => self.clear_done(),
            TodoAction::EditTitle(i) => {
                if self.begin_edit(*i, EditKind::Title) {
                    self.edit.as_mut().expect("editing").input.keys.focus(ctx.hwnd);
                }
            }
            TodoAction::EditDue(i) => {
                if self.begin_edit(*i, EditKind::Due) {
                    self.edit.as_mut().expect("editing").input.keys.focus(ctx.hwnd);
                }
            }
            TodoAction::EditTitleMode | TodoAction::EditDueMode => {
                let kind = if matches!(a, TodoAction::EditTitleMode) { EditKind::Title } else { EditKind::Due };
                self.switch_edit(kind);
                self.trouble = None;
                if let Some(edit) = &mut self.edit {
                    edit.input.keys.focus(ctx.hwnd);
                }
            }
            TodoAction::SaveEdit => {
                self.save_edit();
            }
            TodoAction::CancelEdit => {
                self.cancel_edit();
            }
            _ => {}
        }
        true
    }

    fn on_event(&mut self, e: &AppEvent, ctx: &mut Ctx) -> bool {
        if !matches!(e, AppEvent::ConfigChanged) {
            return false;
        }
        self.set_auto_time(ctx.cfg.todo.auto_time)
    }

    fn field(&mut self) -> Option<&mut Field> {
        self.edit.is_none().then_some(&mut self.field)
    }

    fn on_char(&mut self, c: char, ctx: &mut Ctx) -> bool {
        if self.edit.is_some() {
            if !self.edit.as_ref().is_some_and(|edit| edit.input.keys.active()) {
                return false;
            }
            match c {
                '\r' | '\n' => {
                    self.save_edit();
                }
                '\u{1b}' => {
                    self.cancel_edit();
                }
                _ => {
                    if let Some(edit) = &mut self.edit {
                        edit.input.on_char(c, ctx.hwnd);
                    }
                    self.trouble = None;
                }
            }
            return true;
        }
        if !self.field.active() {
            return false;
        }
        match c {
            '\r' => {
                let text = self.field.text.clone();
                if self.add(&text, remind::now()) {
                    self.field.text.clear();
                }
            }
            '\u{1b}' if self.field.text.is_empty() => self.field.release(),
            c => self.field.on_char(c, ctx.hwnd),
        }
        true
    }

    fn on_key(&mut self, key: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        let Some(edit) = &mut self.edit else { return false };
        let meant = edit.input.keys.active() && edit.input.on_key(key);
        if meant {
            self.trouble = None;
        }
        meant
    }

    fn on_press(&mut self, x: f32, y: f32, ctx: &mut Ctx) -> bool {
        let Some(edit) = &mut self.edit else { return false };
        if !edit.input.press(x, y) {
            return false;
        }
        edit.input.keys.focus(ctx.hwnd);
        self.trouble = None;
        true
    }

    fn on_right_click(&mut self, x: f32, y: f32, ctx: &mut Ctx) -> Option<Clicked> {
        let edit = self.edit.as_mut()?;
        let on = edit.input.right_click(x, y)?;
        edit.input.keys.focus(ctx.hwnd);
        Some(on)
    }

    fn on_press_move(&mut self, x: f32, y: f32) {
        if let Some(edit) = &mut self.edit {
            edit.input.drag(x, y);
        }
    }

    fn on_hover(&mut self, x: f32, y: f32) {
        self.over_list = self.list.contains(x, y);
        self.hover = self.over_list.then_some((x, y));
    }

    fn holds_open(&self) -> bool {
        self.field.has_keyboard() || self.edit.as_ref().is_some_and(|edit| edit.input.keys.has_keyboard())
    }

    fn smooth_wheel(&self) -> bool {
        true
    }

    fn set_scroll(&mut self, v: f32) {
        self.scroll = v;
    }

    fn on_wheel(&mut self, delta: i32) -> bool {
        if !self.over_list {
            return self.edit.is_some();
        }
        self.scroll -= delta as f32 / 120.0 * WHEEL_STEP;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calendar::words::DAY_MIN;

    /// A Monday, 14:05, in minutes of local time.
    const NOW: i64 = 20_794 * DAY_MIN + 14 * 60 + 5;

    fn panel(name: &str) -> TodoPanel {
        let mut t = TodoPanel::new();
        t.load(kept::test_file(name));
        t
    }

    fn texts(t: &TodoPanel) -> Vec<(&str, bool)> {
        t.items.iter().map(|i| (i.text.as_str(), i.done)).collect()
    }

    #[test]
    fn what_is_added_is_there_next_time() {
        let mut t = panel("todo-again");
        assert!(t.add("buy milk", NOW));
        assert!(t.add("pay rent friday", NOW));
        assert!(!t.add("   ", NOW));
        drop(t);
        let t = panel("todo-again");
        assert_eq!(texts(&t), [("Pay rent", false), ("buy milk", false)]);
        std::fs::remove_file(kept::test_file("todo-again")).unwrap();
    }

    #[test]
    fn automatic_time_can_be_switched_off_for_new_tasks_only() {
        let mut t = panel("todo-auto-time");
        t.set_auto_time(false);
        assert!(t.add("pay rent friday", NOW));
        assert_eq!(t.items[0].text, "pay rent friday");
        assert_eq!(t.items[0].due, None);

        t.set_auto_time(true);
        assert!(t.add("pay rent friday", NOW));
        assert_eq!(t.items.len(), 2);
        assert!(t.items.iter().any(|item| item.text == "Pay rent" && item.due.is_some()));
        assert!(t.items.iter().any(|item| item.text == "pay rent friday" && item.due.is_none()));
        std::fs::remove_file(kept::test_file("todo-auto-time")).unwrap();
    }

    #[test]
    fn changing_time_recognition_keeps_the_draft_and_updates_the_hint() {
        let mut t = TodoPanel::new();
        t.field = Field::typed("pay rent friday");
        assert_eq!(t.write_hint(), "Add a task, e.g. Pay rent friday");
        assert!(t.when_hint(NOW).is_some());

        assert!(t.set_auto_time(false));
        assert_eq!(t.field.text, "pay rent friday");
        assert_eq!(t.write_hint(), "Add a task");
        assert_eq!(t.when_hint(NOW), None);

        assert!(t.set_auto_time(true));
        assert_eq!(t.field.text, "pay rent friday");
        assert_eq!(t.write_hint(), "Add a task, e.g. Pay rent friday");
        assert!(t.when_hint(NOW).is_some());
    }

    #[test]
    fn editing_a_title_keeps_its_time_completion_and_identity() {
        let due = 20_796 * DAY_MIN + 10 * 60;
        let original = Todo { text: "pay rent friday".into(), due: Some(due), done: true, added_ms: 42 };
        let mut t = panel("todo-edit-title");
        t.items = vec![original];
        assert!(t.begin_edit(0, EditKind::Title));
        t.edit.as_mut().unwrap().input.set("tomorrow meeting");
        assert!(t.save_edit());
        assert_eq!(t.items, [Todo { text: "tomorrow meeting".into(), due: Some(due), done: true, added_ms: 42 }]);
        drop(t);
        assert_eq!(panel("todo-edit-title").items, [Todo { text: "tomorrow meeting".into(), due: Some(due), done: true, added_ms: 42 }]);
        std::fs::remove_file(kept::test_file("todo-edit-title")).unwrap();
    }

    #[test]
    fn switching_edit_fields_keeps_both_drafts_and_saves_a_manual_due_time() {
        let original = Todo { text: "report".into(), due: Some(20_796 * DAY_MIN + 10 * 60), done: false, added_ms: 1 };
        let mut t = panel("todo-edit-due");
        t.items = vec![original.clone()];
        assert!(t.begin_edit(0, EditKind::Title));
        t.edit.as_mut().unwrap().input.set("final report");
        t.switch_edit(EditKind::Due);
        assert_eq!(t.edit.as_ref().unwrap().input.text(), "2026-12-09 10:00");
        t.edit.as_mut().unwrap().input.set("2026-12-08 09:30");
        t.switch_edit(EditKind::Title);
        assert_eq!(t.edit.as_ref().unwrap().input.text(), "final report");
        assert!(t.save_edit());
        assert_eq!(t.items[0].text, "final report");
        assert_eq!(t.items[0].due, Some(20_795 * DAY_MIN + 9 * 60 + 30));
        assert_eq!((t.items[0].done, t.items[0].added_ms), (false, 1));

        assert!(t.begin_edit(0, EditKind::Due));
        t.edit.as_mut().unwrap().input.set("  ");
        assert!(t.save_edit());
        assert_eq!(t.items[0].due, None);
        std::fs::remove_file(kept::test_file("todo-edit-due")).unwrap();
    }

    #[test]
    fn changing_a_due_time_resorts_the_task_without_losing_its_identity() {
        let mut t = panel("todo-edit-order");
        t.items = vec![
            Todo { text: "first".into(), due: Some(20_796 * DAY_MIN + 10 * 60), done: false, added_ms: 1 },
            Todo { text: "second".into(), due: Some(20_798 * DAY_MIN + 10 * 60), done: false, added_ms: 2 },
        ];
        assert!(t.begin_edit(0, EditKind::Due));
        t.edit.as_mut().unwrap().input.set("2026-12-12 10:00");
        assert!(t.save_edit());
        assert_eq!(texts(&t), [("second", false), ("first", false)]);
        assert_eq!(t.items[1].added_ms, 1);
        std::fs::remove_file(kept::test_file("todo-edit-order")).unwrap();
    }

    #[test]
    fn a_full_list_still_allows_editing() {
        let mut t = panel("todo-edit-full");
        t.items = (0..MOST).map(|i| Todo { text: format!("task {i}"), due: None, done: false, added_ms: i as u64 }).collect();
        assert!(t.begin_edit(MOST - 1, EditKind::Title));
        t.edit.as_mut().unwrap().input.set("last task edited");
        assert!(t.save_edit());
        assert_eq!(t.items.len(), MOST);
        assert!(t.items.iter().any(|item| item.text == "last task edited" && item.added_ms == (MOST - 1) as u64));
        std::fs::remove_file(kept::test_file("todo-edit-full")).unwrap();
    }

    #[test]
    fn invalid_edits_keep_the_draft_until_it_is_fixed() {
        let original = Todo { text: "report".into(), due: None, done: false, added_ms: 1 };
        let mut t = panel("todo-edit-invalid");
        t.items = vec![original.clone()];
        assert!(t.begin_edit(0, EditKind::Title));
        t.edit.as_mut().unwrap().input.set("  ");
        assert!(!t.save_edit());
        assert_eq!(t.trouble, Some(TodoTrouble::EmptyTitle));
        assert_eq!(t.items, [original.clone()]);

        t.edit.as_mut().unwrap().input.set(&"x".repeat(MAX_TEXT + 1));
        assert!(!t.save_edit());
        assert_eq!(t.trouble, Some(TodoTrouble::TooLong));

        t.edit.as_mut().unwrap().input.set("report");
        t.switch_edit(EditKind::Due);
        t.edit.as_mut().unwrap().input.set("2026-02-30 10:00");
        assert!(!t.save_edit());
        assert_eq!(t.trouble, Some(TodoTrouble::BadDue));
        assert_eq!(t.edit.as_ref().unwrap().input.text(), "2026-02-30 10:00");
        assert_eq!(t.items, [original]);

        t.edit.as_mut().unwrap().input.set("2026-12-10 10:00");
        assert!(t.save_edit());
        assert_eq!(t.trouble, None);
        std::fs::remove_file(kept::test_file("todo-edit-invalid")).unwrap();
    }

    #[test]
    fn cancelling_edit_keeps_the_original_and_the_new_task_draft() {
        let original = Todo { text: "report".into(), due: None, done: false, added_ms: 1 };
        let mut t = TodoPanel::new();
        t.field = Field::typed("new draft");
        t.items = vec![original.clone()];
        assert!(t.begin_edit(0, EditKind::Title));
        t.edit.as_mut().unwrap().input.set("changed");
        assert!(t.cancel_edit());
        assert_eq!(t.items, [original]);
        assert_eq!(t.field.text, "new draft");
        assert!(t.edit.is_none());
    }

    #[test]
    fn a_failed_save_keeps_the_task_and_the_edited_draft() {
        let original = Todo { text: "report".into(), due: None, done: false, added_ms: 1 };
        let mut t = TodoPanel::new();
        t.file = Some(kept::test_file("todo-edit-fail").with_extension("missing").join("todos.json"));
        t.items = vec![original.clone()];
        assert!(t.begin_edit(0, EditKind::Title));
        t.edit.as_mut().unwrap().input.set("changed report");
        assert!(!t.save_edit());
        assert_eq!(t.trouble, Some(TodoTrouble::SaveFailed));
        assert_eq!(t.items, [original]);
        assert_eq!(t.edit.as_ref().unwrap().input.text(), "changed report");
    }

    #[test]
    fn ticking_moves_a_task_to_done_and_back() {
        let mut t = panel("todo-tick");
        t.add("a", NOW);
        t.add("b", NOW);
        // "b" is the newest, so it is first.
        t.toggle(0);
        assert_eq!(texts(&t), [("a", false), ("b", true)]);
        t.toggle(1);
        assert_eq!(texts(&t), [("b", false), ("a", false)]);
        t.toggle(9);
        assert_eq!(t.items.len(), 2);
        std::fs::remove_file(kept::test_file("todo-tick")).unwrap();
    }

    #[test]
    fn clearing_removes_only_done_tasks() {
        let mut t = panel("todo-clear");
        for s in ["a", "b", "c"] {
            t.add(s, NOW);
        }
        t.toggle(0);
        t.toggle(0);
        t.clear_done();
        assert_eq!(texts(&t), [("a", false)]);
        t.remove(0);
        t.remove(0);
        assert!(t.items.is_empty());
        std::fs::remove_file(kept::test_file("todo-clear")).unwrap();
    }

    #[test]
    fn no_more_than_the_most_are_taken() {
        let mut t = TodoPanel::new();
        t.items = (0..MOST).map(|i| Todo { text: i.to_string(), due: None, done: false, added_ms: 0 }).collect();
        assert!(!t.add("one too many", NOW));
    }

    #[test]
    #[ignore = "a picture for the README"]
    fn picture_todo() {
        let now = remind::now();
        let mut t = TodoPanel::new();
        let ms = now_unix_ms() as u64;
        t.items = ordered(&[
            Todo { text: "Pay rent".into(), due: Some(now + 3 * DAY_MIN), done: false, added_ms: ms },
            Todo { text: "Call the dentist".into(), due: Some(now - 60), done: false, added_ms: ms },
            Todo { text: "Buy a birthday present for Mira".into(), due: None, done: false, added_ms: ms },
            Todo { text: "Water the plants".into(), due: None, done: true, added_ms: ms },
            Todo { text: "Send the report".into(), due: None, done: true, added_ms: ms },
        ]);
        crate::ui::painter::shot::tab(PanelId::Todo, |p, area, hits| t.draw(p, area, hits));
    }

    #[test]
    #[ignore = "pictures to check editing"]
    fn picture_todo_editing() {
        let now = remind::now();
        let item = Todo { text: "Submit the report".into(), due: Some(now + DAY_MIN), done: false, added_ms: 1 };
        let mut title = TodoPanel::new();
        title.items = vec![item.clone()];
        title.edit = Some(EditState::new(0, item.clone(), EditKind::Title));
        crate::ui::painter::shot::tab_as("todo-editing-title", PanelId::Todo, |p, area, hits| title.draw(p, area, hits));

        let mut due = TodoPanel::new();
        due.items = vec![item.clone()];
        let mut edit = EditState::new(0, item, EditKind::Due);
        edit.input.set("2026-02-30 10:00");
        due.edit = Some(edit);
        due.trouble = Some(TodoTrouble::BadDue);
        crate::ui::painter::shot::tab_as("todo-editing-due", PanelId::Todo, |p, area, hits| due.draw(p, area, hits));
    }
}
