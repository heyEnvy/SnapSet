//! The picker window: draws `model::Model` and carries out what its keys ask for.
//! Everything works from the keyboard; the mouse reaches the same things.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::binds::{self, Bind, SetError, Target};
use crate::icons;
use crate::layouts::{self, Layout};
use crate::model::{Cmd, Ctx, Key, Mods, Mode, Model, SETTING_ROWS};
use crate::place::{self, Monitor};
use crate::setups::{self, Setup};
use crate::util::{self, APP};
use crate::wins::{self, Win};
use crate::{settings, startup, tray};

const CLASS: PCWSTR = w!("SnapSetPicker");
const WM_MOUSELEAVE: u32 = 0x02A3;
/// posted after the window is up, so it shows before the window list is read
const WM_LOAD: u32 = WM_APP + 10;

const FACE: PCWSTR = w!("Poppins");
const FACE_BOLD: PCWSTR = w!("Poppins SemiBold");
// subset to Latin plus the arrows and marks we draw; loaded for this process only
const FONT_FILES: [&[u8]; 2] = [
    include_bytes!("../assets/fonts/Poppins-Regular.ttf"),
    include_bytes!("../assets/fonts/Poppins-SemiBold.ttf"),
];

fn load_fonts() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for f in FONT_FILES {
            let mut n = 0u32;
            unsafe { AddFontMemResourceEx(f.as_ptr() as *const _, f.len() as u32, None, &mut n) };
        }
    });
}

// client size in 96-DPI pixels
const W: i32 = 520;
const H: i32 = 354;
const PAD: i32 = 20;
const HEAD_Y: i32 = 12;
const STRIP_Y: i32 = 54;
const STRIP_N: usize = 12;
const BODY_Y: i32 = 94;
const BODY_H: i32 = 196;
const SETUP_Y: i32 = 298;
const FOOT_Y: i32 = 330;
const ROW_H: i32 = 28;
const LIST_ROWS: usize = 6;
const SETTING_Y: i32 = 64;
const SETTING_H: i32 = 60;

const BG: u32 = rgb(0x15, 0x15, 0x17);
/// How see-through the background is, 0 to 255 (255 is solid). Things that differ from
/// the background, like panels and text, get more solid the more they differ.
const BG_ALPHA: u32 = 205;
const SLOT: u32 = rgb(0x1c, 0x1c, 0x1f);
const HOVER: u32 = rgb(0x2c, 0x2c, 0x31);
/// The accent Desktop+ is using, read once from the line it keeps for companion apps.
fn accent() -> u32 {
    static ACCENT: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *ACCENT.get_or_init(|| {
        let path = std::env::var_os("APPDATA").map(|d| std::path::Path::new(&d).join("DesktopPlus").join("accent.txt"));
        let text = path.and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let hex = text.trim().trim_start_matches('#');
        match u32::from_str_radix(hex, 16) {
            Ok(v) if hex.len() == 6 => rgb(v >> 16 & 0xff, v >> 8 & 0xff, v & 0xff),
            _ => rgb(0x5c, 0xb8, 0xff),
        }
    })
}
const TEXT: u32 = rgb(0xf2, 0xf2, 0xf4);
const DIM: u32 = rgb(0xa3, 0xa3, 0xab);
const WARN: u32 = rgb(0xff, 0xb4, 0x6b);

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Nothing,
    Close,
    Settings,
    Monitor,
    SaveSetup,
    SaveLayout,
    Layout(usize),
    Slot(usize),
    /// row of the filtered window list
    Row(usize),
    Setup(usize),
    Setting(usize),
}

struct State {
    hwnd: HWND,
    tray: HWND,
    dpi: u32,
    mons: Vec<Monitor>,
    mon: usize,
    layouts: Vec<Layout>,
    list: Vec<Win>,
    /// window in each slot of the shown layout
    filled: Vec<Option<HWND>>,
    setups: Vec<Setup>,
    /// keys of setups and layouts
    binds: Vec<Bind>,
    /// what the key being captured is for; `None` is the shortcut that opens the picker
    capture_for: Option<Target>,
    model: Model,
    hover: Hit,
    status: (String, bool),
    icons: icons::Cache,
    font: HFONT,
    /// the title
    bold: HFONT,
    /// labels
    mid: HFONT,
    small: HFONT,
    /// true while a menu, a message box or a move is running, so losing focus doesn't close us
    busy: bool,
    start: startup::State,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// layout id last used on each monitor, by device name; lives as long as the tray
    static CHOSEN: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    /// the key that just opened the filter or name box is about to deliver its character
    static SKIP_CHAR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CLOSED_AT: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.borrow_mut().as_mut().map(f))
}

pub fn toggle(tray: HWND) {
    match with(|s| s.hwnd) {
        Some(h) => unsafe {
            let _ = DestroyWindow(h);
        },
        None => {
            // clicking the tray icon while we're open closes us on deactivate first;
            // don't reopen right away in that case
            let recent = CLOSED_AT.with(|c| c.get()).is_some_and(|t| t.elapsed().as_millis() < 300);
            if !recent {
                open(tray);
            }
        }
    }
}

/// Opens the picker on its settings page.
pub fn open_settings(tray: HWND) {
    if with(|s| s.hwnd).is_none() {
        open(tray);
    }
    show_settings(None);
}

fn show_settings(warning: Option<String>) {
    with(|s| {
        s.model.mode = Mode::Settings;
        s.model.text.clear();
        s.model.sel = 0;
        s.start = startup::state();
        s.hover = Hit::Nothing;
        match warning {
            Some(w) => set_status(s, w, true),
            None => set_status(s, "", false),
        }
    });
}

/// The layout a monitor starts on: the one chosen before, otherwise whichever
/// layout the windows on it already match best.
fn start_layout(layouts: &[Layout], m: &Monitor, list: &[Win]) -> usize {
    let chosen = CHOSEN.with(|c| c.borrow().get(&m.device).cloned());
    chosen.and_then(|id| layouts::find(layouts, &id)).or_else(|| best_layout(layouts, m, list)).unwrap_or(0)
}

fn best_layout(layouts: &[Layout], m: &Monitor, list: &[Win]) -> Option<usize> {
    let mut best = (0, 0);
    // a maximized window fills "Full screen" without anyone putting it there,
    // so that layout only counts when picked by hand
    for (li, l) in layouts.iter().enumerate().filter(|(_, l)| l.id != "full") {
        let n = setups::occupants(m, l, list).iter().flatten().count();
        if n > best.1 {
            best = (li, n);
        }
    }
    (best.1 > 0).then_some(best.0)
}

/// The layout shown on each monitor, for saving a setup.
fn chosen_map(layouts: &[Layout], mons: &[Monitor], list: &[Win]) -> HashMap<String, usize> {
    mons.iter().map(|m| (m.device.clone(), start_layout(layouts, m, list))).collect()
}

