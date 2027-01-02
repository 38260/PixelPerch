//! The Settings window: a normal app window with Windows 11 acrylic glass,
//! a sidebar of pages with coloured icons, and rows of switches, choices
//! and sliders grouped into glass cards. Every change is
//! written straight into config.toml, which the island already watches, so
//! it applies live.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ops::Range;
use std::time::{Duration, Instant};

use windows::Foundation::Numerics::Vector2;
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{CompositionDrawingSurface, CompositionStretch, SpriteVisual};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DWMSBT_MAINWINDOW, DWMWA_CAPTION_COLOR, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DwmExtendFrameIntoClientArea,
    DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Input::Ime::{GCS_COMPSTR, GCS_RESULTSTR, ISC_SHOWUICOMPOSITIONWINDOW};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, KillTimer, SetTimer, WM_TIMER, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOMOVE, SWP_NOSIZE, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, GWLP_USERDATA, GetClientRect,
    GetSystemMetrics, GetWindowLongPtrW, HICON, IDC_ARROW, PostMessageW, IMAGE_ICON, IsIconic, LR_DEFAULTCOLOR, LoadCursorW, LoadIconW, LoadImageW, MINMAXINFO,
    SM_CXSMICON, SM_CYSMICON, RegisterClassExW, SW_RESTORE, SW_SHOWNORMAL,
    SWP_NOACTIVATE, SWP_NOZORDER, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WM_ACTIVATE, WM_CAPTURECHANGED,
    WM_APP, WM_CHAR, WM_CLOSE, WM_DPICHANGED, WM_GETMINMAXINFO, WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_REQUEST, WM_IME_SETCONTEXT,
    WM_IME_STARTCOMPOSITION, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_NCDESTROY,
    WM_SIZE, WNDCLASSEXW, WS_EX_NOREDIRECTIONBITMAP, WS_OVERLAPPEDWINDOW,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, Result, w};

use super::apps::{self, AppsHit};
use super::calendars::{self, CalHit, PROVIDERS};
use super::edit::{SaveError, toml_array, toml_string};
use crate::calendar::feeds::{self, Check};
use super::notes::{self, Release};
use super::notes_view::{self, NotesHit};
use super::tray::{self, TrayApp, TrayHit};
use super::model::{Control, Page, Row, SearchHit, cards, chosen_language, languages, needs, pages, search_pages, slider_toml, slider_value, toggle_panel};
use super::widgets::{self, INSET, Look, Pointer, R_CARD, R_CONTROL, WHITE, faint, ink, lit};
use crate::backup;
use crate::config::{self, Config, Rgba, Theme};
use crate::i18n::{tr, trf};
use crate::layout::{RectF, SizeClass, island_size_dip};
use crate::log;
use crate::render::device::RenderDevice;
use crate::update::Status;
use crate::ui::painter::{Align, Painter, TextCache, TextStyle, draw_on};
use crate::ui::field::Field;
use crate::ui::ime::Cursor;
use crate::ui::touch;

const CLASS: PCWSTR = w!("PixelPerchSettings");
const START_W: f32 = 940.0;
const START_H: f32 = 660.0;
const MIN_W: f32 = 780.0;
const MIN_H: f32 = 520.0;
const SIDEBAR_W: f32 = 236.0;
const PAD: f32 = 32.0;
/// Where the page's title and the line under it sit.
const TITLE_Y: f32 = 26.0;
const SUBTITLE_Y: f32 = 64.0;
/// The colour of what went wrong.
const TROUBLE: Rgba = Rgba(0xFF, 0x8A, 0x8A, 0xFF);
/// Where the page's cards start to show (they scroll under the title).
const TOP: f32 = 104.0;
/// Pages get no wider than this, however wide the window.
const CONTENT_MAX_W: f32 = 1400.0;
/// Between two cards.
const CARD_GAP: f32 = 18.0;
/// Room left under the last card when scrolled to the end.
const BOTTOM_ROOM: f32 = 28.0;
const WHEEL_STEP: f32 = 60.0;
/// The sidebar's pages: where the first is, how far apart, how tall.
const SEARCH_Y: f32 = 64.0;
const SEARCH_H: f32 = 32.0;
const GLYPH_SEARCH: char = '\u{E721}';
/// The scrolling pages start below the fixed search field.
const NAV_TOP: f32 = 104.0;
const NAV_STEP: f32 = 39.0;
const NAV_H: f32 = 36.0;
const NAV_BOTTOM: f32 = 8.0;
/// From the window's side to a sidebar line.
const NAV_X: f32 = 8.0;
/// A sidebar line's icon, and the accent bar of the chosen one.
const NAV_ICON: f32 = 16.0;
const NAV_BAR_W: f32 = 3.0;
const NAV_BAR_H: f32 = 16.0;
/// The Support link's gap from the sidebar's foot, and its heart's colour.
const SUPPORT_FOOT: f32 = 16.0;
const SUPPORT_PINK: Rgba = Rgba(0xE0, 0x4F, 0x8A, 0xFF);
/// The island preview at the top of Appearance.
const PREVIEW_H: f32 = 122.0;
/// Windows' message when the pointer leaves the window.
const WM_MOUSELEAVE: u32 = 0x02A3;
/// Set in a mouse message's wparam while the left button is down.
const MK_LBUTTON: usize = 0x0001;
/// A clicked search result lights its row for this long.
const HIGHLIGHT_MS: u64 = 1600;
const SEARCH_HEAD_H: f32 = 30.0;
const SEARCH_CARD_H: f32 = 62.0;
const SEARCH_GAP: f32 = 8.0;
const SEARCH_GROUP_GAP: f32 = 18.0;
const VALUE_TEXT_W: f32 = 64.0;
const TAB_NAME_W: f32 = 190.0;
const TOP_OFFSET_FALLBACK_MAX: f32 = 10_000.0;

fn parse_top_offset(text: &str) -> Option<f32> {
    let value: f32 = text.trim().parse().ok()?;
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    Some(if value == 0.0 { 0.0 } else { value })
}

fn number_text(value: f32) -> String {
    let value = if value == 0.0 { 0.0 } else { value };
    format!("{value}")
}

fn number_action(text: &str, original: &str) -> std::result::Result<Option<f32>, ()> {
    let text = text.trim();
    if text == original {
        Ok(None)
    } else {
        parse_top_offset(text).map(Some).ok_or(())
    }
}

thread_local! {
    /// The open window, so the tray brings it forward instead of opening a second.
    static OPEN: Cell<isize> = const { Cell::new(0) };
    /// True while `Win::handle` runs. Windows calls the window again from
    /// inside it (SetWindowPos, ReleaseCapture), and a second `&mut Win` then
    /// would alias the first (GHSA-rfh6-5x47-2vq6).
    static BUSY: Cell<bool> = const { Cell::new(false) };
    /// Messages that came while busy, handled as soon as it is done.
    static LATER: RefCell<VecDeque<(u32, WPARAM, LPARAM)>> = const { RefCell::new(VecDeque::new()) };
    /// The window's state when it was destroyed while busy: freed once
    /// `handle` has returned.
    static DOOMED: Cell<*mut Win> = const { Cell::new(std::ptr::null_mut()) };
}

/// What `refresh` and `reread` ask for, as messages so they wait their turn.
const WM_REDRAW_NOW: u32 = WM_APP + 1;
const WM_REREAD_NOW: u32 = WM_APP + 2;
/// The icons by the clock, or what is known of them, may have changed.
const WM_TRAY_NOW: u32 = WM_APP + 3;
/// Enough for a resize's nested messages; anything past it is dropped.
const MAX_LATER: usize = 64;

#[derive(Clone, Debug)]
enum Hit {
    Search,
    SearchResult(SearchHit),
    Edit(usize),
    ResetTopOffset,
    ResetClosed,
    Nav(usize),
    Toggle(&'static str, &'static str, bool),
    Choice(&'static str, &'static str, &'static str),
    Language(&'static str),
    Slider(usize, RectF),
    Panel(&'static str, bool),
    Theme(String),
    Unmute(String),
    /// Keep the clipboard copies of this app again.
    Unskip(String),
    OpenData,
    OpenConfig,
    /// Save a backup, choose one, put the chosen one in place, or not.
    Export,
    ChooseBackup,
    Restore,
    ForgetBackup,
    Project,
    Support,
    Channel,
    Discord,
    CheckUpdate,
    InstallUpdate,
    /// Open What's new, on the newest version.
    WhatsNew,
    Notes(NotesHit),
    /// From What's new back to Data & about.
    NotesBack,
    Cal(CalHit),
    Apps(AppsHit),
    Tray(TrayHit),
    ClosedScene(usize),
}

/// Looks again while a calendar link is being checked.
const TIMER_CHECK: usize = 1;
/// Looks again while the apps on this PC are being read.
const TIMER_APPS: usize = 2;
const CHECK_MS: u32 = 250;
/// Redraws a switch while it slides.
const TIMER_SLIDE: usize = 3;
/// Looks again while Windows' dialog for a backup is up.
const TIMER_BACKUP: usize = 4;
const TIMER_HIGHLIGHT: usize = 5;
const SLIDE_FRAME_MS: u32 = 15;

struct Win {
    hwnd: HWND,
    dev: RenderDevice,
    _target: DesktopWindowTarget,
    content: SpriteVisual,
    surface: CompositionDrawingSurface,
    text: TextCache,
    view: View,
    hits: Vec<(RectF, Hit)>,
    /// A finger down: where, its last height, and whether it has dragged.
    finger: Option<((f32, f32), f32, bool)>,
    /// Windows will say when the mouse leaves.
    tracking: bool,
    scale: f32,
    /// The title bar and Mica are light.
    light: bool,
    text_cursor: Cursor,
    ime: ImeState,
    half_char: Option<u16>,
}

#[derive(Default)]
struct ImeState {
    base: String,
    replace: bool,
    active: bool,
}

impl ImeState {
    fn begin(&mut self, field: &Field) {
        self.base = field.text.clone();
        self.replace = field.all_selected();
        self.active = true;
    }

    fn compose(&mut self, field: &mut Field, want: &str) {
        field.ime_compose(&self.base, want, self.replace);
    }
}

/// What the window shows, and everything needed to draw it.
struct View {
    pages: Vec<Page>,
    page: usize,
    cfg: Config,
    scroll: f32,
    /// Slider being dragged: (row index, track, value shown).
    drag: Option<(usize, RectF, f32)>,
    /// Whose steps "Your calendars" shows.
    provider: usize,
    /// What the last Paste link found wrong.
    apps_said: Option<&'static str>,
    /// Why the last change wasn't saved, until one is.
    unsaved: Option<String>,
    /// The mouse, for what lights up under it.
    ptr: Pointer,
    /// The client area in DIPs.
    size: (f32, f32),
    /// The switch flipped last: its table, key, the side it went to, and when.
    flip: Option<(&'static str, &'static str, bool, Instant)>,
    /// What's new is open, on this version (its place in `releases`).
    notes: Option<usize>,
    /// The versions' notes, read while What's new is open.
    releases: Vec<Release>,
    /// How tall What's new was drawn, for its scrolling.
    notes_h: Cell<f32>,
    /// The icons by the clock, as last looked at.
    tray: Vec<TrayApp>,
    /// The fixed search field, its return point and the sidebar's own scroll.
    search: Field,
    search_return: Option<SearchReturn>,
    nav_scroll: f32,
    /// A search result's row, until the light fades.
    highlight: Option<(usize, usize, Instant)>,
    /// An inline text edit, with the value it started with.
    edit: Option<EditState>,
    /// Which closed-island example the preview shows.
    preview_scene: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    TopOffset,
    TabName,
}

struct EditState {
    kind: EditKind,
    row: usize,
    field: Field,
    original: String,
}

#[derive(Clone, Debug, PartialEq)]
struct SearchReturn {
    page: usize,
    scroll: f32,
    notes: Option<usize>,
    releases: Vec<Release>,
    notes_h: f32,
}

/// Opens the Settings window, or brings it forward if it is already open.
pub fn open(dev: &RenderDevice) {
    let open = OPEN.with(|o| o.get());
    if open != 0 {
        let h = HWND(open as *mut _);
        unsafe {
            if IsIconic(h).as_bool() {
                let _ = ShowWindow(h, SW_RESTORE);
            }
            raise(h);
        }
        return;
    }
    if let Err(e) = create(dev) {
        log::debug(&format!("settings window failed: {e}"));
    }
}

/// Whether the Settings window is open.
pub fn is_open() -> bool {
    OPEN.with(|o| o.get() != 0)
}

/// Something it shows has changed elsewhere.
pub fn refresh() {
    tell(WM_REDRAW_NOW);
}

/// The settings themselves mean something else now.
pub fn reread() {
    tell(WM_REREAD_NOW);
}

/// The icons by the clock may be others now.
pub fn tray_changed() {
    tell(WM_TRAY_NOW);
}

fn tell(msg: u32) {
    let open = OPEN.get();
    if open != 0 {
        let _ = run(HWND(open as *mut _), msg, WPARAM(0), LPARAM(0));
    }
}

fn create(dev: &RenderDevice) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            // The app icon (resource 1) on the title bar and taskbar button.
            hIcon: LoadIconW(Some(instance.into()), PCWSTR(1 as _)).unwrap_or_default(),
            hIconSm: LoadImageW(Some(instance.into()), PCWSTR(1 as _), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR)
                .map(|h| HICON(h.0))
                .unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            CLASS,
            &HSTRING::from(tr("PixelPerch Settings")),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            START_W as i32,
            START_H as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let scale = GetDpiForWindow(hwnd) as f32 / 96.0;
        let _ = SetWindowPos(hwnd, None, 0, 0, (START_W * scale) as i32, (START_H * scale) as i32, SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOMOVE);
        glass(hwnd, false);
        let win = Win::new(hwnd, dev.clone(), scale)?;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(Box::new(win)) as isize);
        OPEN.with(|o| o.set(hwnd.0 as isize));
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        raise(hwnd);
        let _ = run(hwnd, WM_SIZE, WPARAM(0), LPARAM(0));
    }
    Ok(())
}

/// Brings the window to the front. Windows may refuse focus to a process
/// the user isn't using, so it is also lifted in the z-order directly.
pub fn raise(h: HWND) {
    unsafe {
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetWindowPos(h, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE);
        let _ = SetForegroundWindow(h);
    }
}

/// The title bar and its title: Windows' own, so the Mica behind the window
/// runs up through it as in Windows' Settings.
const CAPTION: u32 = 0xFFFF_FFFF;
const CAPTION_TEXT: u32 = 0xFFFF_FFFF;

/// The window's colour where Windows shows no Mica (transparency off).
const SOLID: Rgba = Rgba(0x20, 0x20, 0x20, 0xFF);
const SOLID_LIGHT: Rgba = Rgba(0xF3, 0xF3, 0xF3, 0xFF);
/// `TROUBLE` on a light window.
const TROUBLE_LIGHT: Rgba = Rgba(0xC4, 0x2B, 0x1C, 0xFF);

/// Dark or light title bar and Windows 11's Mica behind the whole window.
pub fn glass(hwnd: HWND, light: bool) {
    unsafe {
        let dark = BOOL::from(!light);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&dark as *const BOOL).cast(), size_of::<BOOL>() as u32);
        // Older Windows 11 builds ignore these and keep the dark title bar.
        for (attr, color) in [(DWMWA_CAPTION_COLOR, CAPTION), (DWMWA_TEXT_COLOR, CAPTION_TEXT)] {
            let _ = DwmSetWindowAttribute(hwnd, attr, (&color as *const u32).cast(), size_of::<u32>() as u32);
        }
        if !crate::winver::is_11() {
            // No Mica: the window paints its own background.
            return;
        }
        let kind = DWMSBT_MAINWINDOW;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &kind as *const _ as *const std::ffi::c_void, size_of_val(&kind) as u32);
        let m = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
    }
}

fn state(hwnd: HWND) -> Option<&'static mut Win> {
    let p = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut Win;
    // SAFETY: set from Box::into_raw in `create`, cleared in WM_NCDESTROY; only
    // `run` calls this, on the one UI thread, and `BUSY` keeps it to one
    // `&mut Win` at a time.
    unsafe { p.as_mut() }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if msg == WM_NCDESTROY {
        let p = unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) } as *mut Win;
        if !p.is_null() {
            if BUSY.get() {
                DOOMED.set(p);
            } else {
                drop(unsafe { Box::from_raw(p) });
            }
        }
        OPEN.with(|o| o.set(0));
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    if msg == WM_GETMINMAXINFO {
        let scale = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
        let info = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
        info.ptMinTrackSize.x = (MIN_W * scale) as i32;
        info.ptMinTrackSize.y = (MIN_H * scale) as i32;
        return LRESULT(0);
    }
    if msg == WM_CLOSE {
        // Outside `handle`: destroying frees the `Win` it would be using.
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
        return LRESULT(0);
    }
    run(hwnd, msg, wparam, lparam).unwrap_or_else(|| unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) })
}

/// Hands one message to the window, or keeps it for later when the window is
/// in the middle of another; `None` leaves it to Windows.
fn run(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    if BUSY.get() {
        // Only what `handle` does something with; Windows does the rest now.
        // (WM_DPICHANGED's lparam points at a RECT that is gone by then.)
        if matches!(msg, WM_SIZE | WM_CAPTURECHANGED | WM_ACTIVATE | WM_TIMER | WM_REDRAW_NOW | WM_REREAD_NOW | WM_TRAY_NOW) {
            LATER.with_borrow_mut(|q| q.push_back((msg, wparam, lparam)));
        }
        return None;
    }
    BUSY.set(true);
    let answer = state(hwnd).and_then(|w| w.handle(msg, wparam, lparam));
    for _ in 0..MAX_LATER {
        let Some((m, w, l)) = LATER.with_borrow_mut(|q| q.pop_front()) else { break };
        // Losing the mouse is old news once a new drag has taken it again.
        if m == WM_CAPTURECHANGED && unsafe { GetCapture() } == hwnd {
            continue;
        }
        if let Some(win) = state(hwnd) {
            let _ = win.handle(m, w, l);
        }
    }
    LATER.with_borrow_mut(|q| q.clear());
    BUSY.set(false);
    let doomed = DOOMED.replace(std::ptr::null_mut());
    if !doomed.is_null() {
        // SAFETY: from Box::into_raw in `create`, taken out of the window in
        // WM_NCDESTROY, and no `&mut Win` is left now.
        drop(unsafe { Box::from_raw(doomed) });
    }
    answer
}

