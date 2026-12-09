//! Tray icon, the shortcut, and restoring setups in the background.

use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::ProcessStatus::EmptyWorkingSet;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, WaitForSingleObject};
use windows::Win32::UI::Input::KeyboardAndMouse::{HOT_KEY_MODIFIERS, MOD_NOREPEAT, RegisterHotKey, UnregisterHotKey};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};

use crate::binds::{self, Bind, Target};
use crate::layouts;
use crate::picker;
use crate::place;
use crate::settings::{self, Hotkey};
use crate::setups::{self, Setup};
use crate::{startup, wins};

const WM_TRAYICON: u32 = WM_APP + 1;
/// lParam is a Box<(String, setups::RestoreReport)>
const WM_RESTORED: u32 = WM_APP + 2;
/// wParam is the modifiers, lParam the key; 0 for both turns the shortcut off for now.
/// Returns 1 if the new shortcut works.
pub const WM_SET_HOTKEY: u32 = WM_APP + 3;
/// wParam 0 turns the keys of setups and layouts off for now, 1 reloads and turns them on.
pub const WM_SET_BINDS: u32 = WM_APP + 4;
/// wParam is the modifiers, lParam the key. Returns 1 if nothing else has that combination.
pub const WM_PROBE_KEY: u32 = WM_APP + 5;
const HOTKEY: i32 = 1;
const PROBE: i32 = 2;
/// ids of the keys for setups and layouts count up from here
const BIND_BASE: i32 = 100;

const ID_OPEN: u32 = 1;
const ID_SETTINGS: u32 = 2;
const ID_EXIT: u32 = 9;
const ID_SETUP: u32 = 100;

static TASKBAR_CREATED: std::sync::OnceLock<u32> = std::sync::OnceLock::new();

thread_local! {
    static HOTKEY_NOW: std::cell::Cell<Hotkey> = const { std::cell::Cell::new(settings::DEFAULT_HOTKEY) };
    /// the keys currently registered for setups and layouts, by id offset
    static BINDS: std::cell::RefCell<Vec<Bind>> = const { std::cell::RefCell::new(Vec::new()) };
}

pub fn hotkey() -> Hotkey {
    HOTKEY_NOW.with(|h| h.get())
}

fn register(hwnd: HWND, (mods, vk): Hotkey) -> bool {
    unsafe {
        let _ = UnregisterHotKey(hwnd, HOTKEY);
        mods != 0 && RegisterHotKey(hwnd, HOTKEY, HOT_KEY_MODIFIERS(mods) | MOD_NOREPEAT, vk).is_ok()
    }
}

/// Turns off the keys of setups and layouts, then registers what's saved if `on`.
fn register_binds(hwnd: HWND, on: bool) {
    BINDS.with(|b| {
        let mut b = b.borrow_mut();
        for i in 0..b.len() {
            unsafe {
                let _ = UnregisterHotKey(hwnd, BIND_BASE + i as i32);
            }
        }
        *b = if on { binds::load() } else { Vec::new() };
        for (i, bind) in b.iter().enumerate() {
            unsafe {
                let _ = RegisterHotKey(
                    hwnd,
                    BIND_BASE + i as i32,
                    HOT_KEY_MODIFIERS(bind.key.0) | MOD_NOREPEAT,
                    bind.key.1,
                );
            }
        }
    });
}

/// A key for a setup or layout was pressed.
fn fire(hwnd: HWND, i: usize) {
    let Some(target) = BINDS.with(|b| b.borrow().get(i).map(|b| b.target.clone())) else { return };
    match target {
        Target::Setup(name) => {
            if let Some(s) = setups::load().into_iter().find(|s| s.name == name) {
                restore_in_background(hwnd, s);
            }
        }
        Target::Layout(id) => {
            let all = layouts::all();
            if let Some(l) = layouts::find(&all, &id).map(|i| &all[i]) && place::tile(l) == 0 {
                notify(hwnd, &l.name, "No windows on this screen to arrange.");
            }
        }
    }
    trim();
}