fn open(tray: HWND) {
    let mons = place::monitors();
    if mons.is_empty() {
        return;
    }
    let here = place::monitor_at_cursor();
    let mon = here.as_ref().and_then(|h| mons.iter().position(|m| m.device == h.device)).unwrap_or(0);
    let m = &mons[mon];
    let dpi = m.dpi.max(96);
    let px = |v: i32| v * dpi as i32 / 96;
    let (w, h) = (px(W), px(H));
    let x = (m.work.left + m.work.right - w) / 2;
    let y = (m.work.top + m.work.bottom - h) / 2;
    unsafe {
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSW {
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: icons::app_icon(32),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            CLASS,
            &HSTRING::from(APP),
            WS_POPUP,
            x,
            y,
            w,
            h,
            HWND::default(),
            HMENU::default(),
            hinst,
            None,
        ) else {
            return;
        };
        load_fonts();
        let round = 2u32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as *const _, 4);
        let font =
            |size: i32, weight: i32| {
                // the SemiBold file is its own family to GDI
                CreateFontW(-px(size), 0, 0, 0, 400, 0, 0, 0, 1, 0, 0, 4, 0, if weight >= 600 { FACE_BOLD } else { FACE })
            };
        let layouts = layouts::all();
        let state = State {
            hwnd,
            tray,
            dpi,
            mons,
            mon,
            layouts,
            list: Vec::new(),
            filled: Vec::new(),
            setups: setups::load(),
            binds: binds::load(),
            capture_for: None,
            model: Model::new(0),
            hover: Hit::Nothing,
            status: (String::new(), false),
            icons: icons::Cache::default(),
            font: font(13, 700),
            bold: font(16, 700),
            mid: font(12, 700),
            small: font(11, 400),
            busy: false,
            start: startup::State { startup: false, admin: false },
        };
        STATE.with(|s| *s.borrow_mut() = Some(state));
        let _ = ShowWindow(hwnd, SW_SHOW);
        render(hwnd);
        force_foreground(hwnd);
        let _ = PostMessageW(hwnd, WM_LOAD, WPARAM(0), LPARAM(0));
    }
}

/// Takes keyboard focus even when the app in front is busy or elevated: Windows hands
/// foreground rights to a thread that shares input with the current foreground thread.
fn force_foreground(hwnd: HWND) {
    unsafe {
        let fg = GetForegroundWindow();
        let (me, them) = (GetCurrentThreadId(), if fg.is_invalid() { 0 } else { GetWindowThreadProcessId(fg, None) });
        let attached = them != 0 && them != me && AttachThreadInput(me, them, true).as_bool();
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);
        if attached {
            let _ = AttachThreadInput(me, them, false);
        }
    }
}

/// Reads the window list and works out what sits in each slot.
fn load() {
    with(|s| {
        s.list = wins::list();
        let m = s.mons[s.mon].clone();
        s.model.show_layout(start_layout(&s.layouts, &m, &s.list));
        update_filled(s);
    });
}

fn update_filled(s: &mut State) {
    let m = &s.mons[s.mon];
    s.filled = setups::occupants(m, &s.layouts[s.model.layout], &s.list).iter().map(|w| w.map(|w| w.hwnd)).collect();
    unsafe {
        let _ = InvalidateRect(s.hwnd, None, false);
    }
}

/// Keeps the layout the user chose for this screen, so another one fitting the windows
/// equally well doesn't take over next time. Only for choices, never for our own guess.
fn remember(s: &State) {
    let (dev, id) = (s.mons[s.mon].device.clone(), s.layouts[s.model.layout].id.clone());
    CHOSEN.with(|c| c.borrow_mut().insert(dev, id));
}

/// Asks before anything a single key press could destroy.
fn confirm(text: &str) -> bool {
    let Some(hwnd) = with(|s| {
        s.busy = true;
        s.hwnd
    }) else {
        return false;
    };
    let yes = util::msg(Some(hwnd), text, MB_YESNO | MB_ICONQUESTION) == IDYES.0;
    with(|s| s.busy = false);
    force_foreground(hwnd);
    yes
}

/// Indexes into `s.list` of the windows matching what's been typed.
fn rows(s: &State) -> Vec<usize> {
    let words: Vec<String> = s.model.text.split_whitespace().map(str::to_lowercase).collect();
    (0..s.list.len())
        .filter(|&i| {
            let w = &s.list[i];
            let hay = format!("{} {}", w.title.to_lowercase(), w.exe_name().to_lowercase());
            words.iter().all(|x| hay.contains(x.as_str()))
        })
        .collect()
}

fn px(s: &State, v: i32) -> i32 {
    v * s.dpi as i32 / 96
}

fn rect(s: &State, x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT { left: px(s, x), top: px(s, y), right: px(s, x + w), bottom: px(s, y + h) }
}

/// Where the screen map goes, keeping the monitor's shape.
fn map_rect(s: &State) -> RECT {
    let work = s.mons[s.mon].work;
    let (ww, wh) = ((work.right - work.left) as f32, (work.bottom - work.top) as f32);
    let (bw, bh) = ((W - 2 * PAD) as f32, BODY_H as f32);
    let k = (bw / ww).min(bh / wh);
    let (w, h) = ((ww * k) as i32, (wh * k) as i32);
    rect(s, (W - w) / 2, BODY_Y + (BODY_H - h) / 2, w, h)
}

fn slot_rects(s: &State) -> Vec<RECT> {
    let map = map_rect(s);
    let gap = px(s, 3);
    s.layouts[s.model.layout]
        .slots
        .iter()
        .map(|&f| {
            let r = place::slot_rect(map, f);
            RECT { left: r.left + gap, top: r.top + gap, right: r.right - gap, bottom: r.bottom - gap }
        })
        .collect()
}

/// The first list row to draw, so the selected one stays in view.
fn list_top(sel: usize) -> usize {
    (sel + 1).saturating_sub(LIST_ROWS)
}

/// First layout in the strip, so the shown one stays in view.
fn strip_first(s: &State) -> usize {
    (s.model.layout + 1).saturating_sub(STRIP_N)
}

/// What a setup chip says: its name, and its key if it has one.
fn chip_parts(s: &State, i: usize) -> (String, Option<String>) {
    let name = s.setups[i].name.clone();
    let key = binds::find(&s.binds, &Target::Setup(name.clone())).map(settings::name);
    (name, key)
}

/// The settings page, as opposed to waiting for a key for a setup or layout.
fn on_settings_page(s: &State) -> bool {
    s.model.mode == Mode::Settings || (s.model.mode == Mode::Capture && s.capture_for.is_none())
}

fn text_width(s: &State, dc: HDC, text: &str) -> i32 {
    let mut r = RECT::default();
    let mut t: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let old = SelectObject(dc, s.mid);
        DrawTextW(dc, &mut t, &mut r, DT_CALCRECT | DT_SINGLELINE);
        SelectObject(dc, old);
    }
    r.right - r.left
}

/// Every clickable thing and where it is.
fn regions(s: &State) -> Vec<(RECT, Hit)> {
    let mut v = vec![(rect(s, W - PAD - 28, HEAD_Y, 28, 28), Hit::Close)];
    if on_settings_page(s) {
        v.push((rect(s, W - PAD - 60, HEAD_Y, 28, 28), Hit::Settings));
        for i in 0..SETTING_ROWS {
            v.push((rect(s, PAD, SETTING_Y + i as i32 * (SETTING_H + 8), W - 2 * PAD, SETTING_H), Hit::Setting(i)));
        }
        return v;
    }
    // icon buttons, right to left
    let mut x = W - PAD - 60;
    v.push((rect(s, x, HEAD_Y, 28, 28), Hit::Settings));
    if s.mons.len() > 1 {
        x -= 48;
        v.push((rect(s, x, HEAD_Y, 44, 28), Hit::Monitor));
    }
    x -= 32;
    v.push((rect(s, x, HEAD_Y, 28, 28), Hit::SaveLayout));
    x -= 32;
    v.push((rect(s, x, HEAD_Y, 28, 28), Hit::SaveSetup));
    let first = strip_first(s);
    for (k, i) in (first..s.layouts.len()).take(STRIP_N).enumerate() {
        v.push((rect(s, PAD + k as i32 * 40, STRIP_Y, 34, 24), Hit::Layout(i)));
    }
    if let Mode::Pick(_) = s.model.mode {
        let n = rows(s).len();
        let top = list_top(s.model.sel);
        for (k, i) in (top..n).take(LIST_ROWS).enumerate() {
            v.push((rect(s, PAD, BODY_Y + 28 + k as i32 * ROW_H, W - 2 * PAD, ROW_H), Hit::Row(i)));
        }
        return v;
    }
    for (i, r) in slot_rects(s).into_iter().enumerate() {
        v.push((r, Hit::Slot(i)));
    }
    if matches!(s.model.mode, Mode::Slots | Mode::PickTarget | Mode::Capture) {
        let dc = unsafe { GetDC(s.hwnd) };
        let mut x = px(s, PAD);
        let y = px(s, SETUP_Y);
        for i in 0..s.setups.len() {
            let (name, key) = chip_parts(s, i);
            let w = text_width(s, dc, &name) + key.map_or(0, |k| text_width(s, dc, &k) + px(s, 8)) + px(s, 20);
            if x + w > px(s, W - PAD) {
                break;
            }
            v.push((RECT { left: x, top: y, right: x + w, bottom: y + px(s, 28) }, Hit::Setup(i)));
            x += w + px(s, 6);
        }
        unsafe { ReleaseDC(s.hwnd, dc) };
    }
    v
}