impl Win {
    fn new(hwnd: HWND, dev: RenderDevice, scale: f32) -> Result<Win> {
        // What an earlier window was told is no news; a dialog still up is.
        backup::forget();
        if backup::state() == backup::State::Choosing {
            unsafe {
                SetTimer(Some(hwnd), TIMER_BACKUP, CHECK_MS, None);
            }
        }
        let c = &dev.compositor;
        let interop: ICompositorDesktopInterop = c.cast()?;
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, false)? };
        let root = c.CreateContainerVisual()?;
        root.SetRelativeSizeAdjustment(Vector2 { x: 1.0, y: 1.0 })?;
        target.SetRoot(&root)?;
        let content = c.CreateSpriteVisual()?;
        root.Children()?.InsertAtTop(&content)?;
        let surface = dev.create_surface(1.0, 1.0)?;
        Ok(Win {
            hwnd,
            dev,
            _target: target,
            content,
            surface,
            text: TextCache::default(),
            view: View { pages: pages(), page: 0, cfg: read_config(&config::config_path()).unwrap_or_default(), scroll: 0.0, drag: None, provider: 0, apps_said: None, unsaved: None, ptr: Pointer::default(), size: (0.0, 0.0), flip: None, notes: None, releases: Vec::new(), notes_h: Cell::new(0.0), tray: Vec::new(), search: Field::default(), search_return: None, nav_scroll: 0.0, highlight: None, edit: None, preview_scene: 0 },
            hits: Vec::new(),
            finger: None,
            tracking: false,
            scale,
            light: false,
            text_cursor: Cursor::default(),
            ime: ImeState::default(),
            half_char: None,
        })
    }

    fn handle(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        match msg {
            WM_SIZE => self.layout(),
            WM_DPICHANGED => {
                self.scale = (wparam.0 & 0xFFFF) as f32 / 96.0;
                let r = unsafe { &*(lparam.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                self.layout();
            }
            WM_ACTIVATE => {
                if wparam.0 == 0 {
                    self.view.search.let_go();
                    if let Some(edit) = &mut self.view.edit {
                        edit.field.let_go();
                    }
                    self.text_cursor.lost_keyboard(self.hwnd);
                }
                // Pick up edits made in the file or the island meanwhile.
                self.view.reload_config(&config::config_path());
                self.redraw();
                return None;
            }
            WM_LBUTTONDOWN => {
                let at = self.dip(lparam);
                // A finger lost on the way never lifted: start afresh.
                self.finger = None;
                self.view.ptr = Pointer { at: Some(at), down: true };
                // A finger may be scrolling: its tap counts when it lifts.
                if touch::from_finger() && !matches!(self.hit_at(at), Some(Hit::Slider(..))) {
                    self.finger = Some((at, at.1, false));
                    unsafe {
                        SetCapture(self.hwnd);
                    }
                    self.redraw();
                } else {
                    self.on_down(at);
                }
            }
            WM_MOUSEMOVE if self.finger.is_some() => {
                let (x, y) = self.dip(lparam);
                if let Some(((sx, sy), last, moved)) = self.finger.as_mut() {
                    *moved = *moved || touch::is_drag(x - *sx, y - *sy);
                    if *moved {
                        // The page follows the finger, and nothing stays pressed.
                        if *sx < SIDEBAR_W && *sy >= NAV_TOP {
                            self.view.nav_scroll -= y - *last;
                        } else {
                            self.view.scroll -= y - *last;
                        }
                        *last = y;
                        self.view.ptr = Pointer::default();
                        self.redraw();
                    }
                }
            }
            WM_LBUTTONUP if self.finger.is_some() => {
                // Taken first: letting go of the mouse sends WM_CAPTURECHANGED
                // straight away, and that clears it.
                let finger = self.finger.take();
                unsafe {
                    let _ = ReleaseCapture();
                }
                self.view.ptr = Pointer::default();
                match finger {
                    Some((at, _, false)) => self.on_down(at),
                    _ => self.redraw(),
                }
            }
            // Taken away (Alt+Tab, a dialog): no button-up follows.
            WM_CAPTURECHANGED => {
                self.finger = None;
                if self.view.drag.is_some() {
                    self.on_drag_end();
                }
            }
            WM_MOUSEMOVE if self.view.drag.is_some() => self.on_drag(self.dip(lparam).0),
            WM_LBUTTONUP if self.view.drag.is_some() => self.on_drag_end(),
            WM_MOUSEMOVE => self.on_hover(self.dip(lparam), wparam.0 & MK_LBUTTON != 0),
            WM_LBUTTONUP => {
                if self.view.ptr.down {
                    self.view.ptr.down = false;
                    self.redraw();
                }
            }
            WM_MOUSELEAVE => self.on_leave(),
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let mut point = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut point);
                }
                let mut x = point.x as f32 / self.scale;
                if crate::i18n::rtl() {
                    x = self.view.size.0 - x;
                }
                if x < SIDEBAR_W {
                    self.view.nav_scroll -= delta / 120.0 * WHEEL_STEP;
                } else {
                    self.view.scroll -= delta / 120.0 * WHEEL_STEP;
                }
                self.redraw();
            }
            WM_CHAR => {
                let Some(c) = crate::app::joined(&mut self.half_char, wparam.0 as u16) else { return Some(LRESULT(0)) };
                if self.view.edit.is_some() {
                    if c == '\r' || c == '\n' {
                        self.commit_edit();
                    } else if c == '\u{1b}' {
                        self.view.cancel_edit();
                        self.redraw();
                    } else {
                        if let Some(edit) = &mut self.view.edit {
                            edit.field.on_char(c, self.hwnd);
                        }
                        self.view.unsaved = None;
                        self.redraw();
                    }
                    return Some(LRESULT(0));
                }
                if !self.view.search.active() {
                    return Some(LRESULT(0));
                }
                if c == '\u{1b}' {
                    if self.view.search.text.is_empty() {
                        self.view.search.release();
                    } else {
                        self.view.search.text.clear();
                        self.view.search_changed();
                    }
                } else {
                    self.view.search.on_char(c, self.hwnd);
                    self.view.search_changed();
                }
                self.redraw();
                return Some(LRESULT(0));
            }
            WM_IME_SETCONTEXT => {
                let lp = LPARAM(lparam.0 & !(ISC_SHOWUICOMPOSITIONWINDOW as isize));
                return Some(unsafe { DefWindowProcW(self.hwnd, msg, wparam, lp) });
            }
            WM_IME_STARTCOMPOSITION if self.view.search.active() || self.view.editing_tab_name() => {
                self.begin_ime();
                self.text_cursor.composing(self.hwnd, true);
                return Some(LRESULT(0));
            }
            WM_IME_COMPOSITION if self.view.search.active() || self.view.editing_tab_name() => {
                let flags = lparam.0 as u32;
                if flags & GCS_RESULTSTR.0 != 0 {
                    let done = crate::app::ime_string(self.hwnd, GCS_RESULTSTR);
                    if !self.ime.active {
                        self.begin_ime();
                    }
                    self.ime_retype(&done);
                    self.ime.active = false;
                    self.text_cursor.composing(self.hwnd, false);
                    self.text_cursor.composing(self.hwnd, true);
                }
                if flags & GCS_COMPSTR.0 != 0 || flags & GCS_RESULTSTR.0 == 0 {
                    let now = if flags & GCS_COMPSTR.0 != 0 { crate::app::ime_string(self.hwnd, GCS_COMPSTR) } else { String::new() };
                    if self.ime.active || !now.is_empty() {
                        if !self.ime.active {
                            self.begin_ime();
                        }
                        self.ime_retype(&now);
                    }
                }
                return Some(LRESULT(0));
            }
            WM_IME_ENDCOMPOSITION if self.view.search.active() || self.view.editing_tab_name() => {
                if self.ime.active {
                    self.ime_retype("");
                    self.ime.active = false;
                }
                self.text_cursor.composing(self.hwnd, false);
                return Some(LRESULT(0));
            }
            WM_IME_REQUEST if self.text_cursor.answer(self.hwnd, wparam.0, lparam) => return Some(LRESULT(1)),
            WM_KILLFOCUS => {
                self.view.search.let_go();
                if let Some(edit) = &mut self.view.edit {
                    edit.field.let_go();
                }
                self.text_cursor.lost_keyboard(self.hwnd);
                return None;
            }
            WM_TIMER if wparam.0 == TIMER_APPS => {
                if !apps::looking() {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_APPS);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_SLIDE => {
                let done = self.view.flip.is_none_or(|(.., at)| at.elapsed() >= Duration::from_millis(widgets::SWITCH_MS));
                if done {
                    self.view.flip = None;
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_SLIDE);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_CHECK => {
                if feeds::check() != Check::Checking {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_CHECK);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_BACKUP => {
                if backup::state() != backup::State::Choosing {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_BACKUP);
                    }
                }
                self.redraw();
            }
            WM_TIMER if wparam.0 == TIMER_HIGHLIGHT => {
                let done = self.view.highlight.is_none_or(|(.., at)| at.elapsed() >= Duration::from_millis(HIGHLIGHT_MS));
                if done {
                    self.view.highlight = None;
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_HIGHLIGHT);
                    }
                }
                self.redraw();
            }
            WM_REDRAW_NOW => self.redraw(),
            WM_TRAY_NOW => {
                if self.look_at_tray() {
                    self.view.reveal_highlight();
                    self.view.clamp_scroll();
                    self.redraw();
                }
            }
            WM_REREAD_NOW => {
                self.view.reload_config(&config::config_path());
                self.retitle();
                self.redraw();
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }

    fn dip(&self, lparam: LPARAM) -> (f32, f32) {
        let x = (lparam.0 & 0xFFFF) as i16 as f32;
        let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
        let x = x / self.scale;
        // Mirrored as the drawing is.
        (if crate::i18n::rtl() { self.view.size.0 - x } else { x }, y / self.scale)
    }

    fn begin_ime(&mut self) {
        if self.view.editing_tab_name() {
            if let Some(edit) = &self.view.edit {
                self.ime.begin(&edit.field);
            }
        } else {
            self.ime.begin(&self.view.search);
        }
    }

    fn ime_retype(&mut self, want: &str) {
        if self.view.editing_tab_name() {
            if let Some(edit) = &mut self.view.edit {
                self.ime.compose(&mut edit.field, want);
            }
            self.redraw();
            return;
        }
        self.ime.compose(&mut self.view.search, want);
        self.view.search_changed();
        self.redraw();
    }

    fn commit_edit(&mut self) {
        let Some(edit) = self.view.edit.as_ref() else { return };
        let kind = edit.kind;
        let text = edit.field.text.trim().to_string();
        let original = edit.original.clone();
        match kind {
            EditKind::TabName => {
                self.view.cancel_edit();
                if text != original {
                    self.write("ai", "tab_name", &toml_string(&text));
                }
                self.redraw();
            }
            EditKind::TopOffset => match number_action(&text, &original) {
                Ok(Some(value)) => {
                    self.view.cancel_edit();
                    self.write("island", "top_offset", &number_text(value));
                    self.redraw();
                }
                Ok(None) => {
                    self.view.cancel_edit();
                    self.redraw();
                }
                Err(()) => {
                    self.view.unsaved = Some(tr("Enter a number of 0 or more").into());
                    self.redraw();
                }
            },
        }
    }

    /// The mouse moved: redraws only when it is over something else now.
    fn on_hover(&mut self, at: (f32, f32), down: bool) {
        if touch::from_finger() {
            return;
        }
        self.track_leave();
        let was = (under(&self.hits, self.view.ptr.at), self.view.ptr.down);
        self.view.ptr = Pointer { at: Some(at), down };
        if (under(&self.hits, self.view.ptr.at), down) != was {
            self.redraw();
        }
    }

    fn on_leave(&mut self) {
        self.tracking = false;
        let was = under(&self.hits, self.view.ptr.at);
        self.view.ptr = Pointer::default();
        if was.is_some() {
            self.redraw();
        }
    }

    /// Asks Windows for WM_MOUSELEAVE, once each time the mouse comes in.
    fn track_leave(&mut self) {
        if self.tracking {
            return;
        }
        let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: self.hwnd, dwHoverTime: 0 };
        self.tracking = unsafe { TrackMouseEvent(&mut t).is_ok() };
    }

    /// Matches the drawing surface to the client area and redraws.
    fn layout(&mut self) {
        let mut r = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut r);
        }
        let (pw, ph) = ((r.right - r.left).max(1) as f32, (r.bottom - r.top).max(1) as f32);
        if (pw, ph) != (self.view.size.0 * self.scale, self.view.size.1 * self.scale) || self.view.size.0 == 0.0 {
            if let Err(e) = self.resize(pw, ph) {
                log::debug(&format!("settings resize failed: {e}"));
                return;
            }
            self.view.size = (pw / self.scale, ph / self.scale);
        }
        self.redraw();
    }

    fn resize(&mut self, pw: f32, ph: f32) -> Result<()> {
        self.surface = self.dev.create_surface(pw, ph)?;
        let brush = self.dev.compositor.CreateSurfaceBrushWithSurface(&self.surface)?;
        brush.SetStretch(CompositionStretch::None)?;
        brush.SetHorizontalAlignmentRatio(0.0)?;
        brush.SetVerticalAlignmentRatio(0.0)?;
        self.content.SetBrush(&brush)?;
        self.content.SetSize(Vector2 { x: pw, y: ph })
    }

    /// Slides the switch for `table`.`key` over to `on`.
    fn start_slide(&mut self, table: &'static str, key: &'static str, on: bool) {
        self.view.flip = Some((table, key, on, Instant::now()));
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_SLIDE, SLIDE_FRAME_MS, None);
        }
    }

    fn redraw(&mut self) {
        // The window can follow the island theme, an explicit choice, or Windows.
        let active = self.view.cfg.active_theme();
        let accent = active.accent;
        let light = self.view.cfg.window_light();
        if light != self.light {
            self.light = light;
            glass(self.hwnd, light);
        }
        widgets::set_light(light);
        let theme = Theme { text: ink(), subtext: faint(0x9E), accent: widgets::window_accent(accent), ..Theme::default() };
        let mut hits = Vec::new();
        let surface = self.surface.clone();
        let dwrite = self.dev.dwrite.clone();
        self.view.clamp_scroll();
        self.view.clamp_nav(self.view.size.1);
        let blur = crate::render::blur_behind();
        let view = &self.view;
        let mut cursor = None;
        let res = draw_on(&surface, &dwrite, &self.text, &theme, self.scale, |p| {
            view.draw(p, !blur, &mut hits);
            cursor = p.take_cursor();
        });
        if let Err(e) = res {
            log::debug(&format!("settings draw failed: {e}"));
        }
        let at = cursor.map(|r| crate::ui::ime::in_window(r, self.scale, (0, 0)));
        self.text_cursor.drawn(self.hwnd, at);
        // The setup's window shares the controls and is always dark.
        widgets::set_light(false);
        self.hits = hits;
    }

    /// What is under (`x`, `y`): the topmost hit.
    fn hit_at(&self, (x, y): (f32, f32)) -> Option<Hit> {
        self.hits.iter().rev().find(|(r, _)| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h).map(|(_, h)| h.clone())
    }

    fn on_down(&mut self, (x, y): (f32, f32)) {
        let Some(hit) = self.hit_at((x, y)) else {
            return;
        };
        if !matches!(hit, Hit::Search) {
            self.view.search.let_go();
        }
        if !matches!(hit, Hit::Edit(_)) {
            self.view.cancel_edit();
        }
        match hit {
            Hit::Search => {
                self.view.search.focus(self.hwnd);
                self.redraw();
                return;
            }
            Hit::SearchResult(hit) => {
                self.view.open_search_hit(hit);
                self.after_page_change(hit.page);
                if hit.row.is_some() {
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_HIGHLIGHT, 100, None);
                    }
                }
                self.redraw();
                return;
            }
            Hit::Edit(i) => {
                if self.view.begin_edit(i, self.hwnd) {
                    self.redraw();
                }
                return;
            }
            Hit::ResetTopOffset => self.write("island", "top_offset", &number_text(config::TOP_OFFSET_DEFAULT)),
            Hit::Nav(i) => {
                self.view.leave_search();
                self.view.prepare_page(i);
                self.after_page_change(i);
            }
            Hit::Toggle(t, k, on) => {
                self.start_slide(t, k, on);
                let value = on.to_string();
                match needs(t, k, on) {
                    Some(other) => self.write_all(t, &[(k, &value), (other, "true")]),
                    None => self.write(t, k, &value),
                }
            }
            Hit::Choice(t, k, v) => self.write(t, k, &toml_string(v)),
            Hit::Panel(name, on) => {
                let list = toggle_panel(&self.view.cfg.panels, name, on);
                if list.is_empty() {
                    // At least one tab stays.
                    self.redraw();
                    return;
                }
                self.start_slide("panels", name, on);
                self.write_all("", &[("panels", &toml_array(&list)), ("panels_version", &config::PANELS_VERSION.to_string())]);
            }
            Hit::Theme(name) => self.write("", "theme", &toml_string(&name)),
            Hit::Language(code) => self.write("general", "language", &toml_string(code)),
            Hit::Unmute(app) => {
                let list: Vec<String> = self.view.cfg.notifications.muted_apps.iter().filter(|a| **a != app).cloned().collect();
                self.write("notifications", "muted_apps", &toml_array(&list));
            }
            Hit::Unskip(app) => {
                let list: Vec<String> = self.view.cfg.clipboard.skip_apps.iter().filter(|a| **a != app).cloned().collect();
                self.write("clipboard", "skip_apps", &toml_array(&list));
            }
            Hit::OpenData => shell_open(&config::data_dir().to_string_lossy()),
            Hit::OpenConfig => shell_open(&config::config_path().to_string_lossy()),
            Hit::Export | Hit::ChooseBackup => {
                if matches!(hit, Hit::Export) { backup::export() } else { backup::choose() }
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_BACKUP, CHECK_MS, None);
                }
            }
            Hit::Restore => {
                if backup::restore() {
                    crate::update::ask_restart();
                }
            }
            Hit::ForgetBackup => backup::forget(),
            Hit::WhatsNew => {
                self.view.releases = notes::releases();
                self.view.notes = Some(0);
                self.view.scroll = 0.0;
            }
            Hit::Notes(NotesHit::Version(i)) => {
                self.view.notes = Some(i);
                self.view.scroll = 0.0;
            }
            Hit::NotesBack => self.view.close_notes(),
            Hit::Project => shell_open(crate::update::PAGE),
            Hit::Support => shell_open(crate::update::SPONSOR),
            Hit::Channel => shell_open(crate::update::CHANNEL),
            Hit::Discord => shell_open(crate::update::DISCORD),
            Hit::CheckUpdate => crate::update::check_now(),
            Hit::InstallUpdate => crate::update::ask_install(),
            Hit::ClosedScene(scene) => {
                self.view.preview_scene = scene.min(3);
            }
            Hit::ResetClosed => self.reset_closed(),
            Hit::Slider(i, track) => {
                if self.view.slider_disabled(i) {
                    return;
                }
                unsafe {
                    SetCapture(self.hwnd);
                }
                self.view.drag = Some((i, track, 0.0));
                self.on_drag(x);
                return;
            }
            Hit::Cal(h) => self.on_calendar(h),
            Hit::Apps(h) => self.on_apps(h),
            Hit::Tray(h) => {
                let (shown, hidden) = h.lists(&self.view.cfg.taskbar);
                self.write_all("taskbar", &[("tray_shown", &toml_array(&shown)), ("tray_hidden", &toml_array(&hidden))]);
            }
        }
        self.redraw();
    }

    fn on_apps(&mut self, h: AppsHit) {
        let add = |w: &mut Self, new: config::AiApp| match apps::apps_after_adding(&w.view.cfg, new) {
            Some(list) => {
                w.write("ai", "apps", &crate::ai::apps_toml(&list));
                w.view.apps_said = None;
            }
            None => w.view.apps_said = Some(k!("It is in the AI tab already.")),
        };
        match h {
            AppsHit::Show(id, show) => {
                let outcome = apps::hidden_after(&self.view.cfg, id, show);
                let failure = if show {
                    k!("The AI tab is full. Hide or remove another assistant first.")
                } else {
                    k!("Keep at least one assistant visible")
                };
                if let Some(list) = apps_message(&mut self.view, outcome, failure) {
                    self.write("ai", "hidden", &toml_array(&list));
                }
            }
            AppsHit::Remove(i) => {
                let outcome = apps::apps_after_removing(&self.view.cfg, i);
                if let Some(list) = apps_message(&mut self.view, outcome, k!("Keep at least one assistant visible")) {
                    self.write("ai", "apps", &crate::ai::apps_toml(&list));
                }
            }
            AppsHit::Add(new) => add(self, new),
            AppsHit::Paste => {
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                match crate::ai::from_paste(&text) {
                    Some(new) => add(self, new),
                    None => self.view.apps_said = Some(k!("The clipboard has no link or program path.")),
                }
            }
            AppsHit::Player(id) => self.write("music", "player", &toml_string(&id)),
            AppsHit::ClearFavicons => {
                crate::ui::site_icons::clear_cache();
            }
        }
    }

    fn on_calendar(&mut self, h: CalHit) {
        match h {
            CalHit::Provider(i) => self.view.provider = i,
            CalHit::Open(i) => shell_open(PROVIDERS[i.min(PROVIDERS.len() - 1)].page),
            CalHit::Paste => {
                // Only on a press: the clipboard is read once and not kept.
                let text = crate::clipboard::watch::read_text(self.hwnd).unwrap_or_default();
                feeds::add(&text);
                unsafe {
                    SetTimer(Some(self.hwnd), TIMER_CHECK, CHECK_MS, None);
                }
            }
            CalHit::Remove(i) => feeds::remove(i),
        }
    }

    fn on_drag(&mut self, x: f32) {
        let Some((i, track, _)) = self.view.drag else { return };
        if self.view.slider_disabled(i) {
            return;
        }
        let Some((_, _, min, max, step)) = self.view.slider_of(i) else { return };
        let v = slider_value((x - track.x) / track.w, min, max, step);
        self.view.drag = Some((i, track, v));
        self.redraw();
    }

    fn on_drag_end(&mut self) {
        // Taken before letting go, which runs WM_CAPTURECHANGED at once.
        let drag = self.view.drag.take();
        unsafe {
            let _ = ReleaseCapture();
        }
        // A finger leaves nothing under it to light up.
        self.view.ptr = if touch::from_finger() { Pointer::default() } else { Pointer { down: false, ..self.view.ptr } };
        let Some((i, _, v)) = drag else { return };
        if self.view.slider_disabled(i) {
            self.redraw();
            return;
        }
        if let Some((t, k, _, _, step)) = self.view.slider_of(i) {
            self.write(t, k, &slider_toml(v, step));
        }
        self.redraw();
    }

    /// Sets one key in config.toml (the island reloads it by itself).
    /// Looks at the icons by the clock again, on the page that lists them;
    /// whether the list has changed.
    fn look_at_tray(&mut self) -> bool {
        let v = &mut self.view;
        if !v.pages[v.page].rows.iter().any(|r| matches!(r.control, Control::TrayIcons)) {
            return false;
        }
        let hwnd = self.hwnd.0 as isize;
        let named = move || unsafe {
            let _ = PostMessageW(Some(HWND(hwnd as *mut _)), WM_TRAY_NOW, WPARAM(0), LPARAM(0));
        };
        tray::look(&mut v.tray, &self.dev, self.scale, !self.light, named)
    }

    fn after_page_change(&mut self, page: usize) {
        self.look_at_tray();
        self.view.reveal_highlight();
        if self.view.pages[page].rows.iter().any(|row| matches!(row.control, Control::AiAdd)) {
            // What was installed since is found too.
            apps::look_again();
            unsafe {
                SetTimer(Some(self.hwnd), TIMER_APPS, CHECK_MS, None);
            }
        }
    }

    fn write(&mut self, table: &str, key: &str, value: &str) {
        self.write_all(table, &[(key, value)]);
    }

    /// The title bar, in the current language.
    fn retitle(&self) {
        unsafe {
            let _ = SetWindowTextW(self.hwnd, &HSTRING::from(tr("PixelPerch Settings")));
        }
    }

    fn write_all(&mut self, table: &str, keys: &[(&str, &str)]) {
        match super::edit::save_keys(table, keys) {
            Ok(c) => {
                // The words change at once; the island follows when it reads the file.
                if crate::i18n::apply(&c.general.language) {
                    self.retitle();
                }
                self.view.cfg = c;
                self.view.unsaved = None;
            }
            Err(e) => {
                log::debug(&format!("settings: {e}"));
                self.view.unsaved = Some(why_unsaved(&e));
            }
        }
    }

    fn write_changes(&mut self, changes: &[super::edit::Change]) {
        match super::edit::save_changes(changes) {
            Ok(c) => {
                if crate::i18n::apply(&c.general.language) {
                    self.retitle();
                }
                self.view.cfg = c;
                self.view.unsaved = None;
            }
            Err(e) => {
                log::debug(&format!("settings: {e}"));
                self.view.unsaved = Some(why_unsaved(&e));
            }
        }
    }

    fn reset_closed(&mut self) {
        let changes = super::model::reset_closed_changes();
        self.write_changes(&changes);
    }
}