pub fn run() {
    // with admin turned on, a normal launch hands over to the admin copy
    if !wins::we_are_admin() && startup::state().admin && startup::run_now() {
        return;
    }
    unsafe {
        // After a restart the new copy starts before the old one has quit, so wait for it.
        // A real second copy gives up after 5 s.
        let mut tries = 0;
        let mutex = loop {
            match CreateMutexW(None, true, w!("Local\\SnapSet.Tray")) {
                Ok(m) => break m,
                // an admin copy owns it and we may not open it; it's gone once that copy quits
                Err(_) if tries < 50 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Err(_) => return,
            }
        };
        if GetLastError() == ERROR_ALREADY_EXISTS && WaitForSingleObject(mutex, 5000) == WAIT_TIMEOUT {
            return;
        }
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap_or_default().into();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: w!("SnapSetTray"),
            ..Default::default()
        };
        RegisterClassW(&wc);
        // not message-only, the menu needs a real window to take focus
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("SnapSetTray"),
            w!("SnapSet"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            HWND::default(),
            HMENU::default(),
            hinst,
            None,
        ) else {
            return;
        };
        let taskbar_created = *TASKBAR_CREATED.get_or_init(|| RegisterWindowMessageW(w!("TaskbarCreated")));
        // as admin, Windows drops messages from Explorer unless they're allowed
        for m in [WM_TRAYICON, taskbar_created] {
            let _ = ChangeWindowMessageFilterEx(hwnd, m, MSGFLT_ALLOW, None);
        }
        let key = settings::load_hotkey();
        HOTKEY_NOW.with(|h| h.set(key));
        add_icon(hwnd);
        if !register(hwnd, key) {
            let name = settings::name(key);
            notify(
                hwnd,
                &format!("{name} is taken"),
                "Another app already uses that shortcut. Pick another one in Settings.",
            );
        }
        register_binds(hwnd, true);
        trim();
        let mut m = MSG::default();
        while GetMessageW(&mut m, HWND::default(), 0, 0).into() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        remove_icon(hwnd);
    }
}

fn icon_data(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW { cbSize: size_of::<NOTIFYICONDATAW>() as u32, hWnd: hwnd, uID: 1, ..Default::default() }
}

fn copy(dst: &mut [u16], s: &str) {
    let max = dst.len() - 1;
    for (d, c) in dst.iter_mut().zip(s.encode_utf16().take(max)) {
        *d = c;
    }
}

fn add_icon(hwnd: HWND) {
    let mut nid = icon_data(hwnd);
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAYICON;
    nid.hIcon = crate::icons::app_icon(unsafe { GetSystemMetrics(SM_CXSMICON) });
    copy(&mut nid.szTip, &tooltip());
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        let _ = DestroyIcon(nid.hIcon);
    }
}

fn tooltip() -> String {
    let key = settings::name(hotkey());
    if wins::we_are_admin() { format!("SnapSet, admin ({key})") } else { format!("SnapSet ({key})") }
}

fn remove_icon(hwnd: HWND) {
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &icon_data(hwnd));
    }
}