fn hit_at(s: &State, x: i32, y: i32) -> Hit {
    let pt = POINT { x, y };
    regions(s).into_iter().find(|(r, _)| unsafe { PtInRect(r, pt) }.as_bool()).map_or(Hit::Nothing, |(_, h)| h)
}

fn fill(dc: HDC, r: &RECT, color: u32, radius: i32) {
    unsafe {
        let brush = CreateSolidBrush(COLORREF(color));
        let pen = CreatePen(PS_SOLID, 1, COLORREF(color));
        let ob = SelectObject(dc, brush);
        let op = SelectObject(dc, pen);
        let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, radius, radius);
        SelectObject(dc, ob);
        SelectObject(dc, op);
        let _ = DeleteObject(brush);
        let _ = DeleteObject(pen);
    }
}

fn outline(dc: HDC, r: &RECT, color: u32, radius: i32, width: i32) {
    unsafe {
        let pen = CreatePen(PS_SOLID, width, COLORREF(color));
        let ob = SelectObject(dc, GetStockObject(NULL_BRUSH));
        let op = SelectObject(dc, pen);
        let _ = RoundRect(dc, r.left, r.top, r.right, r.bottom, radius, radius);
        SelectObject(dc, ob);
        SelectObject(dc, op);
        let _ = DeleteObject(pen);
    }
}

fn text(dc: HDC, font: HFONT, color: u32, r: &RECT, s: &str, flags: DRAW_TEXT_FORMAT) {
    // DrawTextW reads through the pointer even for zero characters, and an empty slice has none
    if s.is_empty() {
        return;
    }
    let mut t: Vec<u16> = s.encode_utf16().collect();
    let mut r = *r;
    unsafe {
        let old = SelectObject(dc, font);
        SetTextColor(dc, COLORREF(color));
        DrawTextW(dc, &mut t, &mut r, flags | DT_NOPREFIX);
        SelectObject(dc, old);
    }
}

const ONE_LINE: DRAW_TEXT_FORMAT = DRAW_TEXT_FORMAT(DT_SINGLELINE.0 | DT_VCENTER.0 | DT_END_ELLIPSIS.0);