/// Shows a failure in the AI page, or clears an older one after a successful
/// hide, restore, add or delete.
fn apps_message<T>(view: &mut View, outcome: Option<T>, failure: &'static str) -> Option<T> {
    if outcome.is_some() {
        view.apps_said = None;
    } else {
        view.apps_said = Some(failure);
    }
    outcome
}

#[derive(Clone, Copy)]
enum SearchSlotKind {
    Heading(usize),
    Page(SearchHit),
    Row(SearchHit),
}

#[derive(Clone, Copy)]
struct SearchSlot {
    rect: RectF,
    kind: SearchSlotKind,
}

fn search_slots(hits: &[SearchHit], top: f32, x: f32, w: f32) -> (Vec<SearchSlot>, f32) {
    let mut out = Vec::new();
    let mut y = top;
    let mut i = 0;
    while i < hits.len() {
        let page = hits[i].page;
        let mut end = i + 1;
        while end < hits.len() && hits[end].page == page {
            end += 1;
        }
        let group = &hits[i..end];
        if group.len() == 1 && group[0].row.is_none() {
            out.push(SearchSlot { rect: RectF { x, y, w, h: SEARCH_CARD_H }, kind: SearchSlotKind::Page(group[0]) });
            y += SEARCH_CARD_H + SEARCH_GROUP_GAP;
        } else {
            out.push(SearchSlot { rect: RectF { x, y, w, h: SEARCH_HEAD_H }, kind: SearchSlotKind::Heading(page) });
            y += SEARCH_HEAD_H;
            for hit in group {
                out.push(SearchSlot { rect: RectF { x, y, w, h: SEARCH_CARD_H }, kind: SearchSlotKind::Row(*hit) });
                y += SEARCH_CARD_H + SEARCH_GAP;
            }
            y += SEARCH_GROUP_GAP - SEARCH_GAP;
        }
        i = end;
    }
    (out, (y - top - SEARCH_GROUP_GAP).max(0.0))
}

impl View {
    fn reload_config(&mut self, path: &std::path::Path) -> bool {
        refresh_config(&mut self.cfg, path)
    }

    /// The whole window; `backdrop` when Windows paints no glass behind it.
    fn draw(&self, p: &mut Painter, backdrop: bool, hits: &mut Vec<(RectF, Hit)>) {
        let (w, h) = self.size;
        if crate::i18n::rtl() {
            p.mirror(w);
        }
        if backdrop {
            p.round_rect(RectF { x: 0.0, y: 0.0, w, h }, 0.0, if widgets::is_light() { SOLID_LIGHT } else { SOLID });
        }
        self.draw_sidebar(p, h, hits);
        let area = RectF { x: SIDEBAR_W, y: 0.0, w: w - SIDEBAR_W, h };
        if self.search_active() {
            self.draw_search(p, area, hits);
        } else {
            match self.notes {
                Some(shown) => self.draw_notes(p, area, shown, hits),
                None => self.draw_page(p, area, hits),
            }
        }
    }

    /// What's new: its title and Back, then the versions and one's notes.
    fn draw_notes(&self, p: &mut Painter, area: RectF, shown: usize, hits: &mut Vec<(RectF, Hit)>) {
        let (x, w) = (area.x + PAD, self.content_w());
        let title = TextStyle { size: 28.0, weight: 600, color: ink(), ..TextStyle::default() };
        p.text(tr("What's new"), RectF { x, y: TITLE_Y, w, h: 38.0 }, &title);
        let sub = TextStyle { size: 13.0, color: faint(0xA8), ..TextStyle::default() };
        p.text(tr("Everything that changed in each version"), RectF { x, y: SUBTITLE_Y, w, h: 20.0 }, &sub);
        let back = tr("Back");
        let b = widgets::button(p, &self.ptr, x + w - widgets::button_w(p, back), TITLE_Y + 4.0, back);
        hits.push((b, Hit::NotesBack));
        let view = RectF { x: area.x, y: TOP, w: area.w, h: area.h - TOP };
        if self.scroll > 0.0 {
            widgets::hairline(p, area.x, TOP - 1.0, area.w);
        }
        p.push_clip(view);
        let mut got = Vec::new();
        let used = notes_view::draw(p, &self.ptr, x, TOP - self.scroll, w, &self.releases, shown, &mut got);
        p.pop_clip();
        self.notes_h.set(used);
        let shows = |r: RectF| r.y + r.h > view.y && r.y < view.y + view.h;
        hits.extend(got.into_iter().filter(|(r, _)| shows(*r)).map(|(r, h)| (r, Hit::Notes(h))));
    }

    /// Back from What's new to the page it was opened from.
    fn close_notes(&mut self) {
        self.notes = None;
        self.releases = Vec::new();
        self.notes_h.set(0.0);
        self.scroll = 0.0;
    }

    fn search_active(&self) -> bool {
        !self.search.text.trim().is_empty()
    }

    fn editing_tab_name(&self) -> bool {
        matches!(self.edit, Some(EditState { kind: EditKind::TabName, .. }))
    }

    fn search_hits(&self) -> Vec<SearchHit> {
        search_pages(&self.pages, &self.search.text)
    }

    fn search_changed(&mut self) {
        if self.search_active() {
            if self.search_return.is_none() {
                self.search_return = Some(SearchReturn {
                    page: self.page,
                    scroll: self.scroll,
                    notes: self.notes,
                    releases: self.releases.clone(),
                    notes_h: self.notes_h.get(),
                });
                self.notes = None;
                self.releases.clear();
                self.notes_h.set(0.0);
            }
            self.scroll = 0.0;
            self.highlight = None;
        } else if let Some(returned) = self.search_return.take() {
            self.page = returned.page;
            self.scroll = returned.scroll;
            self.notes = returned.notes;
            self.releases = returned.releases;
            self.notes_h.set(returned.notes_h);
            self.highlight = None;
        }
    }

    fn prepare_page(&mut self, page: usize) {
        self.close_notes();
        self.page = page;
        self.scroll = 0.0;
        self.apps_said = None;
        self.tray.clear();
    }

    fn leave_search(&mut self) {
        self.search.text.clear();
        self.search.let_go();
        self.search_return = None;
        self.highlight = None;
    }

    fn top_offset_screen(&self) -> Option<(f32, i32, i32)> {
        let monitor = crate::app::choose_monitor(&self.cfg)?;
        let screen = monitor.rect;
        let work = crate::monitors::work_area(screen);
        let clear = (crate::app::BAR_CLEAR_DIP * monitor.scale).round() as i32;
        let mut area = crate::layout::island_space(screen, work, clear, self.cfg.island.reserve);
        area.bottom = crate::layout::usable_bottom(screen, work);
        Some((monitor.scale, area.top, area.bottom))
    }

    fn top_offset_max(&self) -> f32 {
        self.top_offset_screen().map_or(TOP_OFFSET_FALLBACK_MAX, |(scale, top, bottom)| crate::layout::max_top_offset(&self.cfg.island, scale, top, bottom))
    }

    fn effective_top_offset(&self, raw: f32) -> f32 {
        let Some((scale, top, bottom)) = self.top_offset_screen() else {
            return if raw.is_finite() { raw.max(0.0) } else { 0.0 };
        };
        let mut island = self.cfg.island.clone();
        island.top_offset = raw;
        crate::layout::effective_top_offset(&island, scale, top, bottom)
    }

    fn begin_edit(&mut self, row: usize, hwnd: HWND) -> bool {
        if self.edit.as_ref().is_some_and(|edit| edit.row == row) {
            self.edit.as_mut().expect("editing").field.focus(hwnd);
            return true;
        }
        self.cancel_edit();
        let control = self.pages.get(self.page).and_then(|page| page.rows.get(row)).map(|row| &row.control);
        match control {
            Some(Control::Slider { key: "top_offset", .. }) => {
                let text = number_text(self.effective_top_offset(self.cfg.island.top_offset));
                let mut field = Field::with_room(24);
                field.text = text.clone();
                field.focus(hwnd);
                self.edit = Some(EditState { kind: EditKind::TopOffset, row, field, original: text });
                self.unsaved = None;
                true
            }
            Some(Control::TabName) => {
                let text = self.cfg.ai.tab_name.clone();
                let mut field = Field::with_room(config::TAB_NAME_MAX);
                field.text = text.clone();
                field.focus(hwnd);
                self.edit = Some(EditState { kind: EditKind::TabName, row, field, original: text });
                self.unsaved = None;
                true
            }
            _ => false,
        }
    }

    fn cancel_edit(&mut self) {
        if let Some(mut edit) = self.edit.take() {
            edit.field.let_go();
            self.unsaved = None;
        }
    }

    fn open_search_hit(&mut self, hit: SearchHit) {
        self.search.text.clear();
        self.search.let_go();
        self.search_return = None;
        self.prepare_page(hit.page);
        self.highlight = None;
        if let Some(row) = hit.row {
            self.highlight = Some((self.page, row, Instant::now()));
        }
        self.clamp_scroll();
        self.reveal_highlight();
    }

    /// Keeps the highlighted search result on screen after its page's rows
    /// change height, such as when the tray icons finish loading.
    fn reveal_highlight(&mut self) {
        let Some((page, row, _)) = self.highlight else { return };
        if page != self.page || self.search_active() || self.notes.is_some() {
            return;
        }
        let heights = self.row_heights();
        let Some(&height) = heights.get(row) else { return };
        let (ys, _) = stack(&heights, &cards(&self.pages[page].rows));
        let y = Self::preview_room(&self.pages[page]) + ys[row];
        let view_h = (self.size.1 - TOP).max(1.0);
        self.scroll = (y + height + BOTTOM_ROOM / 2.0 - view_h).max(0.0).min(y);
        self.clamp_scroll();
    }

    fn nav_max_scroll(&self, h: f32) -> f32 {
        let content = self.pages.len() as f32 * NAV_STEP - NAV_STEP + NAV_H;
        (content - (h - NAV_TOP - NAV_BOTTOM).max(0.0)).max(0.0)
    }

    fn clamp_nav(&mut self, h: f32) {
        self.nav_scroll = self.nav_scroll.clamp(0.0, self.nav_max_scroll(h));
    }

    fn draw_sidebar(&self, p: &mut Painter, h: f32, hits: &mut Vec<(RectF, Hit)>) {
        draw_brand(p);
        let search = RectF { x: NAV_X, y: SEARCH_Y, w: SIDEBAR_W - 2.0 * NAV_X, h: SEARCH_H };
        p.round_rect(search, search.h / 2.0, faint(if self.search.active() { 0x1C } else { 0x0E }));
        p.icon(GLYPH_SEARCH, RectF { x: search.x + 10.0, w: 16.0, ..search }, 11.0, faint(0xA8));
        self.search.draw(p, RectF { x: search.x + 32.0, w: search.w - 42.0, ..search }, tr("Search settings"), 12.5);
        hits.push((search, Hit::Search));

        let nav_view = RectF { x: 0.0, y: NAV_TOP, w: SIDEBAR_W, h: (h - NAV_TOP - NAV_BOTTOM).max(0.0) };
        p.push_clip(nav_view);
        for (i, page) in self.pages.iter().enumerate() {
            let r = RectF { x: NAV_X, y: NAV_TOP + i as f32 * NAV_STEP - self.nav_scroll, w: SIDEBAR_W - 2.0 * NAV_X, h: NAV_H };
            let top = r.y.max(nav_view.y);
            let bottom = (r.y + r.h).min(nav_view.y + nav_view.h);
            if bottom <= top {
                continue;
            }
            self.draw_nav(p, r, page, i == self.page);
            hits.push((RectF { y: top, h: bottom - top, ..r }, Hit::Nav(i)));
        }
        p.pop_clip();
        let max_scroll = self.nav_max_scroll(h);
        if max_scroll > 0.0 {
            let content = self.pages.len() as f32 * NAV_STEP - NAV_STEP + NAV_H;
            let thumb_h = (nav_view.h * nav_view.h / content).max(24.0);
            let thumb_y = nav_view.y + (nav_view.h - thumb_h) * (self.nav_scroll / max_scroll).clamp(0.0, 1.0);
            p.round_rect(RectF { x: SIDEBAR_W - 6.0, y: thumb_y, w: 3.0, h: thumb_h }, 1.5, faint(0x38));
        }
        if let Some(r) = support_spot(h, self.pages.len()) {
            self.draw_support(p, r);
            hits.push((r, Hit::Support));
        }
    }

