//! The picker: layout tabs, a map of the screen, and the saved setups.
//! Click a slot, choose a window, and it moves there. Settings live on a second page.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DwmSetWindowAttribute};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use crate::icons;
use crate::place::{self, LAYOUTS, Monitor};
use crate::setups::{self, Setup};
use crate::util::{self, APP};
use crate::wins::{self, Win};
use crate::{settings, startup, tray};

const CLASS: PCWSTR = w!("SnapSetPicker");
const ID_EDIT: i32 = 10;
// these live in modules we don't otherwise need
const WM_MOUSELEAVE: u32 = 0x02A3;
const EM_SETSEL: u32 = 0x00B1;

// client size in 96-DPI pixels
const W: i32 = 760;
const H: i32 = 556;
const PAD: i32 = 20;
const TAB_Y: i32 = 58;
const TAB_W: i32 = 80;
const TAB_H: i32 = 66;
const MAP_Y: i32 = 146;
const MAP_H: i32 = 290;
const SETUP_Y: i32 = 456;
const BTN_H: i32 = 32;
const ROW_Y: i32 = 70;
const ROW_H: i32 = 72;

const BG: u32 = rgb(0x20, 0x20, 0x20);
const PANEL: u32 = rgb(0x2c, 0x2c, 0x2c);
const SLOT: u32 = rgb(0x34, 0x34, 0x34);
const HOVER: u32 = rgb(0x42, 0x42, 0x42);
const ACCENT: u32 = rgb(0x4c, 0xc2, 0xff);
const TEXT: u32 = rgb(0xf2, 0xf2, 0xf2);
const DIM: u32 = rgb(0x9a, 0x9a, 0x9a);
const WARN: u32 = rgb(0xff, 0xb4, 0x6b);

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | (g << 8) | (b << 16)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Nothing,
    Close,
    Monitor(usize),
    Layout(usize),
    Slot(usize),
    Setup(usize),
    Save,
    Settings,
    Shortcut,
    Startup,
    Admin,
}

struct State {
    hwnd: HWND,
    tray: HWND,
    dpi: u32,
    mons: Vec<Monitor>,
    mon: usize,
    list: Vec<Win>,
    /// window in each slot of the shown layout
    filled: Vec<Option<HWND>>,
    setups: Vec<Setup>,
    hover: Hit,
    edit: HWND,
    status: (String, bool),
    icons: icons::Cache,
    font: HFONT,
    bold: HFONT,
    small: HFONT,
    /// true while a menu, a message box or a move is running, so losing focus doesn't close us
    busy: bool,
    /// showing the settings page
    settings: bool,
    /// waiting for the new shortcut to be pressed
    capturing: bool,
    start: startup::State,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
    /// layout last used on each monitor, by device name; lives as long as the tray
    static CHOSEN: RefCell<HashMap<String, usize>> = RefCell::new(HashMap::new());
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
    show_settings(true);
}

fn show_settings(on: bool) {
    finish_naming(false);
    if !on {
        stop_capture(None);
    }
    with(|s| {
        s.settings = on;
        if on {
            s.start = startup::state();
        }
        s.hover = Hit::Nothing;
        set_status(s, "", false);
    });
}

/// Layout picked for each monitor: the one chosen before, otherwise whichever
/// layout the windows on it already match best.
pub fn layouts_for(mons: &[Monitor], list: &[Win]) -> HashMap<String, usize> {
    let chosen = CHOSEN.with(|c| c.borrow().clone());
    let mut out = HashMap::new();
    for m in mons {
        let li = chosen.get(&m.device).copied().or_else(|| best_layout(m, list));
        if let Some(li) = li {
            out.insert(m.device.clone(), li);
        }
    }
    out
}