fn notify(hwnd: HWND, title: &str, text: &str) {
    let mut nid = icon_data(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_INFO;
    copy(&mut nid.szInfoTitle, title);
    copy(&mut nid.szInfo, text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

pub fn trim() {
    unsafe {
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
}

/// Hands over to a new copy: the admin task, or a normal launch through Explorer
/// (which never passes our admin rights on). The new copy waits for us to quit.
pub fn restart(hwnd: HWND, admin: bool) {
    let started = if admin {
        startup::run_now()
    } else {
        std::process::Command::new("explorer.exe").arg(crate::util::exe_path()).spawn().is_ok()
    };
    if started {
        remove_icon(hwnd);
        unsafe { PostQuitMessage(0) };
    }
}

/// Restores a setup on a worker thread; the tray hears back when it's done.
pub fn restore_in_background(tray: HWND, setup: Setup) {
    let tray = tray.0 as isize;
    std::thread::spawn(move || {
        let report = setups::restore(&setup);
        let boxed = Box::new((setup.name, report));
        let ptr = Box::into_raw(boxed);
        unsafe {
            if PostMessageW(HWND(tray as *mut _), WM_RESTORED, WPARAM(0), LPARAM(ptr as isize)).is_err() {
                drop(Box::from_raw(ptr));
            }
        }
    });
}

fn restored(hwnd: HWND, name: &str, r: &setups::RestoreReport) {
    if !r.problems.is_empty() {
        let mut text = format!("Placed {} window{}.", r.placed, if r.placed == 1 { "" } else { "s" });
        for p in &r.problems {
            let mut c = p.chars();
            let first: String = c.next().map(|f| f.to_uppercase().collect()).unwrap_or_default();
            text += &format!("\n{first}{}.", c.as_str());
        }
        notify(hwnd, name, &text);
    }
    trim();
}

fn show_menu(hwnd: HWND) {
    let all = setups::load();
    unsafe {
        let menu = CreatePopupMenu().unwrap_or_default();
        let open = format!("Open picker\t{}", settings::name(hotkey()));
        let _ = AppendMenuW(menu, MF_STRING | MF_DEFAULT, ID_OPEN as usize, &HSTRING::from(open));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        if all.is_empty() {
            let _ = AppendMenuW(menu, MF_GRAYED, 0, w!("No setups saved yet"));
        }
        for (i, s) in all.iter().enumerate().take(50) {
            let label = format!("Restore \"{}\"", s.name.replace('&', "&&"));
            let _ = AppendMenuW(menu, MF_STRING, ID_SETUP as usize + i, &HSTRING::from(label));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, ID_SETTINGS as usize, w!("Settings..."));
        let _ = AppendMenuW(menu, MF_STRING, ID_EXIT as usize, w!("Exit"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let cmd =
            TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, None).0 as u32;
        let _ = DestroyMenu(menu);
        match cmd {
            ID_OPEN => picker::toggle(hwnd),
            ID_SETTINGS => picker::open_settings(hwnd),
            ID_EXIT => PostQuitMessage(0),
            c if c >= ID_SETUP => {
                if let Some(s) = all.get((c - ID_SETUP) as usize) {
                    restore_in_background(hwnd, s.clone());
                }
            }
            _ => {}
        }
        trim();
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let taskbar_created = *TASKBAR_CREATED.get_or_init(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });
    unsafe {
        match m {
            WM_TRAYICON => match (lp.0 & 0xFFFF) as u32 {
                WM_LBUTTONUP => picker::toggle(hwnd),
                WM_RBUTTONUP => {
                    picker::close();
                    show_menu(hwnd);
                }
                _ => {}
            },
            WM_HOTKEY if wp.0 == HOTKEY as usize => picker::toggle(hwnd),
            WM_HOTKEY if wp.0 >= BIND_BASE as usize => fire(hwnd, wp.0 - BIND_BASE as usize),
            WM_SET_BINDS => register_binds(hwnd, wp.0 == 1),
            WM_PROBE_KEY => {
                let free = RegisterHotKey(hwnd, PROBE, HOT_KEY_MODIFIERS(wp.0 as u32), lp.0 as u32).is_ok();
                let _ = UnregisterHotKey(hwnd, PROBE);
                return LRESULT(free as isize);
            }
            WM_SET_HOTKEY => {
                let key = (wp.0 as u32, lp.0 as u32);
                // on failure nothing stays registered; the picker puts the old one back when it's done
                if !register(hwnd, key) {
                    return LRESULT(0);
                }
                if key != hotkey() {
                    HOTKEY_NOW.with(|h| h.set(key));
                    let _ = settings::save_hotkey(key);
                    let mut nid = icon_data(hwnd);
                    nid.uFlags = NIF_TIP;
                    copy(&mut nid.szTip, &tooltip());
                    let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
                }
                return LRESULT(1);
            }
            WM_RESTORED => {
                let b = Box::from_raw(lp.0 as *mut (String, setups::RestoreReport));
                restored(hwnd, &b.0, &b.1);
            }
            _ if m == taskbar_created => add_icon(hwnd),
            _ => return DefWindowProcW(hwnd, m, wp, lp),
        }
        LRESULT(0)
    }
}