    /// The sidebar's Support link: a heart and its words, lit on hover.
    fn draw_support(&self, p: &mut Painter, r: RectF) {
        nav_item(p, r, self.ptr.look(r), false, SUPPORT_PINK, '\u{EB52}', tr("Support PixelPerch"));
    }

    /// One page in the sidebar: its icon in its colour and its name, on a
    /// lighter layer with the accent's bar beside it when chosen.
    fn draw_nav(&self, p: &mut Painter, r: RectF, page: &Page, on: bool) {
        nav_item(p, r, self.ptr.look(r), on, page.colour, page.glyph, tr(page.title));
    }

    fn row_height(&self, r: &Row) -> f32 {
        match r.control {
            Control::TrayIcons => tray::height(&self.tray, self.content_w()),
            Control::ClosedPreview => 184.0,
            _ => row_height(r, self.content_w(), &self.cfg),
        }
    }

    /// How wide the page's cards are.
    fn content_w(&self) -> f32 {
        (self.size.0 - SIDEBAR_W - 2.0 * PAD).min(CONTENT_MAX_W)
    }

    /// The preview's height and the gap under it, on the page that has one
    /// (the one with the themes).
    fn preview_room(page: &Page) -> f32 {
        if page.rows.iter().any(|r| matches!(r.control, Control::Themes)) { PREVIEW_H + CARD_GAP } else { 0.0 }
    }

    /// How tall each row of the page is.
    fn row_heights(&self) -> Vec<f32> {
        self.pages[self.page].rows.iter().map(|r| self.row_height(r)).collect()
    }

    /// Keeps the page's scroll within its content.
    fn clamp_scroll(&mut self) {
        let view_h = self.size.1 - TOP;
        if self.search_active() {
            let (_, total) = search_slots(&self.search_hits(), TOP, 0.0, self.content_w());
            self.scroll = self.scroll.clamp(0.0, (total - view_h + BOTTOM_ROOM).max(0.0));
            return;
        }
        if self.notes.is_some() {
            self.scroll = self.scroll.clamp(0.0, (self.notes_h.get() - view_h + BOTTOM_ROOM).max(0.0));
            return;
        }
        let page = &self.pages[self.page];
        let (_, rows) = stack(&self.row_heights(), &cards(&page.rows));
        let total = Self::preview_room(page) + rows;
        self.scroll = self.scroll.clamp(0.0, (total - view_h + BOTTOM_ROOM).max(0.0));
    }

    fn draw_page(&self, p: &mut Painter, area: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let page = &self.pages[self.page];
        let (x, w) = (area.x + PAD, self.content_w());
        draw_head(p, page, self.unsaved.as_deref(), x, w);
        let view = RectF { x: area.x, y: TOP, w: area.w, h: area.h - TOP };
        if self.scroll > 0.0 {
            // A fine line where the cards slide under the title.
            widgets::hairline(p, area.x, TOP - 1.0, area.w);
        }
        p.push_clip(view);
        let mut y = TOP - self.scroll;
        if Self::preview_room(page) > 0.0 {
            self.draw_preview(p, RectF { x, y, w, h: PREVIEW_H });
            y += Self::preview_room(page);
        }
        let heights = self.row_heights();
        let groups = cards(&page.rows);
        let (ys, _) = stack(&heights, &groups);
        let shows = |r: RectF| r.y + r.h > view.y && r.y < view.y + view.h;
        for g in groups {
            let last = g.end - 1;
            for i in g.clone() {
                let r = RectF { x, y: y + ys[i], w, h: heights[i] };
                if !shows(r) {
                    continue;
                }
                // Each setting on a card of its own, a little apart.
                let c = row_card(r, i == g.start, i == last);
                widgets::card(p, c);
                let lit_result = self.highlight.is_some_and(|(page, row, at)| page == self.page && row == i && at.elapsed() < Duration::from_millis(HIGHLIGHT_MS));
                if lit_result {
                    let accent = p.theme.accent;
                    p.round_rect(c, R_CARD, Rgba(accent.0, accent.1, accent.2, 0x2E));
                    p.round_rect_stroke(c, R_CARD, 1.5, accent);
                }
                if page.rows[i].control.flips() {
                    widgets::card_lit(p, c, self.ptr.look(r));
                }
                self.draw_row(p, r, i, &page.rows[i], hits);
            }
        }
        p.pop_clip();
        hits.retain(|(r, h)| matches!(h, Hit::Nav(_) | Hit::Search) || shows(*r));
    }

    fn draw_search(&self, p: &mut Painter, area: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let (x, w) = (area.x + PAD, self.content_w());
        let title = TextStyle { size: 28.0, weight: 600, color: ink(), ..TextStyle::default() };
        p.text(tr("Search settings"), RectF { x, y: TITLE_Y, w, h: 38.0 }, &title);
        let sub = TextStyle { size: 13.0, color: faint(0xA8), ..TextStyle::default() };
        p.text(&format!("“{}”", self.search.text.trim()), RectF { x, y: SUBTITLE_Y, w, h: 20.0 }, &sub);

        let found = self.search_hits();
        if found.is_empty() {
            let empty = TextStyle { size: 14.0, color: faint(0xA8), align: Align::Center, ..TextStyle::default() };
            p.text(tr("No matching settings"), RectF { x, y: TOP + 36.0, w, h: 24.0 }, &empty);
            return;
        }
        let view = RectF { x: area.x, y: TOP, w: area.w, h: area.h - TOP };
        let (slots, _) = search_slots(&found, TOP - self.scroll, x, w);
        p.push_clip(view);
        for slot in slots {
            if slot.rect.y + slot.rect.h <= view.y || slot.rect.y >= view.y + view.h {
                continue;
            }
            match slot.kind {
                SearchSlotKind::Heading(page) => {
                    let page = &self.pages[page];
                    p.icon(page.glyph, RectF { x: slot.rect.x, y: slot.rect.y + 2.0, w: 18.0, h: 18.0 }, 13.0, page.colour);
                    let st = TextStyle { size: 14.0, weight: 600, color: ink(), ..TextStyle::default() };
                    p.text(tr(page.title), RectF { x: slot.rect.x + 28.0, y: slot.rect.y + 1.0, w: slot.rect.w - 28.0, h: 22.0 }, &st);
                }
                SearchSlotKind::Page(hit) | SearchSlotKind::Row(hit) => {
                    let page = &self.pages[hit.page];
                    let row = hit.row.map(|row| &page.rows[row]);
                    let label = row.map_or(page.title, |row| row.label);
                    let desc = row.map_or(page.subtitle, |row| if row.desc.is_empty() { page.title } else { row.desc });
                    widgets::card(p, slot.rect);
                    widgets::card_lit(p, slot.rect, self.ptr.look(slot.rect));
                    let title_st = TextStyle { size: 14.0, weight: 600, color: ink(), ..TextStyle::default() };
                    p.text(tr(label), RectF { x: slot.rect.x + INSET, y: slot.rect.y + 10.0, w: slot.rect.w - 2.0 * INSET, h: 20.0 }, &title_st);
                    let desc_st = TextStyle { size: 12.0, color: faint(0xA8), ..TextStyle::default() };
                    p.text(tr(desc), RectF { x: slot.rect.x + INSET, y: slot.rect.y + 31.0, w: slot.rect.w - 2.0 * INSET, h: 18.0 }, &desc_st);
                    let top = slot.rect.y.max(view.y);
                    let bottom = (slot.rect.y + slot.rect.h).min(view.y + view.h);
                    hits.push((RectF { y: top, h: bottom - top, ..slot.rect }, Hit::SearchResult(hit)));
                }
            }
        }
        p.pop_clip();
    }

    /// The island as it will look: closed and open, in the current theme.
    fn draw_preview(&self, p: &mut Painter, r: RectF) {
        widgets::card(p, r);
        let theme = self.cfg.active_theme();
        let isl = &self.cfg.island;
        let fill = Rgba(theme.tint.0, theme.tint.1, theme.tint.2, theme.tint.3.max(0xC0));
        let cw = isl.collapsed_w.min(r.w / 2.0 - 40.0);
        let closed = RectF { x: r.x + r.w * 0.25 - cw / 2.0, y: r.y + r.h / 2.0 - isl.collapsed_h / 2.0, w: cw, h: isl.collapsed_h };
        p.round_rect(closed, isl.radius_collapsed.min(closed.h / 2.0), fill);
        p.circle(closed.x + closed.w - 18.0, closed.y + closed.h / 2.0, 3.5, theme.accent);
        let k = (r.h - 24.0) / isl.expanded_h;
        let open = RectF { w: isl.expanded_w * k, h: isl.expanded_h * k, x: r.x + r.w * 0.72 - isl.expanded_w * k / 2.0, y: r.y + 12.0 };
        p.round_rect(open, isl.radius_expanded * k, fill);
        let st = TextStyle { size: 11.0, align: Align::Center, ..TextStyle::default() };
        p.text(&format!("{} · {} · {}", tr("Music"), tr("Tasks"), tr("Clipboard")), RectF { y: open.y + 8.0, h: 16.0, ..open }, &TextStyle { color: theme.text, ..st });
        p.progress(RectF { x: open.x + 16.0, y: open.y + open.h - 22.0, w: open.w - 32.0, h: 4.0 }, 0.4, theme.accent);
    }

    /// How wide a row's control is, so its words stop short of it.
    fn control_w(&self, p: &Painter, row: &Row) -> f32 {
        match &row.control {
            Control::Toggle { .. } | Control::Panel(_) => {
                let st = TextStyle { size: 14.0, ..TextStyle::default() };
                let words = p.text_width(tr("On"), &st).max(p.text_width(tr("Off"), &st)).ceil();
                widgets::SWITCH_W + widgets::SWITCH_WORDS_GAP + words
            }
            Control::Choice { options, .. } => widgets::segments_width(p, &labels(options)),
            Control::Slider { key: "top_offset", .. } => SLIDER_W + 8.0 + widgets::button_w(p, tr("Default")) + 10.0 + VALUE_TEXT_W,
            Control::Slider { .. } => SLIDER_W + VALUE_W,
            Control::ResetClosed => widgets::button_w(p, tr("Restore collapsed settings")),
            Control::TabName => TAB_NAME_W,
            _ => 0.0,
        }
    }

    /// How far on the switch for `table`.`key` is drawn, from 0 to 1: `on`,
    /// unless it was just flipped there and is still sliding.
    fn slid(&self, table: &str, key: &str, on: bool) -> f32 {
        let settled = if on { 1.0 } else { 0.0 };
        match self.flip {
            Some((t, k, to, at)) if t == table && k == key && to == on => {
                let s = widgets::slide(at.elapsed().as_millis() as u64);
                if on { s } else { 1.0 - s }
            }
            _ => settled,
        }
    }

    fn draw_row(&self, p: &mut Painter, r: RectF, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        // A switch's whole card is pressed to flip it, so the whole card lights up.
        let look = if row.control.flips() { self.ptr.look(r) } else { Look::Idle };
        self.draw_label(p, r, row);
        let cy = r.y + r.h / 2.0;
        let right = r.x + r.w - INSET;
        match &row.control {
            Control::Toggle { table, key, get } => {
                let on = get(&self.cfg);
                widgets::switch_at(p, right, cy, self.slid(table, key, on), look);
                widgets::switch_words(p, right, cy, tr(if on { "On" } else { "Off" }));
                hits.push((r, Hit::Toggle(table, key, !on)));
            }
            Control::Panel(name) => {
                let on = self.cfg.panels.iter().any(|p| p == name);
                widgets::switch_at(p, right, cy, self.slid("panels", name, on), look);
                widgets::switch_words(p, right, cy, tr(if on { "On" } else { "Off" }));
                hits.push((r, Hit::Panel(name, !on)));
            }
            Control::Choice { table, key, options, get } => {
                let names = labels(options);
                let cur = get(&self.cfg);
                let chosen = options.iter().position(|(v, _)| *v == cur);
                let x = right - widgets::segments_width(p, &names);
                let segs = widgets::segments(p, &self.ptr, x, cy, &names, chosen);
                hits.extend(segs.into_iter().zip(options.iter()).map(|(s, (v, _))| (s, Hit::Choice(table, key, v))));
            }
            Control::Slider { .. } => self.draw_slider(p, right, cy, i, row, hits),
            Control::ResetClosed => {
                let label = tr("Restore collapsed settings");
                let bw = widgets::button_w(p, label);
                let r = RectF { x: right - bw, y: cy - 15.0, w: bw, h: 30.0 };
                widgets::button(p, &self.ptr, r.x, r.y, label);
                hits.push((r, Hit::ResetClosed));
            }
            Control::TabName => self.draw_tab_name(p, right, cy, i, hits),
            Control::Themes => self.draw_themes(p, r, hits),
            Control::Muted => {
                let hint = tr("None. Use the bell-off button on a notification to mute its app.");
                self.draw_chips(p, r, &self.cfg.notifications.muted_apps, hint, Hit::Unmute, hits);
            }
            Control::Skipped => {
                let hint = tr("None. Use the button on a clipboard item to skip its app.");
                self.draw_chips(p, r, &self.cfg.clipboard.skip_apps, hint, Hit::Unskip, hits);
            }
            Control::DataFolder => draw_data(p, &self.ptr, r, hits),
            Control::Backup => draw_backup(p, &self.ptr, r, &backup::state(), hits),
            Control::Updates => draw_updates(p, &self.ptr, r, &crate::update::status(), hits),
            Control::Language => self.draw_languages(p, r, hits),
            Control::Calendars => {
                let mut cal = Vec::new();
                calendars::draw(p, &self.ptr, r, self.provider, &mut cal);
                hits.extend(cal.into_iter().map(|(r, h)| (r, Hit::Cal(h))));
            }
            Control::TrayIcons => {
                let mut got = Vec::new();
                tray::draw(p, &self.ptr, r, &self.tray, &self.cfg.taskbar, &mut got);
                hits.extend(got.into_iter().map(|(r, h)| (r, Hit::Tray(h))));
            }
            Control::ClosedPreview => self.draw_closed_preview(p, r, hits),
            Control::AiAssistants | Control::AiAdd | Control::AiFavicons | Control::Player => {
                let mut got = Vec::new();
                match row.control {
                    Control::AiAssistants => apps::draw_assistants(p, &self.ptr, r, &self.cfg, &mut got),
                    Control::AiAdd => apps::draw_add(p, &self.ptr, r, &self.cfg, self.apps_said.map(tr), &mut got),
                    Control::AiFavicons => apps::draw_favicons(p, &self.ptr, r, &mut got),
                    _ => apps::draw_player(p, &self.ptr, r, &self.cfg, &mut got),
                }
                hits.extend(got.into_iter().map(|(r, h)| (r, Hit::Apps(h))));
            }
        }
    }

    /// The row's name, and what it does under it; a block's sit at its top.
    fn draw_label(&self, p: &mut Painter, r: RectF, row: &Row) {
        let room = self.control_w(p, row);
        let w = r.w - 2.0 * INSET - if room > 0.0 { room + 16.0 } else { 0.0 };
        let has_desc = !row.desc.is_empty();
        let top = if row.control.is_block() || has_desc { r.y + 12.0 } else { r.y + (r.h - 20.0) / 2.0 };
        let label = TextStyle { size: 14.0, color: ink(), ..TextStyle::default() };
        p.text(tr(row.label), RectF { x: r.x + INSET, y: top, w, h: 20.0 }, &label);
        if has_desc {
            let d = TextStyle { size: 12.0, color: faint(0xA8), ..TextStyle::default() };
            p.text(tr(row.desc), RectF { x: r.x + INSET, y: top + 21.0, w, h: 18.0 }, &d);
        }
    }