fn best_layout(m: &Monitor, list: &[Win]) -> Option<usize> {
    let mut best = (0, 0);
    // a maximized window fills "Full screen" without anyone putting it there,
    // so that layout only counts when picked by hand
    for li in (0..LAYOUTS.len()).filter(|&li| LAYOUTS[li].id != "full") {
        let n = setups::occupants(m, li, list).iter().flatten().count();
        if n > best.1 {
            best = (li, n);
        }
    }
    (best.1 > 0).then_some(best.0)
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
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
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
        let round = 2u32;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as *const _, 4);
        let font =
            |size: i32, weight: i32| CreateFontW(-px(size), 0, 0, 0, weight, 0, 0, 0, 1, 0, 0, 5, 0, w!("Segoe UI"));
        let state = State {
            hwnd,
            tray,
            dpi,
            mons,
            mon,
            list: Vec::new(),
            filled: Vec::new(),
            setups: setups::load(),
            hover: Hit::Nothing,
            edit: HWND::default(),
            status: (String::new(), false),
            icons: icons::Cache::default(),
            font: font(14, 400),
            bold: font(15, 600),
            small: font(12, 400),
            busy: false,
            settings: false,
            capturing: false,
            start: startup::State { startup: false, admin: false },
        };
        STATE.with(|s| *s.borrow_mut() = Some(state));
        refresh();
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

/// Re-reads the window list and what sits in each slot.
fn refresh() {
    with(|s| {
        s.list = wins::list();
        let li = current_layout(s);
        let m = &s.mons[s.mon];
        s.filled = setups::occupants(m, li, &s.list).iter().map(|w| w.map(|w| w.hwnd)).collect();
        unsafe {
            let _ = InvalidateRect(s.hwnd, None, false);
        }
    });
}

fn current_layout(s: &State) -> usize {
    let m = &s.mons[s.mon];
    layouts_for(std::slice::from_ref(m), &s.list).get(&m.device).copied().unwrap_or(0)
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
    let (bw, bh) = ((W - 2 * PAD) as f32, MAP_H as f32);
    let k = (bw / ww).min(bh / wh);
    let (w, h) = ((ww * k) as i32, (wh * k) as i32);
    rect(s, (W - w) / 2, MAP_Y + (MAP_H - h) / 2, w, h)
}

fn slot_rects(s: &State) -> Vec<RECT> {
    let map = map_rect(s);
    let gap = px(s, 3);
    LAYOUTS[current_layout(s)]
        .slots
        .iter()
        .map(|&f| {
            let r = place::slot_rect(map, f);
            RECT { left: r.left + gap, top: r.top + gap, right: r.right - gap, bottom: r.bottom - gap }
        })
        .collect()
}

fn setup_label(i: usize, name: &str) -> String {
    if i < 9 { format!("{}  {}", i + 1, name) } else { name.to_string() }
}

fn text_width(s: &State, dc: HDC, text: &str) -> i32 {
    let mut r = RECT::default();
    let mut t: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        let old = SelectObject(dc, s.font);
        DrawTextW(dc, &mut t, &mut r, DT_CALCRECT | DT_SINGLELINE);
        SelectObject(dc, old);
    }
    r.right - r.left
}