/// Draws the picker and hands it to Windows with a per-pixel alpha, so the background
/// is see-through while text and panels stay readable.
fn render(hwnd: HWND) {
    unsafe {
        let mut r = RECT::default();
        let _ = GetClientRect(hwnd, &mut r);
        let (w, h) = (r.right, r.bottom);
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(screen);
        let (bmp, bits) = icons::dib(w, h);
        if bmp.is_invalid() {
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            return;
        }
        let old = SelectObject(mem, bmp);
        with(|s| paint(s, mem));
        let _ = GdiFlush();
        let (bg_r, bg_g, bg_b) = (BG & 0xFF, (BG >> 8) & 0xFF, (BG >> 16) & 0xFF);
        for p in std::slice::from_raw_parts_mut(bits, (w * h) as usize) {
            let (b, g, r) = (*p & 0xFF, (*p >> 8) & 0xFF, (*p >> 16) & 0xFF);
            let d = r.abs_diff(bg_r).max(g.abs_diff(bg_g)).max(b.abs_diff(bg_b));
            let a = BG_ALPHA + (255 - BG_ALPHA) * (d * 4).min(255) / 255;
            *p = (a << 24) | (r * a / 255) << 16 | (g * a / 255) << 8 | (b * a / 255);
        }
        let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
        let _ = UpdateLayeredWindow(
            hwnd,
            screen,
            None,
            Some(&SIZE { cx: w, cy: h }),
            mem,
            Some(&POINT::default()),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        SelectObject(mem, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
    }
}

fn paint(s: &mut State, dc: HDC) {
    let mut client = RECT::default();
    unsafe {
        let _ = GetClientRect(s.hwnd, &mut client);
        SetBkMode(dc, TRANSPARENT);
        let bg = CreateSolidBrush(COLORREF(BG));
        FillRect(dc, &client, bg);
        let _ = DeleteObject(bg);
    }
    let settings_page = on_settings_page(s);
    let title = if settings_page { "Settings".to_string() } else { s.layouts[s.model.layout].name.clone() };
    text(dc, s.bold, TEXT, &rect(s, PAD, HEAD_Y, 240, 28), &title, ONE_LINE);

    for (r, hit) in regions(s) {
        let hover = s.hover == hit;
        match hit {
            Hit::Close => {
                if hover {
                    fill(dc, &r, rgb(0xc4, 0x2b, 0x1c), px(s, 6));
                }
                icon(dc, s, Icon::Close, &r, TEXT);
            }
            Hit::Settings | Hit::SaveSetup | Hit::SaveLayout => {
                if hover {
                    fill(dc, &r, SLOT, px(s, 6));
                }
                let kind = match hit {
                    Hit::SaveSetup => Icon::SaveSetup,
                    Hit::SaveLayout => Icon::SaveLayout,
                    _ if settings_page => Icon::Back,
                    _ => Icon::Gear,
                };
                icon(dc, s, kind, &r, if hover { TEXT } else { DIM });
            }
            Hit::Monitor => {
                if hover {
                    fill(dc, &r, SLOT, px(s, 6));
                }
                let ir = RECT { right: r.left + px(s, 28), ..r };
                icon(dc, s, Icon::Monitor, &ir, if hover { TEXT } else { DIM });
                let nr = RECT { left: r.left + px(s, 26), ..r };
                text(dc, s.mid, if hover { TEXT } else { DIM }, &nr, &(s.mon + 1).to_string(), ONE_LINE);
            }
            Hit::Layout(i) => {
                let on = i == s.model.layout;
                if hover && !on {
                    fill(dc, &r, SLOT, px(s, 4));
                }
                if on {
                    outline(dc, &r, accent(), px(s, 4), px(s, 2));
                }
                let pv = RECT { left: r.left + px(s, 5), top: r.top + px(s, 4), right: r.right - px(s, 5), bottom: r.bottom - px(s, 4) };
                for &f in &s.layouts[i].slots {
                    let t = place::slot_rect(pv, f);
                    let t = RECT { left: t.left + 1, top: t.top + 1, right: t.right - 1, bottom: t.bottom - 1 };
                    fill(dc, &t, if on { accent() } else { DIM }, px(s, 2));
                }
            }
            Hit::Slot(i) => paint_slot(s, dc, &r, i, hover),
            Hit::Row(i) => paint_row(s, dc, &r, i, hover),
            Hit::Setup(i) => {
                if hover {
                    fill(dc, &r, SLOT, px(s, 6));
                }
                let (name, key) = chip_parts(s, i);
                let inner = RECT { left: r.left + px(s, 10), ..r };
                text(dc, s.mid, TEXT, &inner, &name, ONE_LINE);
                if let Some(k) = key {
                    let at = inner.left + text_width(s, dc, &name) + px(s, 8);
                    text(dc, s.small, DIM, &RECT { left: at, ..r }, &k, ONE_LINE);
                }
            }
            Hit::Setting(i) => paint_setting(s, dc, &r, i, hover),
            Hit::Nothing => {}
        }
    }

    if let Mode::Pick(slot) = s.model.mode {
        let head = rect(s, PAD, BODY_Y, W - 2 * PAD, 24);
        let (label, color) = if s.model.text.is_empty() {
            (format!("Slot {}: type to filter windows", slot + 1), DIM)
        } else {
            (format!("Slot {}: {}\u{258F}", slot + 1, s.model.text), accent())
        };
        text(dc, s.mid, color, &head, &label, ONE_LINE);
        if rows(s).is_empty() {
            text(dc, s.font, DIM, &rect(s, PAD, BODY_Y + 40, W - 2 * PAD, 28), "No windows match.", ONE_LINE);
        }
    }
    if let Mode::Name(_) = s.model.mode {
        let r = rect(s, PAD, SETUP_Y, W - 2 * PAD, 28);
        fill(dc, &r, SLOT, px(s, 6));
        outline(dc, &r, accent(), px(s, 6), px(s, 1));
        let inner = RECT { left: r.left + px(s, 10), ..r };
        text(dc, s.font, TEXT, &inner, &format!("{}\u{258F}", s.model.text), ONE_LINE);
    }
    if settings_page {
        let here = if wins::we_are_admin() { "Running as administrator now." } else { "Running with normal rights now." };
        text(dc, s.small, DIM, &rect(s, PAD, SETTING_Y + 3 * (SETTING_H + 8), W - 2 * PAD, 24), here, ONE_LINE);
    }

    let (msg, warn) = &s.status;
    let hint = if !msg.is_empty() {
        msg.clone()
    } else if let Some(h) = hover_hint(s, settings_page) {
        h
    } else {
        match s.model.mode {
            Mode::Slots => String::new(),
            Mode::PickTarget => "Enter: the layout shown   1-9: a setup   Esc cancels".into(),
            Mode::Pick(_) => "\u{2191}\u{2193} choose  Enter move here  Esc back".into(),
            Mode::Name(_) => "Type a name.  Enter saves, Esc cancels.".into(),
            Mode::Settings => "\u{2191}\u{2193} choose  Enter change  Esc back".into(),
            Mode::Capture => String::new(),
        }
    };
    text(dc, s.small, if *warn { WARN } else { DIM }, &rect(s, PAD, FOOT_Y, W - 2 * PAD, 24), &hint, ONE_LINE);
}

/// What the footer says while the mouse is over something that has no label.
fn hover_hint(s: &State, settings_page: bool) -> Option<String> {
    Some(match s.hover {
        Hit::Close => "Close  Esc".into(),
        Hit::Settings if settings_page => "Back  Esc".into(),
        Hit::Settings => "Settings  Ctrl+,".into(),
        Hit::Monitor => "Switch screen  M".into(),
        Hit::SaveLayout => "Save this screen's windows as a layout  Ctrl+L".into(),
        Hit::SaveSetup => "Save the windows in slots as a setup  Ctrl+S".into(),
        Hit::Layout(i) => {
            let l = &s.layouts[i];
            match binds::find(&s.binds, &Target::Layout(l.id.clone())) {
                Some(k) => format!("{}  {}", l.name, settings::name(k)),
                None => l.name.clone(),
            }
        }
        _ => return None,
    })
}

#[derive(Clone, Copy)]
enum Icon {
    Gear,
    Monitor,
    SaveLayout,
    SaveSetup,
    Keyboard,
    Power,
    Shield,
    Back,
    Close,
}

/// Small outline icons drawn from lines, about 14 px across, centred in `r`.
fn icon(dc: HDC, s: &State, kind: Icon, r: &RECT, color: u32) {
    let u = s.dpi as f32 / 96.0;
    let (cx, cy) = (((r.left + r.right) / 2) as f32, ((r.top + r.bottom) / 2) as f32);
    let p = |x: f32, y: f32| POINT { x: (cx + x * u).round() as i32, y: (cy + y * u).round() as i32 };
    unsafe {
        let pen = CreatePen(PS_SOLID, ((1.6 * u).round() as i32).max(1), COLORREF(color));
        let op = SelectObject(dc, pen);
        let ob = SelectObject(dc, GetStockObject(NULL_BRUSH));
        let line = |pts: &[(f32, f32)]| {
            let v: Vec<POINT> = pts.iter().map(|&(x, y)| p(x, y)).collect();
            let _ = Polyline(dc, &v);
        };
        let round_box = |l: f32, t: f32, rt: f32, b: f32, rad: f32| {
            let (a, c) = (p(l, t), p(rt, b));
            let _ = RoundRect(dc, a.x, a.y, c.x, c.y, (rad * u) as i32, (rad * u) as i32);
        };
        match kind {
            Icon::Gear => {
                let (a, c) = (p(-3.5, -3.5), p(3.5, 3.5));
                let _ = Ellipse(dc, a.x, a.y, c.x, c.y);
                for k in 0..8 {
                    let t = k as f32 * std::f32::consts::FRAC_PI_4;
                    line(&[(t.cos() * 5.4, t.sin() * 5.4), (t.cos() * 7.0, t.sin() * 7.0)]);
                }
            }
            Icon::Monitor => {
                round_box(-7.0, -5.5, 7.0, 3.5, 2.0);
                line(&[(0.0, 3.5), (0.0, 6.5)]);
                line(&[(-3.5, 6.5), (3.5, 6.5)]);
            }
            Icon::SaveLayout => {
                round_box(-7.0, -6.5, 7.0, 6.5, 3.0);
                line(&[(-1.5, -6.5), (-1.5, 6.5)]);
                line(&[(1.0, 0.0), (5.0, 0.0)]);
                line(&[(3.0, -2.0), (3.0, 2.0)]);
            }
            Icon::SaveSetup => {
                line(&[(-4.5, -6.5), (4.5, -6.5), (4.5, 6.5), (0.0, 3.0), (-4.5, 6.5), (-4.5, -6.5)]);
            }
            Icon::Keyboard => {
                round_box(-7.0, -4.5, 7.0, 4.5, 2.0);
                for x in [-4.0, -0.5, 3.0] {
                    line(&[(x, -1.5), (x + 1.0, -1.5)]);
                }
                line(&[(-3.5, 1.5), (3.5, 1.5)]);
            }
            Icon::Power => {
                let (a, c) = (p(-5.5, -5.0), p(5.5, 6.0));
                let (st, en) = (p(-3.9, -3.2), p(3.9, -3.2));
                let _ = Arc(dc, a.x, a.y, c.x, c.y, st.x, st.y, en.x, en.y);
                line(&[(0.0, -7.0), (0.0, -1.0)]);
            }
            Icon::Shield => {
                line(&[(0.0, -7.0), (6.0, -4.5), (6.0, 0.0), (0.0, 7.0), (-6.0, 0.0), (-6.0, -4.5), (0.0, -7.0)])
            }
            Icon::Back => {
                line(&[(7.0, 0.0), (-6.0, 0.0)]);
                line(&[(-1.5, -4.5), (-6.0, 0.0), (-1.5, 4.5)]);
            }
            Icon::Close => {
                line(&[(-5.0, -5.0), (5.0, 5.0)]);
                line(&[(-5.0, 5.0), (5.0, -5.0)]);
            }
        }
        SelectObject(dc, ob);
        SelectObject(dc, op);
        let _ = DeleteObject(pen);
    }
}

fn paint_slot(s: &mut State, dc: HDC, r: &RECT, i: usize, hover: bool) {
    let radius = px(s, 8);
    fill(dc, r, if hover { HOVER } else { SLOT }, radius);
    if hover || s.model.mode == Mode::Pick(i) {
        outline(dc, r, accent(), radius, px(s, 2));
    }
    let win = s.filled.get(i).copied().flatten().and_then(|h| s.list.iter().find(|w| w.hwnd == h)).cloned();
    let digit = (i + 1).to_string();
    match win {
        Some(w) => {
            let corner = RECT { left: r.left + px(s, 8), top: r.top + px(s, 4), right: r.left + px(s, 28), bottom: r.top + px(s, 24) };
            text(dc, s.mid, DIM, &corner, &digit, ONE_LINE);
            let icon = s.icons.get(w.hwnd, &w.exe);
            let size = px(s, 32);
            let cx = (r.left + r.right) / 2;
            let top = (r.top + r.bottom) / 2 - px(s, 30);
            unsafe {
                let _ = DrawIconEx(dc, cx - size / 2, top, icon, size, size, 0, HBRUSH::default(), DI_NORMAL);
            }
            let tr = RECT { left: r.left + px(s, 8), top: top + size + px(s, 6), right: r.right - px(s, 8), bottom: r.bottom - px(s, 4) };
            text(dc, s.mid, TEXT, &tr, &w.title, DT_CENTER | DT_WORDBREAK | DT_END_ELLIPSIS | DT_EDITCONTROL);
        }
        None => text(dc, s.bold, if hover { accent() } else { DIM }, r, &digit, ONE_LINE | DT_CENTER),
    }
}

fn paint_row(s: &mut State, dc: HDC, r: &RECT, i: usize, hover: bool) {
    let idx = rows(s)[i];
    let (hwnd, exe, title, exe_name, locked) = {
        let w = &s.list[idx];
        (w.hwnd, w.exe.clone(), w.title.clone(), w.exe_name().to_string(), w.locked)
    };
    let selected = i == s.model.sel;
    if selected || hover {
        fill(dc, r, HOVER, px(s, 6));
    }
    if selected {
        let bar = RECT { left: r.left, top: r.top + px(s, 5), right: r.left + px(s, 3), bottom: r.bottom - px(s, 5) };
        fill(dc, &bar, accent(), px(s, 2));
    }
    let size = px(s, 18);
    let icon = s.icons.get(hwnd, &exe);
    unsafe {
        let _ = DrawIconEx(dc, r.left + px(s, 12), (r.top + r.bottom - size) / 2, icon, size, size, 0, HBRUSH::default(), DI_NORMAL);
    }
    let here = matches!(s.model.mode, Mode::Pick(slot) if s.filled.get(slot).copied().flatten() == Some(hwnd));
    let name_w = px(s, 150);
    let label = format!("{}{}{}", if here { "\u{2713} " } else { "" }, title, if locked { "  (admin app)" } else { "" });
    let l = RECT { left: r.left + px(s, 38), right: r.right - name_w - px(s, 12), ..*r };
    text(dc, s.font, if locked { DIM } else { TEXT }, &l, &label, ONE_LINE);
    let e = RECT { left: r.right - name_w - px(s, 8), right: r.right - px(s, 10), ..*r };
    text(dc, s.small, DIM, &e, &exe_name, ONE_LINE | DT_RIGHT);
}

fn paint_setting(s: &State, dc: HDC, r: &RECT, i: usize, hover: bool) {
    let radius = px(s, 8);
    if hover || s.model.sel == i {
        fill(dc, r, HOVER, radius);
    }
    let (title, about) = match i {
        0 => ("Shortcut", "Opens this window from anywhere."),
        1 => ("Start with Windows", "Puts SnapSet in the tray at sign-in."),
        _ => ("Run as administrator", "Moves admin apps too. Windows asks once."),
    };
    let kind = [Icon::Keyboard, Icon::Power, Icon::Shield][i.min(2)];
    let ir = RECT { left: r.left + px(s, 14), right: r.left + px(s, 40), ..*r };
    icon(dc, s, kind, &ir, if hover || s.model.sel == i { TEXT } else { DIM });
    let left = r.left + px(s, 50);
    let right = r.right - px(s, 140);
    text(dc, s.font, TEXT, &RECT { left, top: r.top + px(s, 10), right, bottom: r.top + px(s, 32) }, title, ONE_LINE);
    text(dc, s.small, DIM, &RECT { left, top: r.top + px(s, 32), right, bottom: r.top + px(s, 52) }, about, ONE_LINE);
    let value = RECT { left: r.right - px(s, 180), top: r.top, right: r.right - px(s, 16), bottom: r.bottom };
    let (label, color) = match i {
        0 if s.model.mode == Mode::Capture => ("Press keys...".to_string(), accent()),
        0 => (settings::name(tray::hotkey()), TEXT),
        1 => (if s.start.startup { "On" } else { "Off" }.to_string(), if s.start.startup { accent() } else { DIM }),
        _ => (if s.start.admin { "On" } else { "Off" }.to_string(), if s.start.admin { accent() } else { DIM }),
    };
    text(dc, s.font, color, &value, &label, ONE_LINE | DT_RIGHT);
}

fn set_status(s: &mut State, msg: impl Into<String>, warn: bool) {
    s.status = (msg.into(), warn);
    unsafe {
        let _ = InvalidateRect(s.hwnd, None, false);
    }
}

fn next_name(taken: impl Fn(&str) -> bool, stem: &str) -> String {
    (1..).map(|i| format!("{stem} {i}")).find(|n| !taken(n)).unwrap()
}

/// Gives a key to the model, then does what it asks for.
fn on_key(key: Key) {
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    dispatch(key, Mods { ctrl: down(VK_CONTROL), shift: down(VK_SHIFT) });
}

fn dispatch(key: Key, mods: Mods) {
    let cmd = with(|s| {
        set_status(s, "", false);
        let setup_name = next_name(|n| s.setups.iter().any(|x| x.name.eq_ignore_ascii_case(n)), "Setup");
        let layout_name = next_name(|n| s.layouts.iter().any(|x| x.name.eq_ignore_ascii_case(n)), "Layout");
        let l = &s.layouts[s.model.layout];
        let ctx = Ctx {
            layouts: s.layouts.len(),
            slots: l.slots.len(),
            setups: s.setups.len(),
            rows: rows(s).len(),
            custom: l.custom,
            setup_name: &setup_name,
            layout_name: &layout_name,
        };
        let (before, layout) = (s.model.mode, s.model.layout);
        let cmd = s.model.key(key, mods, &ctx);
        if s.model.mode == Mode::Settings && before != Mode::Settings {
            s.start = startup::state();
        }
        if s.model.layout != layout {
            remember(s);
        }
        update_filled(s);
        cmd
    });
    if let Some(cmd) = cmd {
        run(cmd);
    }
}

fn run(cmd: Cmd) {
    match cmd {
        Cmd::None => {}
        Cmd::Close => close(),
        Cmd::NextMonitor => {
            with(|s| {
                s.mon = (s.mon + 1) % s.mons.len();
                let m = s.mons[s.mon].clone();
                s.model.show_layout(start_layout(&s.layouts, &m, &s.list));
                update_filled(s);
            });
        }
        Cmd::Place { slot, row } => place_window(slot, row),
        Cmd::Restore(i) => restore(i),
        Cmd::ReplaceSetup(i) => {
            if let Some(Some(name)) = with(|s| s.setups.get(i).map(|x| x.name.clone()))
                && confirm(&format!("Replace the setup \"{name}\" with the windows in slots now?"))
            {
                save_setup(&name, Some(i));
            }
        }
        Cmd::DeleteSetup(i) => {
            if let Some(Some(name)) = with(|s| s.setups.get(i).map(|x| x.name.clone()))
                && confirm(&format!("Delete the setup \"{name}\"?"))
            {
                delete_setup(i);
            }
        }
        Cmd::SaveSetup(name) => save_setup(&name, None),
        Cmd::SaveLayout(name) => save_layout(&name),
        Cmd::DeleteLayout => {
            if let Some(name) = with(|s| s.layouts[s.model.layout].name.clone())
                && confirm(&format!("Delete the layout \"{name}\"?"))
            {
                delete_layout();
            }
        }
        Cmd::BindLayout => {
            if let Some(id) = with(|s| s.layouts[s.model.layout].id.clone()) {
                begin_capture(Some(Target::Layout(id)));
            }
        }
        Cmd::BindSetup(i) => {
            if let Some(Some(name)) = with(|s| s.setups.get(i).map(|x| x.name.clone())) {
                begin_capture(Some(Target::Setup(name)));
            }
        }
        Cmd::Setting(0) => begin_capture(None),
        Cmd::Setting(1) => toggle_start(false),
        Cmd::Setting(_) => toggle_start(true),
    }
}

fn place_window(slot: usize, row: usize) {
    let target = with(|s| {
        let w = s.list[*rows(s).get(row)?].clone();
        remember(s);
        let m = &s.mons[s.mon];
        let f = *s.layouts[s.model.layout].slots.get(slot)?;
        s.busy = true;
        Some((s.hwnd, w, m.handle, place::slot_rect(m.work, f)))
    })
    .flatten();
    let Some((hwnd, w, mon, target)) = target else { return };
    if w.locked {
        // Windows won't let us move it; show where to fix that
        with(|s| s.busy = false);
        show_settings(Some(format!(
            "{} runs as admin. Turn on Run as administrator so SnapSet can move it.",
            w.exe_name()
        )));
        return;
    }
    let r = place::place(w.hwnd, mon, target);
    // restoring a minimized window may have taken focus from us
    force_foreground(hwnd);
    with(|s| {
        s.busy = false;
        s.list = wins::list();
        update_filled(s);
        if let Err(e) = r {
            set_status(s, format!("Couldn't move {}: {e}.", w.exe_name()), true);
        }
    });
}

fn toggle_start(admin: bool) {
    let Some(want) = with(|s| {
        let cur = s.start;
        if admin { startup::State { admin: !cur.admin, ..cur } } else { startup::State { startup: !cur.startup, ..cur } }
    }) else {
        return;
    };
    change_start(want);
}

fn change_start(want: startup::State) {
    let Some((hwnd, tray)) = with(|s| {
        s.busy = true;
        (s.hwnd, s.tray)
    }) else {
        return;
    };
    // may show a UAC prompt, which takes focus from us
    let ok = startup::apply(hwnd, &want);
    force_foreground(hwnd);
    with(|s| {
        s.busy = false;
        s.start = startup::state();
        if !ok {
            set_status(s, "Couldn't change that. Windows said no, or the permission prompt was closed.", true);
        }
    });
    // switch right away instead of at the next sign-in
    if ok && want.admin != wins::we_are_admin() {
        close();
        tray::restart(tray, want.admin);
    }
}

/// What ended a capture.
enum Capture {
    Cancel,
    /// take the key away; only for setups and layouts
    Clear,
    Key(settings::Hotkey),
}

fn target_label(s: &State, t: &Target) -> String {
    match t {
        Target::Setup(n) => format!("\"{n}\""),
        Target::Layout(id) => {
            format!("\"{}\"", layouts::find(&s.layouts, id).map_or(id.as_str(), |i| s.layouts[i].name.as_str()))
        }
    }
}

/// Waits for a key combination: for the shortcut that opens the picker, or for `target`.
fn begin_capture(target: Option<Target>) {
    let Some(tray) = with(|s| s.tray) else { return };
    // free the current key so pressing it again doesn't act while we listen
    let msg = if target.is_none() { tray::WM_SET_HOTKEY } else { tray::WM_SET_BINDS };
    unsafe { SendMessageW(tray, msg, WPARAM(0), LPARAM(0)) };
    with(|s| {
        let text = match &target {
            None => "Press the new shortcut, using Ctrl, Alt, Shift or Win with a key. Esc cancels.".to_string(),
            Some(t) => format!(
                "Press a key for {}, with Ctrl, Alt, Shift or Win. Backspace clears it, Esc cancels.",
                target_label(s, t)
            ),
        };
        s.capture_for = target;
        s.model.mode = Mode::Capture;
        set_status(s, text, false);
    });
}

fn stop_capture(c: Capture) {
    let Some((tray, capturing, target)) = with(|s| (s.tray, s.model.mode == Mode::Capture, s.capture_for.clone()))
    else {
        return;
    };
    if !capturing {
        return;
    }
    match target {
        None => stop_shortcut_capture(tray, c),
        Some(t) => stop_bind_capture(tray, t, c),
    }
}

/// With a key, tries it as the new shortcut; otherwise puts the old one back.
fn stop_shortcut_capture(tray: HWND, c: Capture) {
    let key = if let Capture::Key(k) = c { Some(k) } else { None };
    let k = key.unwrap_or_else(tray::hotkey);
    let ok = unsafe { SendMessageW(tray, tray::WM_SET_HOTKEY, WPARAM(k.0 as usize), LPARAM(k.1 as isize)) }.0 == 1;
    if key.is_some() && !ok {
        // still capturing, so they can try another
        with(|s| {
            set_status(s, format!("{} is already used by another app. Try another one.", settings::name(k)), true)
        });
        return;
    }
    with(|s| {
        s.model.mode = Mode::Settings;
        match key {
            Some(k) => set_status(s, format!("The shortcut is now {}.", settings::name(k)), false),
            None => set_status(s, "", false),
        }
    });
}

/// With a key, gives it to `t` unless something else has it; clears or cancels otherwise.
fn stop_bind_capture(tray: HWND, t: Target, c: Capture) {
    let label = with(|s| target_label(s, &t)).unwrap_or_default();
    let resume = || unsafe { SendMessageW(tray, tray::WM_SET_BINDS, WPARAM(1), LPARAM(0)) };
    let done = |msg: String, warn: bool| {
        resume();
        with(|s| {
            s.capture_for = None;
            s.model.mode = Mode::Slots;
            s.binds = binds::load();
            set_status(s, msg, warn);
        });
    };
    match c {
        Capture::Cancel => done(String::new(), false),
        Capture::Clear => match binds::set(t, None) {
            Ok(()) => done(format!("{label} has no key now."), false),
            Err(_) => done("Couldn't save the key.".into(), true),
        },
        Capture::Key(k) => {
            let free =
                unsafe { SendMessageW(tray, tray::WM_PROBE_KEY, WPARAM(k.0 as usize), LPARAM(k.1 as isize)) }.0 == 1;
            if !free {
                let msg = format!("{} is already used by another app. Try another one.", settings::name(k));
                with(|s| set_status(s, msg, true));
                return;
            }
            match binds::set(t, Some(k)) {
                Ok(()) => done(format!("{label} is now {}.", settings::name(k)), false),
                Err(SetError::Taken(other)) => {
                    let who = with(|s| target_label(s, &other)).unwrap_or_default();
                    let msg = format!("{} already belongs to {who}. Try another one.", settings::name(k));
                    with(|s| set_status(s, msg, true));
                }
                Err(SetError::Io(e)) => done(format!("Couldn't save: {e}"), true),
            }
        }
    }
}

/// Takes the key away from something, for the right-click menus.
fn clear_bind(t: Target) {
    let Some(tray) = with(|s| s.tray) else { return };
    let ok = binds::set(t, None).is_ok();
    unsafe { SendMessageW(tray, tray::WM_SET_BINDS, WPARAM(1), LPARAM(0)) };
    with(|s| {
        s.binds = binds::load();
        set_status(s, if ok { "Cleared the key." } else { "Couldn't save the key." }, !ok);
    });
}

fn captured_key(vk: VIRTUAL_KEY) {
    // wait for the real key; modifiers alone don't count
    if matches!(
        vk,
        VK_SHIFT
            | VK_CONTROL
            | VK_MENU
            | VK_LWIN
            | VK_RWIN
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_LMENU
            | VK_RMENU
    ) {
        return;
    }
    let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
    let mut mods = 0;
    if down(VK_LWIN) || down(VK_RWIN) {
        mods |= MOD_WIN.0;
    }
    if down(VK_CONTROL) {
        mods |= MOD_CONTROL.0;
    }
    if down(VK_MENU) {
        mods |= MOD_ALT.0;
    }
    if down(VK_SHIFT) {
        mods |= MOD_SHIFT.0;
    }
    if mods == 0 {
        let for_bind = with(|s| s.capture_for.is_some()).unwrap_or(false);
        if vk == VK_ESCAPE {
            stop_capture(Capture::Cancel);
        } else if for_bind && (vk == VK_BACK || vk == VK_DELETE) {
            stop_capture(Capture::Clear);
        } else {
            with(|s| set_status(s, "Hold Ctrl, Alt, Shift or Win too, so the key still works in other apps.", true));
        }
        return;
    }
    stop_capture(Capture::Key((mods, vk.0 as u32)));
}

fn restore(i: usize) {
    let Some((tray, setup)) = with(|s| (s.tray, s.setups.get(i).cloned())) else { return };
    let Some(setup) = setup else { return };
    close();
    crate::tray::restore_in_background(tray, setup);
}

/// Saves what's in the slots now under `name`. `replace` is the index of a setup to overwrite.
fn save_setup(name: &str, replace: Option<usize>) {
    let Some((hwnd, mons, layouts, list)) = with(|s| (s.hwnd, s.mons.clone(), s.layouts.clone(), wins::list())) else {
        return;
    };
    let chosen = chosen_map(&layouts, &mons, &list);
    let slots = setups::capture(&mons, &layouts, &chosen, &list);
    if slots.is_empty() {
        with(|s| set_status(s, "No windows are in slots yet. Press a slot number to put one there first.", true));
        return;
    }
    let mut all = setups::load();
    let existing = replace.or_else(|| all.iter().position(|x| x.name.eq_ignore_ascii_case(name)));
    if replace.is_none() && existing.is_some() {
        with(|s| s.busy = true);
        let yes =
            util::msg(Some(hwnd), &format!("Replace the setup \"{name}\"?"), MB_YESNO | MB_ICONQUESTION) == IDYES.0;
        with(|s| s.busy = false);
        if !yes {
            return;
        }
    }
    let count = slots.len();
    let new = Setup { name: name.to_string(), slots };
    match existing {
        Some(i) if i < all.len() => all[i] = new,
        _ => all.push(new),
    }
    let saved = setups::save(&all);
    with(|s| {
        s.setups = all;
        match saved {
            Ok(()) => set_status(
                s,
                format!("Saved \"{name}\" with {count} window{}.", if count == 1 { "" } else { "s" }),
                false,
            ),
            Err(e) => set_status(s, format!("Couldn't save: {e}"), true),
        }
    });
}

fn delete_setup(i: usize) {
    let mut all = setups::load();
    if i >= all.len() {
        return;
    }
    let name = all.remove(i).name;
    let saved = setups::save(&all);
    let _ = binds::set(Target::Setup(name.clone()), None);
    with(|s| {
        unsafe { SendMessageW(s.tray, tray::WM_SET_BINDS, WPARAM(1), LPARAM(0)) };
        s.binds = binds::load();
        s.setups = all;
        match saved {
            Ok(()) => set_status(s, format!("Deleted \"{name}\"."), false),
            Err(e) => set_status(s, format!("Couldn't save: {e}"), true),
        }
    });
}

/// Saves where the windows on this screen sit now as a layout of its own.
fn save_layout(name: &str) {
    let slots = with(|s| {
        let m = &s.mons[s.mon];
        let frames: Vec<RECT> = s
            .list
            .iter()
            .filter(|w| !w.minimized)
            .map(|w| wins::frame(w.hwnd))
            .filter(|f| place::on_monitor(m, f))
            .collect();
        layouts::from_frames(m.work, &frames)
    });
    let Some(slots) = slots else { return };
    if slots.is_empty() {
        with(|s| set_status(s, "No windows on this screen to take a layout from.", true));
        return;
    }
    let count = slots.len();
    let saved = layouts::save(name, slots);
    with(|s| {
        match saved {
            Ok(()) => {
                s.layouts = layouts::all();
                if let Some(i) = layouts::find(&s.layouts, &format!("my:{name}")) {
                    s.model.show_layout(i);
                    remember(s);
                }
                update_filled(s);
                set_status(s, format!("Saved layout \"{name}\" with {count} slot{}.", if count == 1 { "" } else { "s" }), false);
            }
            Err(e) => set_status(s, format!("Couldn't save: {e}"), true),
        }
    });
}

fn delete_layout() {
    with(|s| {
        let l = &s.layouts[s.model.layout];
        if !l.custom {
            return;
        }
        let (id, name) = (l.id.clone(), l.name.clone());
        match layouts::delete(&id) {
            Ok(()) => {
                let _ = binds::set(Target::Layout(id.clone()), None);
                unsafe { SendMessageW(s.tray, tray::WM_SET_BINDS, WPARAM(1), LPARAM(0)) };
                s.binds = binds::load();
                s.layouts = layouts::all();
                s.model.show_layout(s.model.layout.min(s.layouts.len() - 1));
                remember(s);
                update_filled(s);
                set_status(s, format!("Deleted layout \"{name}\"."), false);
            }
            Err(e) => set_status(s, format!("Couldn't save: {e}"), true),
        }
    });
}

/// Right-click on a setup, for mouse users; the keyboard has Shift+number and Ctrl+Shift+number.
fn setup_menu(i: usize) {
    let Some((hwnd, name)) = with(|s| (s.hwnd, s.setups.get(i).map(|x| x.name.clone()))) else { return };
    let Some(name) = name else { return };
    let has_key = with(|s| binds::find(&s.binds, &Target::Setup(name.clone())).is_some()).unwrap_or(false);
    let cmd = unsafe {
        let menu = CreatePopupMenu().unwrap_or_default();
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Restore"));
        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Replace with the windows in slots now"));
        let _ = AppendMenuW(menu, MF_STRING, 4, w!("Set key..."));
        if has_key {
            let _ = AppendMenuW(menu, MF_STRING, 5, w!("Clear key"));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, 3, w!("Delete"));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        with(|s| s.busy = true);
        let c = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None).0;
        with(|s| s.busy = false);
        let _ = DestroyMenu(menu);
        c
    };
    match cmd {
        1 => restore(i),
        2 => save_setup(&name, Some(i)),
        3 => delete_setup(i),
        4 => begin_capture(Some(Target::Setup(name))),
        5 => clear_bind(Target::Setup(name)),
        _ => {}
    }
}

/// Right-click on a layout in the strip.
fn layout_menu(i: usize) {
    let Some((hwnd, id, custom, has_key)) = with(|s| {
        let l = &s.layouts[i];
        (s.hwnd, l.id.clone(), l.custom, binds::find(&s.binds, &Target::Layout(l.id.clone())).is_some())
    }) else {
        return;
    };
    let cmd = unsafe {
        let menu = CreatePopupMenu().unwrap_or_default();
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Set key..."));
        if has_key {
            let _ = AppendMenuW(menu, MF_STRING, 2, w!("Clear key"));
        }
        if custom {
            let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
            let _ = AppendMenuW(menu, MF_STRING, 3, w!("Delete"));
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        with(|s| s.busy = true);
        let c = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None).0;
        with(|s| s.busy = false);
        let _ = DestroyMenu(menu);
        c
    };
    match cmd {
        1 => begin_capture(Some(Target::Layout(id))),
        2 => clear_bind(Target::Layout(id)),
        3 => {
            with(|s| {
                s.model.show_layout(i);
                update_filled(s);
            });
            run(Cmd::DeleteLayout);
        }
        _ => {}
    }
}

pub fn close() {
    if let Some(h) = with(|s| s.hwnd) {
        unsafe {
            let _ = DestroyWindow(h);
        }
    }
}

fn to_key(vk: VIRTUAL_KEY) -> Option<Key> {
    Some(match vk {
        VK_LEFT => Key::Left,
        VK_RIGHT => Key::Right,
        VK_UP => Key::Up,
        VK_DOWN => Key::Down,
        VK_RETURN => Key::Enter,
        VK_ESCAPE => Key::Esc,
        VK_BACK => Key::Back,
        VK_DELETE => Key::Delete,
        VK_TAB => Key::Tab,
        VK_SPACE => Key::Space,
        VK_OEM_COMMA => Key::Comma,
        VIRTUAL_KEY(c @ 0x31..=0x39) => Key::Digit((c - 0x30) as usize),
        VIRTUAL_KEY(c @ 0x61..=0x69) => Key::Digit((c - 0x60) as usize),
        VIRTUAL_KEY(c @ 0x41..=0x5A) => Key::Letter(c as u8 as char),
        _ => return None,
    })
}

fn xy(lp: LPARAM) -> (i32, i32) {
    ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32)
}