    /// A compact, fictional rendering of the closed island. It uses the same
    /// size and indicator decisions as the real pill, without starting music
    /// or reading notifications.
    fn draw_closed_preview(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let labels = [tr("Clock"), tr("Notifications"), tr("Timer"), tr("Playing")];
        let chosen = self.preview_scene.min(3);
        let x = r.x + INSET;
        let segs = widgets::segments(p, &self.ptr, x, r.y + 74.0, &labels, Some(chosen));
        for (i, rect) in segs.into_iter().enumerate() {
            hits.push((rect, Hit::ClosedScene(i)));
        }

        let stage = RectF { x: r.x + INSET, y: r.y + 94.0, w: r.w - 2.0 * INSET, h: 78.0 };
        p.round_rect(stage, R_CARD - 4.0, faint(0x08));

        let cfg = &self.cfg.island;
        let music = &self.cfg.music;
        let closed_lyrics = music.lyrics && music.closed_lyrics;
        let music_title = cfg.music_title || closed_lyrics;
        let size = match chosen {
            3 if cfg.music_line => SizeClass::Slim,
            3 if music_title => SizeClass::Music,
            3 => SizeClass::Collapsed,
            _ if cfg.idle == crate::config::Idle::Line => SizeClass::Slim,
            _ if cfg.idle == crate::config::Idle::Hidden => return,
            _ if cfg.idle == crate::config::Idle::Pill => SizeClass::Collapsed,
            _ => SizeClass::Idle,
        };
        let (mut w, mut h) = island_size_dip(cfg, size);
        let k = ((stage.w - 24.0) / w).min((stage.h - 16.0) / h).min(1.0);
        w *= k;
        h *= k;
        let pill = RectF { x: stage.x + (stage.w - w) / 2.0, y: stage.y + (stage.h - h) / 2.0, w, h };
        let theme = self.cfg.active_theme();
        let closed_theme = if !cfg.solid {
            cfg.closed_opacity.filter(|p| p.is_finite()).map(|p| theme.with_opacity(p)).unwrap_or_else(|| theme.clone())
        } else {
            theme.clone()
        };
        if size == SizeClass::Slim {
            let line = RectF { x: pill.x, y: pill.y + (pill.h - (cfg.slim_h * k).max(2.0)) / 2.0, w: pill.w, h: (cfg.slim_h * k).max(2.0) };
            p.round_rect(line, line.h / 2.0, Rgba(theme.tint.0, theme.tint.1, theme.tint.2, 0xD8));
            return;
        }
        let alpha = if cfg.closed_opacity.is_some() && !cfg.solid { closed_theme.tint.3 } else { closed_theme.tint.3.max(0xD8) };
        let fill = Rgba(closed_theme.tint.0, closed_theme.tint.1, closed_theme.tint.2, alpha);
        p.round_rect(pill, cfg.radius_collapsed.min(h / 2.0), fill);
        // Like the real closed island, the selected component replaces every
        // idle or collapsed scene while nothing is playing. Music keeps its
        // own layout and may still carry unread and calendar indicators.
        let codex_component = chosen != 3
            && self.cfg.components.collapsed == crate::config::CollapsedComponent::CodexQuota
            && matches!(size, SizeClass::Idle | SizeClass::Collapsed);
        if codex_component {
            let view = crate::magpie::monitor::QuotaView {
                enabled: true,
                waiting: false,
                state: crate::magpie::monitor::QuotaState::Ready(crate::magpie::CodexQuota {
                    remaining_percent: 58.0,
                    resets_at: chrono::Utc::now() + chrono::Duration::hours(2),
                    read_at: None,
                }),
            };
            crate::magpie::component::draw(p, pill, theme, &view);
            return;
        }

        let text_size = crate::app::IDLE_TEXT * k;
        let bold = TextStyle { size: text_size, weight: 600, color: theme.text, ..TextStyle::default() };
        let soft = TextStyle { size: text_size, color: theme.subtext, ..TextStyle::default() };
        let accent = TextStyle { size: text_size, color: theme.accent, ..TextStyle::default() };
        let time = "14:30";
        let date = match cfg.clock_date {
            crate::config::ClockDate::None => "",
            crate::config::ClockDate::Weekday => "Wed",
            crate::config::ClockDate::Day => "Wed 16 Dec",
            crate::config::ClockDate::Short => "16/12/2026",
            crate::config::ClockDate::Iso => "2026-12-16",
        };
        let timer = chosen == 2 && cfg.countdown_replaces_date;
        let date = if timer { "08:25" } else { date };
        let day_style = if timer { &accent } else { &soft };

        if size == SizeClass::Idle {
            let ui = cfg.clock_scale() * k;
            let idle_text = preview_idle_text_size(cfg, k);
            let bold = TextStyle { size: idle_text, weight: 600, color: theme.text, ..TextStyle::default() };
            let notification = (chosen == 1 && self.cfg.notifications.enabled)
                .then(|| crate::closed::notification_indicator(3, cfg.unread_display))
                .flatten();
            let calendar = (chosen == 1).then(crate::closed::calendar_indicator);
            let notif_widths = notification.as_ref().map(|ind| {
                let icon = 12.0 * ui;
                let badge = ind
                    .badge
                    .as_ref()
                    .map(|badge| (p.text_width(badge, &TextStyle { size: 8.5 * k, weight: 700, ..TextStyle::default() }).ceil() + 6.0).max(13.0 * k))
                    .unwrap_or(0.0);
                let full = icon + if badge > 0.0 { 2.0 * k + badge } else { 0.0 };
                (icon, full)
            });
            let time_w = p.text_width(time, &bold).ceil() + 1.0;
            let date_w = if date.is_empty() { 0.0 } else { p.text_width(date, day_style).ceil() + 1.0 };
            let plan = crate::closed::plan_idle(
                crate::closed::IdleWidths {
                    width: pill.w,
                    time: time_w,
                    date: date_w,
                    gap: crate::app::IDLE_GAP * ui,
                    pad: crate::app::IDLE_PAD * ui,
                    min_scale: crate::app::IDLE_MIN_SCALE,
                },
                notif_widths,
                calendar.as_ref().map(|_| 12.0 * ui),
                4.0 * ui,
            );
            let mut shown_date = if plan.show_date { date } else { "" };
            if timer && !cfg.countdown_replaces_date {
                shown_date = "";
            }
            let fitted = preview_idle_font_size(cfg, k, plan.scale);
            let time_style = TextStyle { size: fitted, weight: 600, color: theme.text, ..TextStyle::default() };
            let day_style = TextStyle { size: fitted, color: if timer { theme.accent } else { theme.subtext }, ..TextStyle::default() };
            let time_w = p.text_width(time, &time_style).ceil() + 1.0;
            let date_w = if shown_date.is_empty() { 0.0 } else { p.text_width(shown_date, &day_style).ceil() + 1.0 };
            let notif_w = plan.indicators.notification.then(|| {
                notif_widths.map(|(icon, full)| if plan.indicators.badge { full } else { icon }).unwrap_or(0.0)
            }).unwrap_or(0.0);
            let cal_w = if plan.indicators.calendar { 12.0 * ui } else { 0.0 };
            let mark = notif_w + cal_w + if plan.indicators.count() == 2 { 4.0 * ui } else { 0.0 };
            let gap = if date_w > 0.0 { crate::app::IDLE_GAP * ui * plan.scale } else { 0.0 };
            let mut tx = pill.x + ((pill.w - time_w - gap - date_w - mark) / 2.0).max(crate::app::IDLE_PAD * ui);
            p.text(time, RectF { x: tx, y: pill.y, w: time_w, h: pill.h }, &time_style);
            tx += time_w;
            if date_w > 0.0 {
                tx += gap;
                p.text(shown_date, RectF { x: tx, y: pill.y, w: date_w, h: pill.h }, &day_style);
                tx += date_w;
            }
            if plan.indicators.count() > 0 {
                tx += 4.0 * ui;
            }
            if let Some(ind) = notification.filter(|_| plan.indicators.notification) {
                let badge = if plan.indicators.badge { ind.badge.as_deref() } else { None };
                let width = if badge.is_some() { notif_w } else { 12.0 * ui };
                draw_preview_indicator(p, ind.kind, badge, RectF { x: tx, y: pill.y, w: width, h: pill.h }, k, theme);
                tx += width + if plan.indicators.calendar { 4.0 * ui } else { 0.0 };
            }
            if plan.indicators.calendar {
                draw_preview_indicator(p, crate::closed::ClosedIndicatorKind::Calendar, None, RectF { x: tx, y: pill.y, w: 12.0 * ui, h: pill.h }, k, theme);
            }
            return;
        }

        if size == SizeClass::Collapsed && chosen != 1 && chosen != 3 {
            return;
        }
        if size == SizeClass::Collapsed && chosen == 1 {
            let notification =
                self.cfg.notifications.enabled.then(|| crate::closed::notification_indicator(3, cfg.unread_display)).flatten();
            let notif_w = notification.as_ref().map(|ind| {
                let icon = 16.0 * k;
                let badge = ind.badge.as_ref().map(|b| (p.text_width(b, &TextStyle { size: 8.5 * k, weight: 700, ..TextStyle::default() }).ceil() + 6.0).max(13.0 * k));
                icon + badge.map_or(0.0, |w| 2.0 * k + w)
            }).unwrap_or(0.0);
            let cal_w = 16.0 * k;
            let gap = if notification.is_some() { 4.0 * k } else { 0.0 };
            let mut x = pill.x + pill.w - 14.0 * k - notif_w - gap - cal_w;
            if let Some(ind) = notification {
                draw_preview_indicator(p, ind.kind, ind.badge.as_deref(), RectF { x, y: pill.y, w: notif_w, h: pill.h }, k, theme);
                x += notif_w + gap;
            }
            draw_preview_indicator(p, crate::closed::ClosedIndicatorKind::Calendar, None, RectF { x, y: pill.y, w: cal_w, h: pill.h }, k, theme);
            return;
        }

        // Playing: cover, title/clock, bars, and the same music options as the island.
        let mut left = pill.x + 7.0 * k;
        if music.show_cover {
            let art = RectF { x: left, y: pill.y + (pill.h - 22.0 * k) / 2.0, w: 22.0 * k, h: 22.0 * k };
            p.round_rect(art, 5.0 * k, Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0x88));
            left += 31.0 * k;
        }
        let bars = RectF { x: pill.x + pill.w - 26.5 * k, y: pill.y, w: 19.5 * k, h: pill.h };
        for i in 0..3 {
            let bh = (5.0 + i as f32 * 3.0) * k;
            p.round_rect(RectF { x: bars.x + i as f32 * 6.0 * k, y: bars.y + (pill.h - bh) / 2.0, w: 3.0 * k, h: bh }, 1.5 * k, theme.accent);
        }
        let available = (bars.x - 6.0 * k - left).max(0.0);
        let notification = self
            .cfg
            .notifications
            .enabled
            .then(|| crate::closed::notification_indicator(3, cfg.unread_display))
            .flatten();
        let notif_widths = notification.as_ref().map(|ind| {
            let icon = 12.0 * k;
            let badge = ind
                .badge
                .as_ref()
                .map(|badge| (p.text_width(badge, &TextStyle { size: 8.5 * k, weight: 700, ..TextStyle::default() }).ceil() + 6.0 * k).max(13.0 * k))
                .unwrap_or(0.0);
            let full = icon + if badge > 0.0 { 2.0 * k + badge } else { 0.0 };
            (icon, full)
        });
        let calendar_w = 12.0 * k;
        let plan = crate::closed::indicator_plan(available, notif_widths, Some(calendar_w), 4.0 * k);
        let notif_w = if plan.notification {
            notif_widths.map(|(icon, full)| if plan.badge { full } else { icon }).unwrap_or(0.0)
        } else {
            0.0
        };
        let shown_calendar = if plan.calendar { calendar_w } else { 0.0 };
        let reserve = notif_w + shown_calendar + if plan.count() == 2 { 4.0 * k } else { 0.0 };
        let right = bars.x - 6.0 * k - reserve;
        if music_title {
            let clock_w = if music.clock { p.text_width(time, &soft).ceil() + 1.0 } else { 0.0 };
            let title = RectF { x: left, y: pill.y, w: (right - left - clock_w - if music.clock { 4.0 * k } else { 0.0 }).max(0.0), h: pill.h };
            if title.w > 12.0 * k {
                p.text(if closed_lyrics { "Current lyric line" } else { "Song title" }, title, &bold);
            }
            if music.clock {
                p.text(time, RectF { x: right - clock_w, y: pill.y, w: clock_w, h: pill.h }, &soft);
            }
        } else if music.clock {
            let tw = p.text_width(time, &soft).ceil() + 1.0;
            p.text(time, RectF { x: left + ((right - left - tw) / 2.0).max(0.0), y: pill.y, w: tw, h: pill.h }, &soft);
        }
        let mut ix = bars.x - 6.0 * k - reserve;
        if let Some(ind) = notification.filter(|_| plan.notification) {
            let badge = if plan.badge { ind.badge.as_deref() } else { None };
            let width = if badge.is_some() { notif_w } else { 12.0 * k };
            draw_preview_indicator(p, ind.kind, badge, RectF { x: ix, y: pill.y, w: width, h: pill.h }, k, theme);
            ix += width + if plan.calendar { 4.0 * k } else { 0.0 };
        }
        if plan.calendar {
            draw_preview_indicator(
                p,
                crate::closed::ClosedIndicatorKind::Calendar,
                None,
                RectF { x: ix, y: pill.y, w: calendar_w, h: pill.h },
                k,
                theme,
            );
        }
    }

    fn draw_slider(&self, p: &mut Painter, right: f32, cy: f32, i: usize, row: &Row, hits: &mut Vec<(RectF, Hit)>) {
        let Control::Slider { key, unit, get, .. } = &row.control else { return };
        let Some((_, _, min, max, step)) = self.slider_of(i) else { return };
        let is_gap = *key == "top_offset";
        let disabled = *key == "closed_opacity" && self.cfg.island.solid;
        let dragged = matches!(self.drag, Some((di, _, _)) if di == i);
        let v = match self.drag {
            Some((di, _, dv)) if di == i => dv,
            _ if is_gap => self.effective_top_offset(get(&self.cfg)),
            _ => get(&self.cfg),
        };
        let track = RectF { x: right - SLIDER_W, y: cy - 10.0, w: SLIDER_W, h: 20.0 };
        let hit = RectF { x: track.x - 10.0, y: cy - 14.0, w: track.w + 20.0, h: 28.0 };
        let look = if disabled { Look::Idle } else if dragged { Look::Pressed } else { self.ptr.look(hit) };
        widgets::slider(p, track, if max > min { (v - min) / (max - min) } else { 0.0 }, look);
        let st = TextStyle { size: 12.0, color: faint(if disabled { 0x60 } else { 0xC8 }), align: Align::Right, mono: true, ..TextStyle::default() };
        if is_gap {
            let reset_w = widgets::button_w(p, tr("Default"));
            let reset = RectF { x: track.x - reset_w - 8.0, y: cy - 15.0, w: reset_w, h: 30.0 };
            let value = RectF { x: reset.x - 10.0 - VALUE_TEXT_W, y: cy - 12.0, w: VALUE_TEXT_W, h: 24.0 };
            if let Some(edit) = self.edit.as_ref().filter(|edit| edit.row == i) {
                p.round_rect(value, R_CONTROL, faint(0x1C));
                p.round_rect_stroke(value, R_CONTROL, 1.0, faint(0x38));
                edit.field.draw(p, RectF { y: cy - 9.0, h: 18.0, ..value }, "", 12.0);
            } else {
                p.text(&format!("{}{unit}", number_text(v)), RectF { y: cy - 9.0, h: 18.0, ..value }, &st);
            }
            widgets::button(p, &self.ptr, reset.x, reset.y, tr("Default"));
            hits.push((reset, Hit::ResetTopOffset));
            hits.push((value, Hit::Edit(i)));
        } else {
            p.text(&format!("{}{unit}", slider_toml(v, step)), RectF { x: track.x - VALUE_W, y: cy - 9.0, w: VALUE_W - 16.0, h: 18.0 }, &st);
        }
        if !disabled {
            hits.push((hit, Hit::Slider(i, track)));
        }
    }

    fn draw_tab_name(&self, p: &mut Painter, right: f32, cy: f32, i: usize, hits: &mut Vec<(RectF, Hit)>) {
        let box_ = RectF { x: right - TAB_NAME_W, y: cy - 15.0, w: TAB_NAME_W, h: 30.0 };
        p.round_rect(box_, R_CONTROL, faint(0x1C));
        p.round_rect_stroke(box_, R_CONTROL, 1.0, faint(0x38));
        let text_rect = RectF { x: box_.x + 10.0, y: cy - 9.0, w: box_.w - 20.0, h: 18.0 };
        if let Some(edit) = self.edit.as_ref().filter(|edit| edit.row == i && edit.kind == EditKind::TabName) {
            edit.field.draw(p, text_rect, "", 13.0);
        } else {
            let custom = self.cfg.ai.custom_tab_name();
            let text = custom.unwrap_or_else(|| tr(crate::panels::PanelId::Ai.tab_title()));
            let style = TextStyle {
                size: 13.0,
                color: if custom.is_some() { p.theme.text } else { p.theme.subtext },
                ..TextStyle::default()
            };
            p.text(text, text_rect, &style);
        }
        hits.push((box_, Hit::Edit(i)));
    }

    fn draw_themes(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let in_row = themes_in_row(r.w);
        for (i, name) in self.cfg.theme_names().into_iter().enumerate() {
            let Some(t) = self.cfg.themes.get(name) else { continue };
            let x = r.x + INSET + (i % in_row) as f32 * (SWATCH_W + SWATCH_GAP);
            let card = RectF { x, y: r.y + 60.0 + (i / in_row) as f32 * SWATCH_STEP, w: SWATCH_W, h: 62.0 };
            let look = self.ptr.look(card);
            let ring = RectF { x: card.x - 3.5, y: card.y - 3.5, w: card.w + 7.0, h: card.h + 7.0 };
            if *name == self.cfg.theme {
                p.round_rect_stroke(ring, R_CARD + 2.0, 2.0, p.theme.accent);
            } else if look != Look::Idle {
                p.round_rect_stroke(ring, R_CARD + 2.0, 1.5, lit(0x40, look));
            }
            // On a light window a see-through card would show grey.
            let fill = Rgba(t.tint.0, t.tint.1, t.tint.2, if widgets::is_light() { 0xFF } else { t.tint.3.max(0xD0) });
            p.round_rect(card, R_CARD - 1.0, fill);
            p.sheen(card, R_CARD - 1.0, WHITE, 0x14);
            p.round_rect_stroke(card, R_CARD - 1.0, 1.0, faint(0x18));
            p.round_rect(RectF { x: card.x + 14.0, y: card.y + 14.0, w: 44.0, h: 10.0 }, 5.0, Rgba(t.text.0, t.text.1, t.text.2, 0xE0));
            p.circle(card.x + card.w - 18.0, card.y + 19.0, 5.0, t.accent);
            let st = TextStyle { size: 12.0, weight: 600, color: t.text, ..TextStyle::default() };
            p.text(&theme_name(name), RectF { x: card.x + 14.0, y: card.y + 34.0, w: card.w - 20.0, h: 18.0 }, &st);
            if look == Look::Pressed {
                p.round_rect(card, R_CARD - 1.0, Rgba(0, 0, 0, 0x30));
            }
            hits.push((card, Hit::Theme(name.to_string())));
        }
    }

    /// Every language as a chip; "Same as Windows" says which one that is.
    fn draw_languages(&self, p: &mut Painter, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
        let in_row = languages_in_row(r.w);
        // The chips share the card's width.
        let w = (r.w - 2.0 * INSET - (in_row - 1) as f32 * LANG_GAP) / in_row as f32;
        let chosen = chosen_language(&self.cfg.general.language);
        for (i, (code, name)) in languages().into_iter().enumerate() {
            let x = r.x + INSET + (i % in_row) as f32 * (w + LANG_GAP);
            let chip = RectF { x, y: r.y + LANG_TOP + (i / in_row) as f32 * LANG_STEP, w, h: LANG_H };
            let system = code == crate::i18n::SYSTEM;
            let sub = system.then(|| crate::i18n::windows_lang().native_name());
            widgets::chip(p, &self.ptr, chip, if system { tr(name) } else { name }, sub, code == chosen);
            hits.push((chip, Hit::Language(code)));
        }
    }

    /// A list of apps as chips, each with × to take it off; `hint` when empty.
    fn draw_chips(&self, p: &mut Painter, r: RectF, list: &[String], hint: &str, off: fn(String) -> Hit, hits: &mut Vec<(RectF, Hit)>) {
        let y = r.y + 58.0;
        if list.is_empty() {
            let st = TextStyle { size: 12.0, color: faint(0x80), ..TextStyle::default() };
            p.text(hint, RectF { x: r.x + INSET, y, w: r.w - 2.0 * INSET, h: 20.0 }, &st);
            return;
        }
        let st = TextStyle { size: 12.0, color: ink(), ..TextStyle::default() };
        let mut x = r.x + INSET;
        for app in list {
            let w = p.text_width(app, &st).ceil() + 40.0;
            let chip = RectF { x, y, w, h: 28.0 };
            p.round_rect(chip, R_CONTROL, faint(0x14));
            p.round_rect_stroke(chip, R_CONTROL, 1.0, faint(0x14));
            p.text(app, RectF { x: chip.x + 12.0, w: chip.w - 34.0, ..chip }, &st);
            let x_btn = RectF { x: chip.x + chip.w - 26.0, w: 24.0, ..chip };
            widgets::cross(p, &self.ptr, x_btn, 9.0);
            hits.push((x_btn, off(app.clone())));
            x += w + 8.0;
        }
    }

    fn slider_of(&self, i: usize) -> Option<(&'static str, &'static str, f32, f32, f32)> {
        match self.pages[self.page].rows.get(i)?.control {
            Control::Slider { table, key, min, max, step, .. } => {
                let max = if key == "top_offset" { self.top_offset_max() } else { max };
                Some((table, key, min, max, step))
            }
            _ => None,
        }
    }

    fn slider_disabled(&self, i: usize) -> bool {
        matches!(
            self.pages[self.page].rows.get(i).map(|r| &r.control),
            Some(Control::Slider { key: "closed_opacity", .. })
        ) && self.cfg.island.solid
    }
}