/// Every clickable thing and where it is.
fn regions(s: &State) -> Vec<(RECT, Hit)> {
    let mut v = Vec::new();
    v.push((rect(s, W - PAD - 28, 14, 28, 28), Hit::Close));
    v.push((rect(s, W - PAD - 120, 14, 84, 28), Hit::Settings));
    if s.settings {
        for (i, hit) in [Hit::Shortcut, Hit::Startup, Hit::Admin].into_iter().enumerate() {
            v.push((rect(s, PAD, ROW_Y + i as i32 * (ROW_H + 12), W - 2 * PAD, ROW_H), hit));
        }
        return v;
    }
    if s.mons.len() > 1 {
        let n = s.mons.len() as i32;
        for i in 0..s.mons.len() {
            let x = W - PAD - 128 - (n - i as i32) * 84;
            v.push((rect(s, x, 14, 78, 28), Hit::Monitor(i)));
        }
    }
    for i in 0..LAYOUTS.len() {
        v.push((rect(s, PAD + i as i32 * (TAB_W + 10), TAB_Y, TAB_W, TAB_H), Hit::Layout(i)));
    }
    for (i, r) in slot_rects(s).into_iter().enumerate() {
        v.push((r, Hit::Slot(i)));
    }
    let dc = unsafe { GetDC(s.hwnd) };
    let mut x = px(s, PAD + 70);
    let y = px(s, SETUP_Y);
    // the name box covers the setup buttons while it's open
    let shown = if s.edit.is_invalid() { s.setups.len() } else { 0 };
    for (i, setup) in s.setups.iter().enumerate().take(shown) {
        let w = text_width(s, dc, &setup_label(i, &setup.name)) + px(s, 28);
        if x + w > px(s, W - PAD - 150) {
            break;
        }
        v.push((RECT { left: x, top: y, right: x + w, bottom: y + px(s, BTN_H) }, Hit::Setup(i)));
        x += w + px(s, 8);
    }
    unsafe { ReleaseDC(s.hwnd, dc) };
    v.push((rect(s, W - PAD - 140, SETUP_Y, 140, BTN_H), Hit::Save));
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
    let mut t: Vec<u16> = s.encode_utf16().collect();
    let mut r = *r;
    unsafe {
        let old = SelectObject(dc, font);
        SetTextColor(dc, COLORREF(color));
        DrawTextW(dc, &mut t, &mut r, flags | DT_NOPREFIX);
        SelectObject(dc, old);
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
    let one_line = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
    let li = current_layout(s);
    let r = rect(s, PAD, 14, 300, 28);
    text(dc, s.bold, TEXT, &r, if s.settings { "SnapSet settings" } else { APP }, one_line);
    let radius = px(s, 8);

    for (r, hit) in regions(s) {
        let hover = s.hover == hit;
        match hit {
            Hit::Close => {
                if hover {
                    fill(dc, &r, rgb(0xc4, 0x2b, 0x1c), radius);
                }
                text(dc, s.font, TEXT, &r, "\u{2715}", one_line | DT_CENTER);
            }
            Hit::Monitor(i) => {
                let on = i == s.mon;
                fill(
                    dc,
                    &r,
                    if on {
                        HOVER
                    } else if hover {
                        PANEL
                    } else {
                        BG
                    },
                    radius,
                );
                let label =
                    if s.mons[i].primary { format!("Screen {} \u{2605}", i + 1) } else { format!("Screen {}", i + 1) };
                text(dc, s.font, if on { TEXT } else { DIM }, &r, &label, one_line | DT_CENTER);
            }
            Hit::Layout(i) => {
                let on = i == li;
                fill(dc, &r, if hover || on { HOVER } else { PANEL }, radius);
                if on {
                    outline(dc, &r, ACCENT, radius, px(s, 2));
                }
                // tiny preview of the layout
                let pv = RECT {
                    left: r.left + px(s, 14),
                    top: r.top + px(s, 8),
                    right: r.right - px(s, 14),
                    bottom: r.top + px(s, 38),
                };
                for &f in LAYOUTS[i].slots {
                    let t = place::slot_rect(pv, f);
                    let t = RECT { left: t.left + 1, top: t.top + 1, right: t.right - 1, bottom: t.bottom - 1 };
                    fill(dc, &t, if on { ACCENT } else { DIM }, px(s, 3));
                }
                let label = RECT { left: r.left + 2, top: r.top + px(s, 42), right: r.right - 2, bottom: r.bottom - 2 };
                text(dc, s.small, if on { TEXT } else { DIM }, &label, LAYOUTS[i].name, one_line | DT_CENTER);
            }
            Hit::Slot(i) => {
                fill(dc, &r, if hover { HOVER } else { SLOT }, radius);
                if hover {
                    outline(dc, &r, ACCENT, radius, px(s, 2));
                }
                let filled = s.filled.get(i).copied().flatten();
                let win = filled.and_then(|h| s.list.iter().find(|w| w.hwnd == h)).cloned();
                match win {
                    Some(w) => {
                        let icon = s.icons.get(w.hwnd, &w.exe);
                        let size = px(s, 32);
                        let cx = (r.left + r.right) / 2;
                        let top = (r.top + r.bottom) / 2 - px(s, 34);
                        unsafe {
                            let _ =
                                DrawIconEx(dc, cx - size / 2, top, icon, size, size, 0, HBRUSH::default(), DI_NORMAL);
                        }
                        let tr = RECT {
                            left: r.left + px(s, 10),
                            top: top + size + px(s, 8),
                            right: r.right - px(s, 10),
                            bottom: r.bottom - px(s, 6),
                        };
                        text(
                            dc,
                            s.font,
                            TEXT,
                            &tr,
                            &w.title,
                            DT_CENTER | DT_WORDBREAK | DT_END_ELLIPSIS | DT_EDITCONTROL,
                        );
                    }
                    None => {
                        let label = if hover { "Click to pick a window" } else { "Empty" };
                        text(dc, s.font, DIM, &r, label, one_line | DT_CENTER);
                    }
                }
            }
            Hit::Setup(i) => {
                fill(dc, &r, if hover { HOVER } else { PANEL }, radius);
                text(dc, s.font, TEXT, &r, &setup_label(i, &s.setups[i].name), one_line | DT_CENTER);
            }
            Hit::Save => {
                if s.edit.is_invalid() {
                    fill(dc, &r, if hover { rgb(0x6c, 0xd0, 0xff) } else { ACCENT }, radius);
                    text(dc, s.font, rgb(0, 0, 0), &r, "Save as setup...", one_line | DT_CENTER);
                } else {
                    fill(dc, &r, if hover { rgb(0x6c, 0xd0, 0xff) } else { ACCENT }, radius);
                    text(dc, s.font, rgb(0, 0, 0), &r, "Save", one_line | DT_CENTER);
                }
            }
            Hit::Settings => {
                fill(dc, &r, if hover { PANEL } else { BG }, radius);
                let label = if s.settings { "\u{2190}  Back" } else { "Settings" };
                text(dc, s.font, if hover { TEXT } else { DIM }, &r, label, one_line | DT_CENTER);
            }
            Hit::Shortcut | Hit::Startup | Hit::Admin => paint_row(s, dc, r, hit, hover),
            Hit::Nothing => {}
        }
    }

    if s.settings {
        let here = if wins::we_are_admin() {
            "SnapSet is running as administrator now."
        } else {
            "SnapSet is running with normal rights now."
        };
        text(dc, s.small, DIM, &rect(s, PAD, ROW_Y + 3 * (ROW_H + 12), W - 2 * PAD, 24), here, one_line);
        let foot = rect(s, PAD, H - 44, W - 2 * PAD, 28);
        let (msg, warn) = &s.status;
        let hint = if msg.is_empty() { "Esc goes back." } else { msg.as_str() };
        text(dc, s.small, if *warn { WARN } else { DIM }, &foot, hint, one_line);
        return;
    }

    if !s.edit.is_invalid() {
        // the edit box sits inside this field
        fill(dc, &rect(s, PAD + 70, SETUP_Y, 320, BTN_H), HOVER, radius);
        outline(dc, &rect(s, PAD + 70, SETUP_Y, 320, BTN_H), ACCENT, radius, px(s, 1));
    }
    let label = rect(s, PAD, SETUP_Y, 66, BTN_H);
    text(dc, s.font, DIM, &label, "Setups", one_line);
    if s.setups.is_empty() && s.edit.is_invalid() {
        let r = rect(s, PAD + 70, SETUP_Y, 450, BTN_H);
        text(dc, s.font, DIM, &r, "Fill some slots, then save them here to restore later.", one_line);
    }
    let foot = rect(s, PAD, H - 44, W - 2 * PAD, 28);
    let (msg, warn) = &s.status;
    let hint = if msg.is_empty() {
        format!(
            "{}: click a slot to choose its window.  Keys 1-9 restore a setup, right-click one to update or delete it.  Esc closes.",
            LAYOUTS[li].name
        )
    } else {
        msg.clone()
    };
    text(dc, s.small, if *warn { WARN } else { DIM }, &foot, &hint, one_line);
}

fn paint_row(s: &State, dc: HDC, r: RECT, hit: Hit, hover: bool) {
    let radius = px(s, 8);
    fill(dc, &r, if hover { HOVER } else { PANEL }, radius);
    let (title, about) = match hit {
        Hit::Shortcut => ("Shortcut", "Opens this window from anywhere."),
        Hit::Startup => ("Start with Windows", "Puts SnapSet in the tray when you sign in."),
        _ => (
            "Run as administrator",
            "Lets SnapSet move apps that run as admin, like Task Manager. Windows asks you once.",
        ),
    };
    let left = r.left + px(s, 16);
    let right = r.right - px(s, 220);
    let t = RECT { left, top: r.top + px(s, 14), right, bottom: r.top + px(s, 36) };
    text(dc, s.font, TEXT, &t, title, DT_SINGLELINE | DT_VCENTER);
    let d = RECT { left, top: r.top + px(s, 38), right, bottom: r.top + px(s, 58) };
    text(dc, s.small, DIM, &d, about, DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
    let mid = (r.top + r.bottom) / 2;
    if hit == Hit::Shortcut {
        let b = RECT {
            left: r.right - px(s, 196),
            top: mid - px(s, 16),
            right: r.right - px(s, 16),
            bottom: mid + px(s, 16),
        };
        fill(dc, &b, if s.capturing { BG } else { SLOT }, radius);
        if s.capturing {
            outline(dc, &b, ACCENT, radius, px(s, 2));
        }
        let label = if s.capturing { "Press keys...".to_string() } else { settings::name(tray::hotkey()) };
        text(dc, s.font, TEXT, &b, &label, DT_SINGLELINE | DT_VCENTER | DT_CENTER);
        return;
    }
    let on = if hit == Hit::Startup { s.start.startup } else { s.start.admin };
    let sw =
        RECT { left: r.right - px(s, 60), top: mid - px(s, 11), right: r.right - px(s, 16), bottom: mid + px(s, 11) };
    let knob = px(s, 14);
    let kx = if on { sw.right - px(s, 4) - knob } else { sw.left + px(s, 4) };
    let k = RECT { left: kx, top: mid - knob / 2, right: kx + knob, bottom: mid + knob / 2 };
    if on {
        fill(dc, &sw, ACCENT, px(s, 22));
        fill(dc, &k, BG, knob);
    } else {
        outline(dc, &sw, DIM, px(s, 22), px(s, 1));
        fill(dc, &k, DIM, knob);
    }
}

fn set_status(s: &mut State, msg: impl Into<String>, warn: bool) {
    s.status = (msg.into(), warn);
    unsafe {
        let _ = InvalidateRect(s.hwnd, None, false);
    }
}

fn click(hit: Hit) {
    match hit {
        Hit::Close => close(),
        Hit::Monitor(i) => {
            with(|s| s.mon = i);
            refresh();
        }
        Hit::Layout(i) => {
            with(|s| {
                let dev = s.mons[s.mon].device.clone();
                CHOSEN.with(|c| c.borrow_mut().insert(dev, i));
            });
            refresh();
        }
        Hit::Slot(i) => pick_for_slot(i),
        Hit::Setup(i) => restore(i),
        Hit::Save => {
            if with(|s| s.edit.is_invalid()) == Some(true) {
                start_naming();
            } else {
                finish_naming(true);
            }
        }
        Hit::Settings => show_settings(with(|s| !s.settings) == Some(true)),
        Hit::Shortcut => start_capture(),
        Hit::Startup => {
            if let Some((startup, admin)) = with(|s| (!s.start.startup, s.start.admin)) {
                change_start(startup::State { startup, admin });
            }
        }
        Hit::Admin => {
            if let Some((startup, admin)) = with(|s| (s.start.startup, !s.start.admin)) {
                change_start(startup::State { startup, admin });
            }
        }
        Hit::Nothing => {}
    }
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
    unsafe {
        let _ = SetForegroundWindow(hwnd);
    }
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

fn start_capture() {
    let Some(tray) = with(|s| s.tray) else { return };
    // free the current shortcut so pressing it again doesn't close us
    unsafe { SendMessageW(tray, tray::WM_SET_HOTKEY, WPARAM(0), LPARAM(0)) };
    with(|s| {
        s.capturing = true;
        set_status(s, "Press the new shortcut, using Ctrl, Alt, Shift or Win with a key. Esc cancels.", false);
    });
}

/// Ends capturing. With `key`, tries it as the new shortcut; otherwise puts the old one back.
fn stop_capture(key: Option<settings::Hotkey>) {
    let Some((tray, capturing)) = with(|s| (s.tray, s.capturing)) else { return };
    if !capturing {
        return;
    }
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
        s.capturing = false;
        match key {
            Some(k) => set_status(s, format!("The shortcut is now {}.", settings::name(k)), false),
            None => set_status(s, "", false),
        }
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
        if vk == VK_ESCAPE {
            stop_capture(None);
        } else {
            with(|s| set_status(s, "Hold Ctrl, Alt, Shift or Win too, so the key still works in other apps.", true));
        }
        return;
    }
    stop_capture(Some((mods, vk.0 as u32)));
}

fn pick_for_slot(slot: usize) {
    let Some((hwnd, list, current, size)) =
        with(|s| (s.hwnd, s.list.clone(), s.filled.get(slot).copied().flatten(), px(s, 20)))
    else {
        return;
    };
    if list.is_empty() {
        return;
    }
    let mut bitmaps = Vec::new();
    let choice = unsafe {
        let menu = CreatePopupMenu().unwrap_or_default();
        for (i, w) in list.iter().enumerate() {
            let icon = with(|s| s.icons.get(w.hwnd, &w.exe)).unwrap_or_default();
            let bmp = icons::menu_bitmap(icon, size);
            bitmaps.push(bmp);
            let mut title: String = w.title.chars().take(70).collect();
            if title.len() < w.title.len() {
                title += "...";
            }
            if w.locked {
                title += "  (admin app)";
            }
            let mut label = util::wide(&format!("{title}\t{}", w.exe_name()));
            let mut state = MENU_ITEM_STATE(0);
            if Some(w.hwnd) == current {
                state |= MFS_CHECKED;
            }
            let item = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_ID | MIIM_STRING | MIIM_BITMAP | MIIM_STATE,
                fState: state,
                wID: i as u32 + 1,
                dwTypeData: PWSTR(label.as_mut_ptr()),
                hbmpItem: bmp,
                ..Default::default()
            };
            let _ = InsertMenuItemW(menu, i as u32, true, &item);
        }
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        with(|s| s.busy = true);
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None).0 as usize;
        let _ = DestroyMenu(menu);
        cmd
    };
    for b in bitmaps {
        unsafe {
            let _ = DeleteObject(b);
        }
    }
    if choice > 0 && list[choice - 1].locked {
        // Windows won't let us move it; show where to fix that
        with(|s| s.busy = false);
        show_settings(true);
        let name = list[choice - 1].exe_name().to_string();
        with(|s| {
            set_status(s, format!("{name} runs as admin. Turn on Run as administrator so SnapSet can move it."), true)
        });
        return;
    }
    if choice > 0 {
        let w = &list[choice - 1];
        let target = with(|s| {
            let m = &s.mons[s.mon];
            let li = current_layout(s);
            // stick with this layout even if another one fits the windows equally well afterwards
            CHOSEN.with(|c| c.borrow_mut().insert(m.device.clone(), li));
            (m.handle, place::slot_rect(m.work, LAYOUTS[li].slots[slot]))
        });
        if let Some((mon, rect)) = target {
            let r = place::place(w.hwnd, mon, rect);
            with(|s| match r {
                Ok(()) => s.status = (String::new(), false),
                Err(e) => set_status(s, format!("Couldn't move {}: {e}.", w.exe_name()), true),
            });
            unsafe {
                // restoring a minimized window may have taken focus from us
                let _ = SetForegroundWindow(hwnd);
            }
        }
        refresh();
    }
    with(|s| s.busy = false);
}