fn on_click(hit: Hit) {
    match hit {
        Hit::Nothing => {}
        Hit::Close => close(),
        Hit::Settings => {
            if with(|s| on_settings_page(s)) == Some(true) {
                stop_capture(Capture::Cancel);
                with(|s| s.model.mode = Mode::Slots);
            } else {
                show_settings(None);
            }
        }
        Hit::Monitor => run(Cmd::NextMonitor),
        Hit::SaveSetup => dispatch(Key::Letter('S'), Mods { ctrl: true, shift: false }),
        Hit::SaveLayout => dispatch(Key::Letter('L'), Mods { ctrl: true, shift: false }),
        Hit::Layout(i) => {
            with(|s| {
                s.model.show_layout(i);
                remember(s);
                update_filled(s);
            });
        }
        Hit::Slot(i) => on_key(Key::Digit(i + 1)),
        Hit::Row(i) => {
            with(|s| s.model.sel = i);
            on_key(Key::Enter);
        }
        Hit::Setup(i) => restore(i),
        Hit::Setting(i) => {
            with(|s| s.model.sel = i);
            on_key(Key::Enter);
        }
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                let _ = EndPaint(hwnd, &ps);
                render(hwnd);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_LOAD => {
                load();
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = xy(lp);
                with(|s| {
                    let h = hit_at(s, x, y);
                    if h != s.hover {
                        s.hover = h;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                });
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut tme);
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                with(|s| {
                    s.hover = Hit::Nothing;
                    let _ = InvalidateRect(hwnd, None, false);
                });
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                let (x, y) = xy(lp);
                let Some(hit) = with(|s| hit_at(s, x, y)) else { return LRESULT(0) };
                // a click while naming ends the naming without saving
                with(|s| {
                    if matches!(s.model.mode, Mode::Name(_)) {
                        s.model.mode = Mode::Slots;
                        s.model.text.clear();
                    }
                });
                match (m, hit) {
                    (WM_RBUTTONUP, Hit::Setup(i)) => setup_menu(i),
                    (WM_RBUTTONUP, Hit::Layout(i)) => layout_menu(i),
                    (WM_LBUTTONUP, h) => on_click(h),
                    _ => {}
                }
                with(|s| {
                    s.hover = Hit::Nothing;
                    let _ = InvalidateRect(hwnd, None, false);
                });
                LRESULT(0)
            }
            WM_NCHITTEST => {
                // drag the window by any empty spot
                let mut pt = POINT { x: xy(lp).0, y: xy(lp).1 };
                let _ = ScreenToClient(hwnd, &mut pt);
                match with(|s| hit_at(s, pt.x, pt.y)) {
                    Some(Hit::Nothing) => LRESULT(HTCAPTION as isize),
                    _ => LRESULT(HTCLIENT as isize),
                }
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = VIRTUAL_KEY(wp.0 as u16);
                SKIP_CHAR.with(|f| f.set(false));
                let capturing = with(|s| s.model.mode == Mode::Capture).unwrap_or(false);
                if capturing {
                    captured_key(vk);
                } else if m == WM_SYSKEYDOWN {
                    // Alt+F4 and friends
                    return DefWindowProcW(hwnd, m, wp, lp);
                } else if let Some(key) = to_key(vk) {
                    let before = with(|s| s.model.mode);
                    on_key(key);
                    // TranslateMessage queues this key's character next, and it would
                    // land in the filter or name box we just opened
                    let after = with(|s| s.model.mode);
                    SKIP_CHAR.with(|f| {
                        f.set(before == Some(Mode::Slots) && matches!(after, Some(Mode::Pick(_) | Mode::Name(_))))
                    });
                }
                LRESULT(0)
            }
            WM_CHAR => {
                let skip = SKIP_CHAR.with(|f| f.replace(false));
                if let Some(c) = char::from_u32(wp.0 as u32).filter(|_| !skip) {
                    with(|s| {
                        s.model.ch(c);
                        let _ = InvalidateRect(hwnd, None, false);
                    });
                }
                LRESULT(0)
            }
            // Alt+letter would beep with no menu to open
            WM_SYSCHAR if with(|s| s.model.mode == Mode::Capture) == Some(true) => LRESULT(0),
            WM_ACTIVATE => {
                let inactive = (wp.0 & 0xFFFF) as u32 == WA_INACTIVE;
                let busy = with(|s| s.busy).unwrap_or(false);
                // a click in another app closes us, like a menu
                if inactive && !busy {
                    let other = HWND(lp.0 as *mut _);
                    let parent = GetAncestor(other, GA_ROOT);
                    if parent != hwnd {
                        PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0)).ok();
                    }
                }
                // this is what gives us keyboard focus when we're activated
                DefWindowProcW(hwnd, m, wp, lp)
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                stop_capture(Capture::Cancel);
                let st = STATE.with(|s| s.borrow_mut().take());
                if let Some(s) = st {
                    for f in [s.font, s.bold, s.mid, s.small] {
                        let _ = DeleteObject(f);
                    }
                    drop(s);
                    CLOSED_AT.with(|c| c.set(Some(std::time::Instant::now())));
                    crate::tray::trim();
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, m, wp, lp),
        }
    }
}