/// A tiny island as the logo, the app's name and "Settings".
/// Where the Support link sits: at the sidebar's foot, when that is
/// clear of the pages above it; otherwise only the About card has it.
fn support_spot(h: f32, pages: usize) -> Option<RectF> {
    let y = h - SUPPORT_FOOT - NAV_H;
    let below_pages = NAV_TOP + pages as f32 * NAV_STEP;
    (y >= below_pages).then_some(RectF { x: NAV_X, y, w: SIDEBAR_W - 2.0 * NAV_X, h: NAV_H })
}

/// A sidebar line, as Windows' navigation draws it: lit under the pointer;
/// when chosen, on a lighter layer with a short accent bar at its start.
fn nav_item(p: &mut Painter, r: RectF, look: Look, on: bool, colour: Rgba, glyph: char, name: &str) {
    let fill = match (on, look) {
        (true, Look::Pressed) | (false, Look::Hover) => 0x0A,
        (true, _) => 0x0F,
        (false, Look::Pressed) => 0x06,
        (false, Look::Idle) => 0x00,
    };
    if fill > 0 {
        p.round_rect(r, R_CONTROL, faint(fill));
    }
    if on {
        let bar = RectF { x: r.x, y: r.y + (r.h - NAV_BAR_H) / 2.0, w: NAV_BAR_W, h: NAV_BAR_H };
        p.round_rect(bar, NAV_BAR_W / 2.0, p.theme.accent);
    }
    p.icon(glyph, RectF { x: r.x + 14.0, w: NAV_ICON, ..r }, NAV_ICON, colour);
    let st = TextStyle { size: 14.0, color: ink(), ..TextStyle::default() };
    p.text(name, RectF { x: r.x + 44.0, w: r.w - 50.0, ..r }, &st);
}

/// The app's name over "Settings", beside its little notch.
fn draw_brand(p: &mut Painter) {
    let accent = p.theme.accent;
    p.round_rect(RectF { x: 20.0, y: 32.0, w: 26.0, h: 10.0 }, 5.0, Rgba(0, 0, 0, 0xFF));
    p.circle(41.0, 37.0, 2.0, accent);
    let title = TextStyle { size: 14.0, weight: 600, color: ink(), ..TextStyle::default() };
    p.text("PixelPerch", RectF { x: 56.0, y: 22.0, w: 160.0, h: 20.0 }, &title);
    let sub = TextStyle { size: 12.0, color: faint(0xA8), ..TextStyle::default() };
    p.text(tr("Settings"), RectF { x: 56.0, y: 41.0, w: 160.0, h: 16.0 }, &sub);
}

/// The page's title, large as Windows' Settings has it, with its one line under it.
/// What the window says when a change couldn't be saved.
fn why_unsaved(e: &SaveError) -> String {
    match e {
        SaveError::Disk(_) => trf("Not saved. PixelPerch can't write to its folder: {}", &[&config::data_dir().display()]),
        SaveError::Refused(_) => tr("Not saved. There is a mistake in config.toml.").into(),
    }
}

/// The page's title and what it is about, or `trouble` in its place.
fn draw_head(p: &mut Painter, page: &Page, trouble: Option<&str>, x: f32, w: f32) {
    let title = TextStyle { size: 28.0, weight: 600, color: ink(), ..TextStyle::default() };
    p.text(tr(page.title), RectF { x, y: TITLE_Y, w, h: 38.0 }, &title);
    let sub = TextStyle { size: 13.0, color: match trouble {
        Some(_) if widgets::is_light() => TROUBLE_LIGHT,
        Some(_) => TROUBLE,
        None => faint(0xA8),
    }, ..TextStyle::default() };
    p.text(trouble.unwrap_or(tr(page.subtitle)), RectF { x, y: SUBTITLE_Y, w, h: 20.0 }, &sub);
}

/// Between two settings' cards in a group.
const ROW_GAP: f32 = 4.0;

/// A row's card: its rect, a little in from the next row on each side it has one.
fn row_card(r: RectF, first: bool, last: bool) -> RectF {
    let top = if first { 0.0 } else { ROW_GAP / 2.0 };
    let bottom = if last { 0.0 } else { ROW_GAP / 2.0 };
    RectF { y: r.y + top, h: r.h - top - bottom, ..r }
}

/// A row: without a description, and with one.
const ROW_H: f32 = 50.0;
const ROW_DESC_H: f32 = 64.0;

/// A slider's track, and the room for its value to its left.
const SLIDER_W: f32 = 220.0;
const VALUE_W: f32 = 80.0;

/// Theme cards.
const SWATCH_W: f32 = 104.0;
const SWATCH_GAP: f32 = 14.0;
const SWATCH_STEP: f32 = 76.0;

/// Language chips: from the row's top to the first, their least width and
/// their height, and the step from one line of them to the next.
const LANG_TOP: f32 = 60.0;
const LANG_W: f32 = 130.0;
const LANG_H: f32 = 42.0;
const LANG_GAP: f32 = 10.0;
const LANG_STEP: f32 = LANG_H + LANG_GAP;

fn languages_in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + LANG_GAP) / (LANG_W + LANG_GAP)).max(1.0) as usize
}

/// The language row's height in a card this wide.
fn language_height(w: f32) -> f32 {
    LANG_TOP + languages().len().div_ceil(languages_in_row(w)) as f32 * LANG_STEP - LANG_GAP + 20.0
}

/// How many fit side by side in a row this wide.
fn themes_in_row(w: f32) -> usize {
    ((w - 2.0 * INSET + SWATCH_GAP) / (SWATCH_W + SWATCH_GAP)).max(1.0) as usize
}

fn draw_preview_indicator(
    p: &mut Painter,
    kind: crate::closed::ClosedIndicatorKind,
    badge: Option<&str>,
    slot: RectF,
    scale: f32,
    theme: &Theme,
) {
    let glyph = match kind {
        crate::closed::ClosedIndicatorKind::Notification => crate::panels::PanelId::Notifications.glyph(),
        crate::closed::ClosedIndicatorKind::Calendar => crate::panels::PanelId::Calendar.glyph(),
    };
    let badge_w = badge.map(|text| {
        let st = TextStyle { size: 8.5 * scale, weight: 700, align: Align::Center, ..TextStyle::default() };
        (p.text_width(text, &st).ceil() + 6.0).max(13.0 * scale)
    });
    let gap = 2.0 * scale;
    let icon_w = badge_w.map_or(slot.w, |w| (slot.w - gap - w).max(0.0));
    p.icon(glyph, RectF { w: icon_w, ..slot }, 10.0 * scale, theme.accent);
    if let (Some(text), Some(w)) = (badge, badge_w) {
        let st = TextStyle { size: 8.5 * scale, weight: 700, color: Rgba(0x10, 0x10, 0x12, 0xFF), align: Align::Center, ..TextStyle::default() };
        let r = RectF {
            x: slot.x + icon_w + gap,
            y: slot.y + (slot.h - 13.0 * scale) / 2.0,
            w,
            h: 13.0 * scale,
        };
        p.round_rect(r, r.h / 2.0, theme.accent);
        p.text(text, r, &st);
    }
}

fn row_height(r: &Row, w: f32, cfg: &Config) -> f32 {
    match r.control {
        Control::Themes => 66.0 + cfg.themes.len().div_ceil(themes_in_row(w)) as f32 * SWATCH_STEP,
        Control::AiAssistants => apps::assistants_height(cfg, w),
        Control::AiAdd => apps::add_height(cfg, w),
        Control::AiFavicons => apps::favicons_height(),
        Control::Player => apps::player_height(cfg, w),
        Control::Muted | Control::Skipped => 100.0,
        Control::DataFolder => 150.0,
        Control::Backup => if backup_words(&backup::state()).is_some() { 134.0 } else { 108.0 },
        Control::Updates => {
            let rows = button_rows(&update_buttons(&crate::update::status()).map(|(label, _)| label), w - 2.0 * INSET).last().map_or(0, |last| *last);
            112.0 + rows as f32 * BUTTON_ROW
        }
        Control::Calendars => calendars::height(feeds::feeds().len()),
        Control::Language => language_height(w),
        Control::ClosedPreview => 184.0,
        _ if r.desc.is_empty() => ROW_H,
        _ => ROW_DESC_H,
    }
}

fn preview_idle_text_size(cfg: &crate::config::IslandCfg, stage_scale: f32) -> f32 {
    crate::app::IDLE_TEXT * cfg.clock_scale() * stage_scale
}

fn preview_idle_font_size(cfg: &crate::config::IslandCfg, stage_scale: f32, fit_scale: f32) -> f32 {
    preview_idle_text_size(cfg, stage_scale) * fit_scale
}

/// The words of a choice's options, in the current language.
fn labels(options: &[(&'static str, &'static str)]) -> Vec<&'static str> {
    options.iter().map(|(_, l)| tr(l)).collect()
}

/// With Windows' transparency off there is no acrylic: paint a deep
/// background with soft colour glows so the frosted cards still read as glass.
pub fn aurora(p: &mut Painter, w: f32, h: f32) {
    p.round_rect(RectF { x: 0.0, y: 0.0, w, h }, 0.0, Rgba(0x0E, 0x0E, 0x14, 0xFF));
    let a = p.theme.accent;
    for (cx, cy, r, c) in [
        (w * 0.85, h * 0.10, h * 0.70, Rgba(a.0, a.1, a.2, 0x40)),
        (w * 0.30, h * 1.00, h * 0.80, Rgba(0x8A, 0x3F, 0xFC, 0x55)),
        (w * 0.02, h * 0.15, h * 0.45, Rgba(0xFF, 0x3D, 0x9A, 0x38)),
    ] {
        p.glow(cx, cy, r, c);
    }
}