fn restore(i: usize) {
    let Some((tray, setup)) = with(|s| (s.tray, s.setups.get(i).cloned())) else { return };
    let Some(setup) = setup else { return };
    close();
    crate::tray::restore_in_background(tray, setup);
}

fn start_naming() {
    with(|s| {
        let n = (1..).map(|i| format!("Setup {i}")).find(|n| !s.setups.iter().any(|x| &x.name == n)).unwrap();
        let r = rect(s, PAD + 80, SETUP_Y + 7, 300, BTN_H - 14);
        unsafe {
            let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
            let Ok(edit) = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                &HSTRING::from(n.as_str()),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                s.hwnd,
                HMENU(ID_EDIT as isize as *mut _),
                hinst,
                None,
            ) else {
                return;
            };
            SendMessageW(edit, WM_SETFONT, WPARAM(s.font.0 as usize), LPARAM(1));
            SendMessageW(edit, EM_SETSEL, WPARAM(0), LPARAM(-1));
            let _ = SetFocus(edit);
            s.edit = edit;
            set_status(s, "Type a name and press Enter. Esc cancels.", false);
        }
    });
}

fn finish_naming(save: bool) {
    let Some((hwnd, edit)) = with(|s| (s.hwnd, s.edit)) else { return };
    if edit.is_invalid() {
        return;
    }
    let mut buf = [0u16; 128];
    let n = unsafe { GetWindowTextW(edit, &mut buf) } as usize;
    let name = String::from_utf16_lossy(&buf[..n]).trim().to_string();
    unsafe {
        let _ = DestroyWindow(edit);
        let _ = SetFocus(hwnd);
    }
    with(|s| {
        s.edit = HWND::default();
        s.status = (String::new(), false);
    });
    if save && !name.is_empty() {
        save_setup(&name, None);
    }
    with(|s| unsafe {
        let _ = InvalidateRect(s.hwnd, None, false);
    });
}

/// Saves what's in the slots now under `name`. `replace` is the index of a setup to overwrite.
fn save_setup(name: &str, replace: Option<usize>) {
    let Some((hwnd, mons, list)) = with(|s| (s.hwnd, s.mons.clone(), wins::list())) else { return };
    let slots = setups::capture(&mons, &layouts_for(&mons, &list), &list);
    if slots.is_empty() {
        with(|s| set_status(s, "No windows are in slots yet. Click a slot to put one there first.", true));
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

fn setup_menu(i: usize) {
    let Some((hwnd, name)) = with(|s| (s.hwnd, s.setups.get(i).map(|x| x.name.clone()))) else { return };
    let Some(name) = name else { return };
    let cmd = unsafe {
        let menu = CreatePopupMenu().unwrap_or_default();
        let _ = AppendMenuW(menu, MF_STRING, 1, w!("Restore"));
        let _ = AppendMenuW(menu, MF_STRING, 2, w!("Replace with the windows in slots now"));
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
        3 => {
            let mut all = setups::load();
            all.retain(|x| x.name != name);
            let saved = setups::save(&all);
            with(|s| {
                s.setups = all;
                match saved {
                    Ok(()) => set_status(s, format!("Deleted \"{name}\"."), false),
                    Err(e) => set_status(s, format!("Couldn't save: {e}"), true),
                }
            });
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

/// Called from the message loop before dispatch, for keys the edit box would swallow.
pub fn pre_translate(m: &MSG) -> bool {
    if m.message != WM_KEYDOWN {
        return false;
    }
    let Some(edit) = with(|s| s.edit) else { return false };
    if edit.is_invalid() || m.hwnd != edit {
        return false;
    }
    match VIRTUAL_KEY(m.wParam.0 as u16) {
        VK_RETURN => finish_naming(true),
        VK_ESCAPE => finish_naming(false),
        _ => return false,
    }
    true
}

unsafe extern "system" fn wndproc(hwnd: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut r = RECT::default();
                let _ = GetClientRect(hwnd, &mut r);
                let mem = CreateCompatibleDC(dc);
                let bmp = CreateCompatibleBitmap(dc, r.right, r.bottom);
                let old = SelectObject(mem, bmp);
                with(|s| paint(s, mem));
                let _ = BitBlt(dc, 0, 0, r.right, r.bottom, mem, 0, 0, SRCCOPY);
                SelectObject(mem, old);
                let _ = DeleteObject(bmp);
                let _ = DeleteDC(mem);
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_MOUSEMOVE => {
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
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
                let (x, y) = ((lp.0 & 0xFFFF) as i16 as i32, ((lp.0 >> 16) & 0xFFFF) as i16 as i32);
                let Some(hit) = with(|s| hit_at(s, x, y)) else { return LRESULT(0) };
                // a click anywhere else ends naming without saving
                if hit != Hit::Save {
                    finish_naming(false);
                }
                match (m, hit) {
                    (WM_RBUTTONUP, Hit::Setup(i)) => setup_menu(i),
                    (WM_LBUTTONUP, h) => click(h),
                    _ => {}
                }
                LRESULT(0)
            }
            WM_NCHITTEST => {
                // drag the window by any empty spot
                let mut pt = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
                let _ = ScreenToClient(hwnd, &mut pt);
                match with(|s| hit_at(s, pt.x, pt.y)) {
                    Some(Hit::Nothing) => LRESULT(HTCAPTION as isize),
                    _ => LRESULT(HTCLIENT as isize),
                }
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = VIRTUAL_KEY(wp.0 as u16);
                let (capturing, on_settings) = with(|s| (s.capturing, s.settings)).unwrap_or_default();
                if capturing {
                    captured_key(vk);
                } else if m == WM_SYSKEYDOWN {
                    return DefWindowProcW(hwnd, m, wp, lp);
                } else if on_settings {
                    if vk == VK_ESCAPE {
                        show_settings(false);
                    }
                } else if vk == VK_ESCAPE {
                    close();
                } else if (0x31..=0x39).contains(&vk.0) || (VK_NUMPAD1.0..=VK_NUMPAD9.0).contains(&vk.0) {
                    let i = if vk.0 >= VK_NUMPAD1.0 { vk.0 - VK_NUMPAD1.0 } else { vk.0 - 0x31 } as usize;
                    if with(|s| i < s.setups.len()) == Some(true) {
                        restore(i);
                    }
                }
                LRESULT(0)
            }
            // Alt+letter would beep with no menu to open
            WM_SYSCHAR if with(|s| s.capturing) == Some(true) => LRESULT(0),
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
            WM_CTLCOLOREDIT => {
                let dc = HDC(wp.0 as *mut _);
                SetTextColor(dc, COLORREF(TEXT));
                SetBkColor(dc, COLORREF(HOVER));
                static BRUSH: std::sync::OnceLock<isize> = std::sync::OnceLock::new();
                LRESULT(*BRUSH.get_or_init(|| CreateSolidBrush(COLORREF(HOVER)).0 as isize))
            }
            WM_CLOSE => {
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                stop_capture(None);
                let st = STATE.with(|s| s.borrow_mut().take());
                if let Some(s) = st {
                    for f in [s.font, s.bold, s.small] {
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