fn draw_data(p: &mut Painter, ptr: &Pointer, r: RectF, hits: &mut Vec<(RectF, Hit)>) {
    let mono = TextStyle { size: 12.0, color: faint(0xD8), mono: true, ..TextStyle::default() };
    let dir = config::data_dir();
    p.text(&dir.to_string_lossy(), RectF { x: r.x + INSET, y: r.y + 58.0, w: r.w - 2.0 * INSET, h: 18.0 }, &mono);
    draw_buttons(p, ptr, r.x + INSET, r.y + 86.0, [(tr("Open data folder"), Hit::OpenData), (tr("Open config file"), Hit::OpenConfig)], hits);
    let ident = if crate::notifications::listener::has_package_identity() { tr("Notifications: set up") } else { tr("Notifications: not set up yet: see the Notifications tab") };
    let st = TextStyle { size: 11.5, color: faint(0x88), ..TextStyle::default() };
    p.text(ident, RectF { x: r.x + INSET, y: r.y + 124.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
}

fn draw_buttons<const N: usize>(p: &mut Painter, ptr: &Pointer, mut x: f32, y: f32, all: [(&str, Hit); N], hits: &mut Vec<(RectF, Hit)>) {
    for (label, hit) in all {
        let b = widgets::button(p, ptr, x, y, label);
        hits.push((b, hit));
        x += b.w + 10.0;
    }
}

fn backup_words(s: &backup::State) -> Option<&'static str> {
    use backup::State;
    match s {
        State::Idle | State::Choosing => None,
        State::Saved => Some(tr("Saved. Anyone who has the file can read the notes in it.")),
        State::Ready => Some(tr("This replaces your settings, notes, tasks and reminders.")),
        State::Trouble(t) => Some(tr(t)),
    }
}

fn draw_backup(p: &mut Painter, ptr: &Pointer, r: RectF, s: &backup::State, hits: &mut Vec<(RectF, Hit)>) {
    let buttons = match s {
        backup::State::Ready => [(tr("Restore and restart"), Hit::Restore), (tr("Cancel"), Hit::ForgetBackup)],
        _ => [(tr("Export"), Hit::Export), (tr("Restore"), Hit::ChooseBackup)],
    };
    draw_buttons(p, ptr, r.x + INSET, r.y + 62.0, buttons, hits);
    if let Some(words) = backup_words(s) {
        let st = TextStyle { size: 12.0, color: faint(0xD8), ..TextStyle::default() };
        p.text(words, RectF { x: r.x + INSET, y: r.y + 104.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
    }
}

/// Where things stand (if there is anything to say), and what the button is for.
fn update_words(s: &Status) -> (Option<String>, &'static str, Hit) {
    let check = |words: &str| ((!words.is_empty()).then(|| words.to_string()), tr("Check for updates"), Hit::CheckUpdate);
    match s {
        Status::Unknown if crate::store::STORE => check(tr("Updates come from the Microsoft Store")),
        Status::Unknown => check(""),
        Status::Looking => check(tr("Looking…")),
        Status::Latest => check(tr("This is the newest")),
        Status::Trouble => check(tr("GitHub couldn't be asked")),
        Status::Ready(o) => (Some(trf("{} is ready", &[&o.version])), tr("Install and restart"), Hit::InstallUpdate),
    }
}

fn draw_updates(p: &mut Painter, ptr: &Pointer, r: RectF, status: &Status, hits: &mut Vec<(RectF, Hit)>) {
    let (words, ..) = update_words(status);
    let st = TextStyle { size: 12.0, color: faint(0xD8), ..TextStyle::default() };
    let version = trf("Version {}", &[&env!("CARGO_PKG_VERSION")]);
    let line = match words {
        Some(w) => format!("{version} · {w}"),
        None => version,
    };
    p.text(&line, RectF { x: r.x + INSET, y: r.y + 40.0, w: r.w - 2.0 * INSET, h: 18.0 }, &st);
    let all = update_buttons(status);
    let rows = button_rows(&all.each_ref().map(|(label, _)| *label), r.w - 2.0 * INSET);
    let mut x = r.x + INSET;
    for (i, (label, hit)) in all.into_iter().enumerate() {
        if i > 0 && rows[i] != rows[i - 1] {
            x = r.x + INSET;
        }
        let b = widgets::button(p, ptr, x, r.y + 68.0 + rows[i] as f32 * BUTTON_ROW, label);
        hits.push((b, hit));
        x += b.w + BUTTON_GAP;
    }
}

const BUTTON_GAP: f32 = 10.0;
/// From one line of buttons to the next.
const BUTTON_ROW: f32 = 40.0;

/// The buttons under the version.
fn update_buttons(status: &Status) -> [(&'static str, Hit); 6] {
    let (_, label, hit) = update_words(status);
    [(label, hit), (tr("What's new"), Hit::WhatsNew), (tr("Project page"), Hit::Project), ("YouTube", Hit::Channel), ("Discord", Hit::Discord), (tr("Support PixelPerch"), Hit::Support)]
}

/// Which line each button goes on in a card `w` wide. The widths are
/// estimates on the large side, so none reaches past the card.
fn button_rows(labels: &[&str], w: f32) -> Vec<usize> {
    let width = |s: &str| 40.0 + s.chars().map(|c| if c as u32 >= 0x2E80 { 13.5 } else { 7.5 }).sum::<f32>();
    let (mut x, mut row) = (0.0, 0);
    labels
        .iter()
        .map(|s| {
            let b = width(s);
            if x > 0.0 && x + b > w {
                (x, row) = (0.0, row + 1);
            }
            x += b + BUTTON_GAP;
            row
        })
        .collect()
}

/// What a theme card says: the built-in ones in the current language,
/// one of the user's own as it is named.
fn theme_name(name: &str) -> String {
    let builtin = match name {
        config::WALLPAPER_THEME => k!("Wallpaper"),
        "glass" => k!("Glass"),
        "mono" => k!("Mono"),
        "black" => k!("Black"),
        "graphite" => k!("Graphite"),
        "light" => k!("Light"),
        "ocean" => k!("Ocean"),
        "forest" => k!("Forest"),
        "sunset" => k!("Sunset"),
        "rose" => k!("Rose"),
        "violet" => k!("Violet"),
        _ => return capitalise(name),
    };
    tr(builtin).to_string()
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn read_config(path: &std::path::Path) -> Option<Config> {
    let text = std::fs::read_to_string(path).ok()?;
    config::parse(&text).ok()
}

/// 临时无效的配置不能覆盖窗口里的最后一次有效设置。
fn refresh_config(cfg: &mut Config, path: &std::path::Path) -> bool {
    match read_config(path) {
        Some(next) => {
            *cfg = next;
            true
        }
        None => false,
    }
}

fn shell_open(path: &str) {
    unsafe {
        ShellExecuteW(None, w!("open"), &HSTRING::from(path), None, None, SW_SHOWNORMAL);
    }
}

/// Where each row starts below the top of the page's content, and how tall
/// it all is: the rows of a card touch, and cards stand `CARD_GAP` apart.
fn stack(heights: &[f32], cards: &[Range<usize>]) -> (Vec<f32>, f32) {
    let mut ys = vec![0.0; heights.len()];
    let mut y = 0.0;
    for (k, card) in cards.iter().enumerate() {
        if k > 0 {
            y += CARD_GAP;
        }
        for i in card.clone() {
            ys[i] = y;
            y += heights[i];
        }
    }
    (ys, y)
}

/// The place of the topmost thing under the pointer, if any.
fn under(hits: &[(RectF, Hit)], at: Option<(f32, f32)>) -> Option<RectF> {
    let (x, y) = at?;
    hits.iter().rev().map(|(r, _)| *r).find(|r| x >= r.x && x <= r.x + r.w && y >= r.y && y <= r.y + r.h)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window at its first size, less the title bar.
    const W: f32 = START_W;
    const H: f32 = START_H - 32.0;

    fn view(title: &str, ptr: Pointer) -> View {
        let pages = pages();
        let page = pages.iter().position(|p| p.title == title).expect("page");
        let mut v = View { pages, page, cfg: Config::default(), scroll: 0.0, drag: None, provider: 0, apps_said: None, unsaved: None, ptr, size: (W, H), flip: None, notes: None, releases: Vec::new(), notes_h: Cell::new(0.0), tray: Vec::new(), search: Field::default(), search_return: None, nav_scroll: 0.0, highlight: None, edit: None, preview_scene: 0 };
        v.clamp_scroll();
        v
    }

    fn drawn(name: &str, v: &View) -> Vec<(RectF, Hit)> {
        let mut hits = Vec::new();
        crate::ui::painter::shot::take(name, W as u32, H as u32, |p| v.draw(p, true, &mut hits));
        hits
    }

    #[test]
    fn support_sits_at_the_sidebar_foot_only_when_it_fits_under_the_pages() {
        let n = pages().len();
        let r = support_spot(H, n).expect("room at the first size");
        assert!(r.y >= NAV_TOP + n as f32 * NAV_STEP, "under the last page");
        assert!(r.y + r.h <= H, "inside the window");
        assert_eq!(support_spot(NAV_TOP + n as f32 * NAV_STEP, n), None, "no room, no link");
    }

    #[test]
    fn the_sidebar_scrolls_independently_to_every_page_at_minimum_height() {
        let mut v = view("General", Pointer::default());
        v.size = (MIN_W, MIN_H);
        let draw = |v: &View| {
            let mut hits = Vec::new();
            crate::ui::painter::shot::take("settings-sidebar-min", MIN_W as u32, MIN_H as u32, |p| v.draw(p, true, &mut hits));
            hits
        };
        let first = draw(&v);
        let last = pages().len() - 1;
        assert!(first.iter().any(|(_, h)| matches!(h, Hit::Search)));
        assert!(!first.iter().any(|(_, h)| matches!(h, Hit::Nav(i) if *i == last)), "last page starts below the viewport");
        v.nav_scroll = v.nav_max_scroll(MIN_H);
        v.clamp_nav(MIN_H);
        assert!(v.nav_scroll > 0.0);
        let scrolled = draw(&v);
        let (r, _) = scrolled.iter().find(|(_, h)| matches!(h, Hit::Nav(i) if *i == last)).expect("last page after scrolling");
        assert!(r.y >= NAV_TOP && r.y + r.h <= MIN_H - NAV_BOTTOM + 0.01);
        assert_eq!(v.scroll, 0.0, "the page kept its own scroll");
    }

    #[test]
    fn search_restores_the_page_and_scroll_until_a_result_is_opened() {
        crate::i18n::set(crate::i18n::Lang::En);
        let mut v = view("Appearance", Pointer::default());
        v.scroll = 123.0;
        v.search.text = "Task Manager order".into();
        v.search_changed();
        let returned = v.search_return.as_ref().expect("return point");
        assert_eq!((returned.page, returned.scroll), (1, 123.0));
        assert_eq!(v.scroll, 0.0);
        let hits = drawn("settings-search-results", &v);
        let hit = hits.iter().find_map(|(_, h)| match h {
            Hit::SearchResult(hit) => Some(*hit),
            _ => None,
        }).expect("search result");
        assert_eq!(v.pages[hit.page].title, "Tabs");
        v.search.text.clear();
        v.search_changed();
        assert_eq!((v.page, v.scroll), (1, 123.0));

        v.search.text = "Task Manager order".into();
        v.search_changed();
        v.open_search_hit(hit);
        assert_eq!(v.page, hit.page);
        assert!(v.search.text.is_empty());
        assert!(v.highlight.is_some());
        assert!(v.scroll > 0.0, "the matched row was below the first screen");
        let shown = drawn("settings-search-hit", &v);
        assert!(shown.iter().any(|(_, h)| matches!(h, Hit::Search)));
    }

    #[test]
    fn clearing_search_restores_whats_new_and_its_scroll_position() {
        let mut v = view("Data & about", Pointer::default());
        let original_page = v.page;
        v.releases = notes::releases();
        v.notes = Some(1);
        v.notes_h.set(640.0);
        v.scroll = 287.0;
        v.search.text = "music".into();
        v.search_changed();
        assert!(v.notes.is_none());
        assert!(v.releases.is_empty());
        v.search.text.clear();
        v.search_changed();
        assert_eq!(v.page, original_page);
        assert_eq!(v.notes, Some(1));
        assert_eq!(v.releases, notes::releases());
        assert_eq!(v.notes_h.get(), 640.0);
        assert_eq!(v.scroll, 287.0);
    }

    #[test]
    fn opening_a_search_result_prepares_the_destination_like_sidebar_navigation() {
        let mut v = view("Data & about", Pointer::default());
        v.releases = notes::releases();
        v.notes = Some(0);
        v.apps_said = Some("old page message");
        let page = v.pages.iter().position(|page| page.title == "AI").unwrap();
        v.search.text = "Fetch website icons".into();
        v.search_changed();
        let hit = v.search_hits().into_iter().find(|hit| hit.page == page).unwrap();
        v.open_search_hit(hit);
        assert_eq!(v.page, page);
        assert!(v.notes.is_none());
        assert!(v.releases.is_empty());
        assert!(v.apps_said.is_none());
        assert!(v.tray.is_empty());
    }

    #[test]
    fn page_only_search_opens_the_page_and_no_match_stays_on_results() {
        crate::i18n::set(crate::i18n::Lang::En);
        let mut v = view("General", Pointer::default());
        v.search.text = "APPEARANCE".into();
        v.search_changed();
        let hits = drawn("settings-search-page", &v);
        let hit = hits.iter().find_map(|(_, h)| match h {
            Hit::SearchResult(hit) => Some(*hit),
            _ => None,
        }).expect("page result");
        assert_eq!((hit.page, hit.row), (1, None));
        v.open_search_hit(hit);
        assert_eq!(v.page, 1);
        assert!(v.highlight.is_none());

        v.search.text = "no-such-setting-xyz".into();
        v.search_changed();
        let hits = drawn("settings-search-empty", &v);
        assert!(hits.iter().any(|(_, h)| matches!(h, Hit::Search)));
        assert!(!hits.iter().any(|(_, h)| matches!(h, Hit::SearchResult(_))));
    }

    #[test]
    fn top_offset_number_accepts_finite_non_negative_values_only() {
        assert_eq!(parse_top_offset("0"), Some(0.0));
        assert_eq!(parse_top_offset(" 48 "), Some(48.0));
        assert_eq!(parse_top_offset("48.5"), Some(48.5));
        assert_eq!(parse_top_offset("-1"), None);
        assert_eq!(parse_top_offset("NaN"), None);
        assert_eq!(parse_top_offset("inf"), None);
        assert_eq!(parse_top_offset(""), None);
        assert_eq!(parse_top_offset("forty"), None);
        assert_eq!(number_action("8", "8"), Ok(None), "an untouched value keeps the saved preference");
        assert_eq!(number_action("48", "8"), Ok(Some(48.0)));
        assert_eq!(number_action("-1", "8"), Err(()));
        assert_eq!(number_text(48.0), "48");
    }

    #[test]
    fn cancelling_a_number_edit_clears_its_validation_error_only() {
        let mut v = view("Appearance", Pointer::default());
        let row = v.pages[v.page].rows.iter().position(|row| matches!(row.control, Control::Slider { key: "top_offset", .. })).expect("gap row");
        v.edit = Some(EditState { kind: EditKind::TopOffset, row, field: Field::typed("abc"), original: "8".into() });
        v.unsaved = Some(tr("Enter a number of 0 or more").into());
        v.cancel_edit();
        assert!(v.edit.is_none());
        assert!(v.unsaved.is_none(), "cancelling removes the number error");

        v.unsaved = Some("Not saved. Disk is full.".into());
        v.cancel_edit();
        assert_eq!(v.unsaved.as_deref(), Some("Not saved. Disk is full."), "a save error stays");
    }

    #[test]
    fn the_gap_row_has_a_slider_editable_value_and_default_button() {
        let mut v = view("Appearance", Pointer::default());
        let row = v.pages[v.page].rows.iter().position(|row| matches!(row.control, Control::Slider { key: "top_offset", .. })).expect("gap row");
        v.open_search_hit(SearchHit { page: v.page, row: Some(row) });
        let hits = drawn("settings-top-gap", &v);
        assert!(hits.iter().any(|(_, hit)| matches!(hit, Hit::Slider(i, _) if *i == row)));
        assert!(hits.iter().any(|(_, hit)| matches!(hit, Hit::Edit(i) if *i == row)));
        assert!(hits.iter().any(|(_, hit)| matches!(hit, Hit::ResetTopOffset)));
        for (rect, hit) in &hits {
            assert!(rect.x >= 0.0 && rect.x + rect.w <= W + 0.01, "{hit:?} at {rect:?}");
        }
        v.edit = Some(EditState { kind: EditKind::TopOffset, row, field: Field::typed("48"), original: "8".into() });
        let hits = drawn("settings-top-gap-edit", &v);
        assert!(hits.iter().any(|(_, hit)| matches!(hit, Hit::Edit(i) if *i == row)));
    }

    #[test]
    fn the_tabs_page_offers_an_editable_ai_tab_name() {
        let mut v = view("Tabs", Pointer::default());
        let row = v.pages[v.page].rows.iter().position(|row| matches!(row.control, Control::TabName)).expect("AI tab name row");
        v.open_search_hit(SearchHit { page: v.page, row: Some(row) });
        let hits = drawn("settings-tab-name", &v);
        assert!(hits.iter().any(|(_, hit)| matches!(hit, Hit::Edit(i) if *i == row)));
        assert!(v.begin_edit(row, HWND::default()));
        assert!(v.editing_tab_name());
        v.edit.as_mut().expect("editing").field.text = "课程".into();
        let hits = drawn("settings-tab-name-edit", &v);
        assert!(hits.iter().any(|(_, hit)| matches!(hit, Hit::Edit(i) if *i == row)));
        v.cancel_edit();
        assert!(!v.editing_tab_name());
        v.cfg.ai.tab_name = "课程".into();
        drawn("settings-tab-name-custom", &v);
    }

    #[test]
    fn cancelling_a_tab_name_composition_after_select_all_restores_the_name() {
        let mut field = Field::with_room(crate::config::TAB_NAME_MAX);
        field.text = "课程".into();
        field.on_char('\u{1}', HWND::default());
        assert!(field.all_selected());
        let mut ime = ImeState::default();
        ime.begin(&field);
        ime.compose(&mut field, "ke");
        assert_eq!(field.text, "ke");
        ime.compose(&mut field, "");
        ime.active = false;
        assert_eq!(field.text, "课程");
        assert!(field.all_selected());

        ime.begin(&field);
        ime.compose(&mut field, "课");
        ime.active = false;
        assert_eq!(field.text, "课");
        assert!(!field.all_selected());
    }

    #[test]
    fn an_invalid_config_during_a_color_refresh_keeps_the_last_good_settings() {
        let path = std::env::temp_dir().join(format!("pixelperch-settings-q25-{}.toml", std::process::id()));
        std::fs::write(&path, "[general]\nwindow_theme = \"light\"\n[island]\nexpanded_h = 320\n").unwrap();
        let mut cfg = Config::default();
        assert!(refresh_config(&mut cfg, &path));
        assert_eq!((cfg.window_light(), cfg.island.expanded_h), (true, 320.0));

        std::fs::write(&path, "[general]\nwindow_theme = ").unwrap();
        assert!(!refresh_config(&mut cfg, &path));
        assert_eq!((cfg.window_light(), cfg.island.expanded_h), (true, 320.0));
        assert!(!refresh_config(&mut cfg, &path.with_extension("missing")));
        assert_eq!((cfg.window_light(), cfg.island.expanded_h), (true, 320.0));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn external_window_theme_reload_keeps_search_edit_and_scroll() {
        let path = std::env::temp_dir().join(format!("pixelperch-settings-q29-{}.toml", std::process::id()));
        std::fs::write(&path, "[general]\nwindow_theme = \"light\"\n").unwrap();
        let mut v = view("Appearance", Pointer::default());
        let page = v.page;
        v.search.text = "keep".into();
        v.scroll = 37.0;
        v.edit = Some(EditState { kind: EditKind::TabName, row: 0, field: Field::typed("草稿"), original: "旧名".into() });
        let started = Instant::now();
        v.highlight = Some((page, 0, started));
        assert!(v.reload_config(&path));
        assert_eq!(v.cfg.general.window_theme, Some(crate::config::WindowTheme::Light));
        assert!(v.cfg.window_light());
        assert_eq!(v.search.text, "keep");
        assert_eq!(v.edit.as_ref().unwrap().field.text, "草稿");
        assert_eq!(v.scroll, 37.0);
        assert_eq!(v.page, page);
        assert_eq!(v.highlight.map(|(p, row, _)| (p, row)), Some((page, 0)));
        assert!(v.highlight.is_some_and(|(_, _, at)| at == started));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn the_collapsed_preview_offers_four_scenes() {
        let mut v = view("Appearance", Pointer::default());
        let row = v.pages[v.page].rows.iter().position(|r| matches!(r.control, Control::ClosedPreview)).expect("preview row");
        v.open_search_hit(SearchHit { page: v.page, row: Some(row) });
        let hits = drawn("settings-collapsed-preview", &v);
        let scenes: Vec<usize> = hits.iter().filter_map(|(_, hit)| match hit {
            Hit::ClosedScene(i) => Some(*i),
            _ => None,
        }).collect();
        assert_eq!(scenes, [0, 1, 2, 3]);
        for scene in 0..4 {
            v.preview_scene = scene;
            let hits = drawn(&format!("settings-collapsed-preview-{scene}"), &v);
            assert!(hits.iter().any(|(_, hit)| matches!(hit, Hit::ClosedScene(i) if *i == scene)));
        }
    }

    fn preview_pixels(v: &mut View, scene: usize) -> Vec<u8> {
        let previous = v.preview_scene;
        v.preview_scene = scene;
        let dev = crate::ui::painter::shot::device();
        let pixels = crate::ui::painter::shot::drawn(&dev, (W as u32, 184), 1.0, (0, 0), Rgba(0, 0, 0, 0), |p| {
            let mut hits = Vec::new();
            v.draw_closed_preview(p, RectF { x: 0.0, y: 0.0, w: W, h: 184.0 }, &mut hits);
        });
        v.preview_scene = previous;
        pixels
    }

    #[test]
    fn preview_uses_the_configured_clock_size_without_the_old_cap() {
        let mut cfg = crate::config::IslandCfg::default();
        let normal = preview_idle_text_size(&cfg, 1.0);
        cfg.clock_size = 150.0;
        let large = preview_idle_text_size(&cfg, 1.0);
        assert!(large > normal);
        assert!((large / normal - 1.5).abs() < 0.01);
    }

    #[test]
    fn preview_draws_the_clock_with_the_configured_clock_size() {
        let mut v = view("Appearance", Pointer::default());
        v.cfg.island.clock_size = 150.0;
        v.cfg.island.clock_date = crate::config::ClockDate::None;
        v.cfg.island.idle = crate::config::Idle::Clock;
        let _ = preview_pixels(&mut v, 0);
        let actual = crate::ui::painter::shot::PREVIEW_FONT_SIZE.with(|size| size.get());
        let (w, h) = island_size_dip(&v.cfg.island, SizeClass::Idle);
        let k = ((W - 2.0 * INSET - 24.0) / w).min((78.0 - 16.0) / h).min(1.0);
        let expected = preview_idle_font_size(&v.cfg.island, k, 1.0);
        assert!((actual - expected).abs() < 0.01, "drawn {actual}, expected {expected}");
    }

    #[test]
    fn preview_lyrics_require_both_lyrics_and_closed_lyrics_switches() {
        let mut v = view("Appearance", Pointer::default());
        v.cfg.music.closed_lyrics = true;
        v.cfg.music.lyrics = false;
        let unavailable = preview_pixels(&mut v, 3);
        v.cfg.music.closed_lyrics = false;
        let off = preview_pixels(&mut v, 3);
        assert_eq!(unavailable, off, "closed lyrics do nothing while synced lyrics are off");
        v.cfg.music.closed_lyrics = true;
        v.cfg.music.lyrics = true;
        let on = preview_pixels(&mut v, 3);
        assert_ne!(on, off, "enabling lyrics changes the playing preview");
    }

    #[test]
    fn preview_shows_the_selected_codex_component_in_the_idle_scene() {
        let mut v = view("Appearance", Pointer::default());
        v.cfg.components.collapsed = crate::config::CollapsedComponent::None;
        let clock = preview_pixels(&mut v, 0);
        v.cfg.components.collapsed = crate::config::CollapsedComponent::CodexQuota;
        let ring = preview_pixels(&mut v, 0);
        assert_ne!(clock, ring);
    }

    #[test]
    fn preview_codex_component_replaces_notifications_and_timer_but_not_playing() {
        let mut v = view("Appearance", Pointer::default());
        v.cfg.components.collapsed = crate::config::CollapsedComponent::None;
        let without: Vec<Vec<u8>> = (0..4).map(|scene| preview_pixels(&mut v, scene)).collect();
        v.cfg.components.collapsed = crate::config::CollapsedComponent::CodexQuota;
        for scene in 0..3 {
            assert_ne!(preview_pixels(&mut v, scene), without[scene], "the component replaces scene {scene}");
        }
        assert_eq!(preview_pixels(&mut v, 3), without[3], "playing keeps the music layout");
    }

    #[test]
    fn playing_preview_draws_unread_and_calendar_indicators() {
        let mut v = view("Appearance", Pointer::default());
        v.cfg.notifications.enabled = true;
        v.cfg.island.unread_display = crate::config::UnreadDisplay::IconCount;
        let count = preview_pixels(&mut v, 3);
        v.cfg.island.unread_display = crate::config::UnreadDisplay::Icon;
        let icon = preview_pixels(&mut v, 3);
        assert_ne!(count, icon, "the count badge is drawn in the playing preview");
        v.cfg.island.unread_display = crate::config::UnreadDisplay::Off;
        let no_notification = preview_pixels(&mut v, 3);
        assert_ne!(icon, no_notification, "the unread icon is drawn beside the playing title");
        v.cfg.notifications.enabled = false;
        assert_eq!(preview_pixels(&mut v, 3), no_notification, "disabled notifications leave only the calendar hint");
    }

    /// Run with NP_SHOTS set to look at the four scenes in English, Chinese and Hebrew.
    #[test]
    #[ignore = "pictures to look at"]
    fn picture_collapsed_preview_languages() {
        use crate::i18n::{Lang, set};
        for (lang, code) in [(Lang::En, "en"), (Lang::ZhCn, "zh"), (Lang::He, "he")] {
            set(lang);
            let mut v = view("Appearance", Pointer::default());
            let row = v.pages[v.page].rows.iter().position(|r| matches!(r.control, Control::ClosedPreview)).expect("preview row");
            v.open_search_hit(SearchHit { page: v.page, row: Some(row) });
            for scene in 0..4 {
                v.preview_scene = scene;
                drawn(&format!("settings-collapsed-{code}-{scene}"), &v);
            }
        }
        set(Lang::En);
    }

    #[test]
    fn the_collapsed_group_offers_a_reset_button() {
        let mut v = view("Appearance", Pointer::default());
        let row = v.pages[v.page].rows.iter().position(|r| matches!(r.control, Control::ResetClosed)).expect("reset row");
        v.open_search_hit(SearchHit { page: v.page, row: Some(row) });
        let hits = drawn("settings-collapsed-reset", &v);
        let (rect, _) = hits.iter().find(|(_, hit)| matches!(hit, Hit::ResetClosed)).expect("reset button");
        assert!(rect.x >= 0.0 && rect.x + rect.w <= W);
    }

    #[test]
    fn solid_closed_background_disables_opacity_slider_and_keeps_its_value() {
        let mut v = view("Appearance", Pointer::default());
        let row = v.pages[v.page].rows.iter().position(|r| matches!(r.control, Control::Slider { key: "closed_opacity", .. })).expect("closed opacity row");
        v.cfg.island.closed_opacity = Some(60.0);
        v.cfg.island.solid = true;
        v.open_search_hit(SearchHit { page: v.page, row: Some(row) });
        let hits = drawn("settings-closed-opacity-solid", &v);
        assert!(!hits.iter().any(|(_, hit)| matches!(hit, Hit::Slider(i, _) if *i == row)));
        assert_eq!(v.cfg.island.closed_opacity, Some(60.0));
        v.cfg.island.solid = false;
        let hits = drawn("settings-closed-opacity-enabled", &v);
        assert!(hits.iter().any(|(_, hit)| matches!(hit, Hit::Slider(i, _) if *i == row)));
    }

    #[test]
    fn every_page_draws_inside_the_window() {
        for page in pages() {
            let hits = drawn("settings-any", &view(page.title, Pointer::default()));
            assert!(hits.iter().any(|(_, h)| !matches!(h, Hit::Nav(_))), "{}", page.title);
            for (r, h) in &hits {
                assert!(r.x >= 0.0 && r.x + r.w <= W && r.y + r.h > 0.0, "{}: {h:?} at {r:?}", page.title);
            }
        }
    }

    #[test]
    fn the_icons_by_the_clock_are_ticked_where_they_stay_on_the_dock() {
        use super::super::tray::tests::app;
        let mut v = view("Taskbar", Pointer::default());
        let tray = |v: &View| {
            let rows = &v.pages[v.page].rows;
            let i = rows.iter().position(|r| matches!(r.control, Control::TrayIcons)).expect("its row");
            let mut hits = Vec::new();
            let h = v.row_height(&rows[i]);
            crate::ui::painter::shot::take("settings-tray", 720, h as u32, |p| v.draw_row(p, RectF { x: 0.0, y: 0.0, w: v.content_w(), h }, i, &rows[i], &mut hits));
            (h, hits)
        };
        let (empty, hits) = tray(&v);
        assert!(hits.is_empty());
        v.tray = vec![
            app("chat.exe|1", "Chat", None, true),
            app("cloud.exe|1", "Cloud Drive with quite a long name", Some("Up to date"), true),
            app("hw.exe|1", "Sensors", Some("CPU 41 °C"), false),
            app("hw.exe|2", "Sensors", Some("GPU 50 °C"), false),
            app("vpn.exe|1", "VPN", None, false),
        ];
        v.cfg.taskbar.tray_hidden = vec!["chat.exe|1".into()];
        v.cfg.taskbar.tray_shown = vec!["vpn.exe|1".into()];
        let (full, hits) = tray(&v);
        assert!(full > empty && hits.len() == 5);
        for (r, _) in &hits {
            assert!(r.x >= 0.0 && r.x + r.w <= v.content_w() && r.y + r.h <= full, "{r:?}");
        }
        // A press on Chat brings it back, and nothing is kept for it any more.
        let Hit::Tray(h) = &hits[0].1 else { panic!("{:?}", hits[0].1) };
        assert_eq!(h.lists(&v.cfg.taskbar), (vec!["vpn.exe|1".to_string()], vec![]));
    }

    #[test]
    fn tray_load_keeps_the_search_target_visible() {
        use super::super::tray::tests::app;
        let mut v = view("Data & about", Pointer::default());
        v.size = (780.0, 520.0);
        v.cfg.taskbar.enabled = true;
        v.search.text = "Unread badges".into();
        v.search_changed();
        let hit = v
            .search_hits()
            .into_iter()
            .find(|hit| hit.row.is_some() && v.pages[hit.page].title == "Taskbar")
            .expect("Taskbar search result");
        let row = hit.row.unwrap();
        v.open_search_hit(hit);
        v.tray = (1..=5).map(|i| app(&format!("test{i}.exe|1"), "Fake", None, true)).collect();
        v.reveal_highlight();
        let heights = v.row_heights();
        let (ys, _) = stack(&heights, &cards(&v.pages[v.page].rows));
        let top = TOP + View::preview_room(&v.pages[v.page]) + ys[row] - v.scroll;
        assert!(top >= TOP && top + heights[row] <= v.size.1 + 0.01, "target at {top}..{}", top + heights[row]);
    }

    #[test]
    fn whats_new_shows_one_version_at_a_time_and_goes_back() {
        let mut v = view("Data & about", Pointer::default());
        let hits = drawn("settings-data", &v);
        assert!(hits.iter().any(|(_, h)| matches!(h, Hit::WhatsNew)), "the button is in Updates");
        v.releases = notes::releases();
        v.notes = Some(0);
        let hits = drawn("settings-whats-new", &v);
        assert!(hits.iter().any(|(_, h)| matches!(h, Hit::NotesBack)));
        let chips = hits.iter().filter(|(_, h)| matches!(h, Hit::Notes(_))).count();
        assert_eq!(chips, v.releases.len(), "a chip for every version");
        for (r, h) in &hits {
            assert!(r.x >= 0.0 && r.x + r.w <= W, "{h:?} at {r:?}");
        }
        assert!(v.notes_h.get() > H, "the newest notes are longer than the window: {}", v.notes_h.get());
        // Scrolled to the end, and no further.
        v.scroll = 1.0e6;
        v.clamp_scroll();
        assert!((v.scroll - (v.notes_h.get() - (H - TOP) + BOTTOM_ROOM)).abs() < 0.5, "{}", v.scroll);
        drawn("settings-whats-new-end", &v);
        v.notes = Some(v.releases.len() - 1);
        v.scroll = 0.0;
        drawn("settings-whats-new-oldest", &v);
        v.close_notes();
        assert!(v.notes.is_none() && v.releases.is_empty());
    }

    #[test]
    fn a_change_that_was_not_saved_says_why() {
        assert!(why_unsaved(&SaveError::Disk("denied".into())).contains("folder"));
        assert!(why_unsaved(&SaveError::Refused("bad".into())).contains("config.toml"));
        let mut v = view("General", Pointer::default());
        v.unsaved = Some("Not saved. PixelPerch can't write to its folder: C:\\Program Files\\PixelPerch\\data".into());
        crate::ui::painter::shot::take("settings-unsaved", 900, 300, |p| v.draw(p, true, &mut Vec::new()));
    }

    #[test]
    fn a_successful_assistant_change_clears_an_old_failure_message() {
        let mut v = view("AI", Pointer::default());
        v.apps_said = Some("Keep at least one assistant visible");
        assert_eq!(apps_message(&mut v, Some(vec!["hidden"]), "The AI tab is full."), Some(vec!["hidden"]));
        assert!(v.apps_said.is_none(), "a successful hide or delete clears the old message");
        assert_eq!(apps_message(&mut v, None::<Vec<String>>, "Keep at least one assistant visible"), None);
        assert_eq!(v.apps_said, Some("Keep at least one assistant visible"));
    }

    #[test]
    fn a_flipped_switch_slides_from_its_old_side() {
        let mut v = view("General", Pointer::default());
        v.flip = Some(("general", "start_with_windows", true, Instant::now()));
        assert!(v.slid("general", "start_with_windows", true) < 0.2, "just flipped: still near off");
        assert_eq!(v.slid("general", "other", true), 1.0, "other switches stay put");
        assert_eq!(v.slid("general", "start_with_windows", false), 0.0, "the change did not take: no slide");
        v.flip = Some(("general", "start_with_windows", false, Instant::now() - Duration::from_secs(1)));
        assert_eq!(v.slid("general", "start_with_windows", false), 0.0, "settled off");
    }

    #[test]
    fn a_switch_flips_from_anywhere_on_its_row() {
        let hits = drawn("settings-general", &view("General", Pointer::default()));
        let (r, _) = hits.iter().find(|(_, h)| matches!(h, Hit::Toggle("general", "start_with_windows", _))).expect("switch row");
        assert!(r.w > W - SIDEBAR_W - 2.0 * PAD - 1.0 && r.h >= ROW_H, "{r:?}");
    }

    /// Run with NP_SHOTS set to look at them.
    /// Long and non-Latin text in the Settings window. Run alone with NP_SHOTS
    /// set: it changes the app's language while it draws.
    #[test]
    #[ignore]
    fn picture_settings_languages() {
        use crate::i18n::{Lang, set};
        for (lang, name) in [(Lang::Ja, "ja"), (Lang::Hi, "hi"), (Lang::De, "de"), (Lang::Ru, "ru"), (Lang::ZhCn, "zh"), (Lang::Ko, "ko"), (Lang::Es, "es"), (Lang::He, "he")] {
            set(lang);
            drawn(&format!("settings-taskbar-{name}"), &view("Taskbar", Pointer::default()));
        }
        set(Lang::En);
    }

    /// Run alone with NP_SHOTS set: it changes the app's language.
    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_hebrew() {
        use crate::i18n::{Lang, set};
        set(Lang::He);
        for (theme, light) in [("dark", false), ("light", true)] {
            widgets::set_light(light);
            for (title, name) in [("Appearance", "appearance"), ("General", "general")] {
                let mut v = view(title, Pointer::default());
                if light {
                    v.cfg = config::parse("theme = \"light\"").expect("config");
                }
                let mut hits = Vec::new();
                let accent = widgets::window_accent(v.cfg.active_theme().accent);
                crate::ui::painter::shot::take(&format!("settings-he-{theme}-{name}"), W as u32, H as u32, |p| {
                    let t = Theme { text: ink(), subtext: faint(0x9E), accent, ..Theme::default() };
                    let t: &'static Theme = Box::leak(Box::new(t));
                    p.theme = t;
                    v.draw(p, true, &mut hits);
                });
            }
        }
        widgets::set_light(false);
        set(Lang::En);
    }

    /// Run alone with NP_SHOTS set: it changes the app's language.
    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_search() {
        use crate::i18n::{Lang, set};
        for (lang, name) in [(Lang::En, "en"), (Lang::ZhCn, "zh"), (Lang::He, "he")] {
            set(lang);
            let mut v = view("General", Pointer::default());
            v.search.text = "Bluetooth".into();
            v.search_changed();
            drawn(&format!("settings-search-{name}"), &v);
        }
        set(Lang::En);
    }

    /// Run alone with NP_SHOTS set: it changes the app's language.
    #[test]
    #[ignore = "pictures to look at"]
    fn picture_whats_new_light_and_hebrew() {
        use crate::i18n::{Lang, set};
        for (lang, name) in [(Lang::En, "en"), (Lang::He, "he")] {
            set(lang);
            for (theme, light) in [("dark", false), ("light", true)] {
                widgets::set_light(light);
                let mut v = view("Data & about", Pointer::default());
                if light {
                    v.cfg = config::parse("theme = \"light\"").expect("config");
                }
                v.releases = notes::releases();
                v.notes = Some(0);
                let mut hits = Vec::new();
                let accent = widgets::window_accent(v.cfg.active_theme().accent);
                crate::ui::painter::shot::take(&format!("whats-new-{name}-{theme}"), W as u32, H as u32, |p| {
                    let t = Theme { text: ink(), subtext: faint(0x9E), accent, ..Theme::default() };
                    let t: &'static Theme = Box::leak(Box::new(t));
                    p.theme = t;
                    v.draw(p, true, &mut hits);
                });
            }
        }
        widgets::set_light(false);
        set(Lang::En);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_about() {
        drawn("settings-about", &view("Data & about", Pointer::default()));
        backup::pretend_chosen(&std::env::temp_dir().join("no-such-folder"));
        crate::i18n::set(crate::i18n::Lang::De);
        let mut narrow = view("Data & about", Pointer::default());
        narrow.size = (MIN_W, MIN_H - 32.0);
        crate::ui::painter::shot::take("settings-backup-narrow", MIN_W as u32, (MIN_H - 32.0) as u32, |p| narrow.draw(p, true, &mut Vec::new()));
        crate::i18n::set(crate::i18n::Lang::En);
        backup::forget();
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings_ai() {
        let mut v = view("AI", Pointer::default());
        v.cfg.ai.hidden = vec!["poe".into(), "kimi".into()];
        v.cfg.ai.apps = vec![
            config::AiApp { name: "Claude".into(), target: r"shell:AppsFolder\Claude_pzs8sxrjxfjjc!Claude".into() },
            config::AiApp { name: "Phind".into(), target: "https://www.phind.com/".into() },
        ];
        v.apps_said = Some("The clipboard has no link or program path.");
        drawn("settings-ai", &v);
        v.scroll = f32::MAX;
        v.clamp_scroll();
        drawn("settings-ai-end", &v);
        let mut m = view("Music", Pointer::default());
        m.cfg.music.player = "Spotify.exe".into();
        drawn("settings-music", &m);
    }

    #[test]
    #[ignore = "pictures to look at"]
    fn picture_settings() {
        let at = |x: f32, y: f32| Pointer { at: Some((x, y)), down: false };
        drawn("settings-general", &view("General", at(600.0, 140.0)));
        let mut language = view("General", at(560.0, 560.0));
        language.scroll = f32::MAX;
        language.clamp_scroll();
        drawn("settings-language", &language);
        drawn("settings-appearance", &view("Appearance", at(120.0, 98.0)));
        drawn("settings-taskbar", &view("Taskbar", Pointer { at: Some((697.0, 282.0)), down: true }));
        drawn("settings-tabs", &view("Tabs", at(780.0, 190.0)));
        drawn("settings-data", &view("Data & about", at(330.0, 205.0)));
        drawn("settings-calendar", &view("Calendar", Pointer::default()));
        let mut narrow = view("Taskbar", at(330.0, 210.0));
        narrow.size = (MIN_W, MIN_H - 32.0);
        let mut hits = Vec::new();
        crate::ui::painter::shot::take("settings-narrow", MIN_W as u32, (MIN_H - 32.0) as u32, |p| narrow.draw(p, true, &mut hits));
    }

    #[test]
    fn buttons_that_dont_fit_go_on_the_next_line() {
        let labels = ["Check for updates", "Project page", "YouTube", "Support PixelPerch"];
        assert_eq!(button_rows(&labels, 900.0), [0, 0, 0, 0]);
        assert_eq!(button_rows(&labels, 460.0), [0, 0, 0, 1]);
        assert_eq!(button_rows(&labels, 10.0), [0, 1, 2, 3], "one a line at worst, never an empty line");
    }

    #[test]
    fn rows_of_a_card_touch_and_cards_stand_apart() {
        let (ys, total) = stack(&[50.0, 64.0, 50.0, 120.0], &[0..2, 2..3, 3..4]);
        assert_eq!(ys, [0.0, 50.0, 114.0 + CARD_GAP, 164.0 + 2.0 * CARD_GAP]);
        assert_eq!(total, 284.0 + 2.0 * CARD_GAP);
        assert_eq!(stack(&[], &[]), (vec![], 0.0));
    }

    #[test]
    fn the_pointer_is_over_the_topmost_thing() {
        let a = RectF { x: 0.0, y: 0.0, w: 100.0, h: 40.0 };
        let b = RectF { x: 60.0, y: 10.0, w: 20.0, h: 20.0 };
        let hits = [(a, Hit::Nav(0)), (b, Hit::OpenData)];
        assert_eq!(under(&hits, Some((70.0, 20.0))), Some(b));
        assert_eq!(under(&hits, Some((10.0, 20.0))), Some(a));
        assert_eq!(under(&hits, Some((10.0, 50.0))), None);
        assert_eq!(under(&hits, None), None);
    }
}
