//! The windows you could put in a slot, filtered the way Alt+Tab does it.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PWSTR;

const SKIP_CLASSES: [&str; 5] =
    ["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd", "Windows.UI.Core.CoreWindow"];

#[derive(Clone)]
pub struct Win {
    pub hwnd: HWND,
    pub title: String,
    pub class: String,
    pub exe: String,
    /// runs as admin while we don't, so Windows won't let us move it
    pub locked: bool,
    pub minimized: bool,
}

impl Win {
    pub fn exe_name(&self) -> &str {
        self.exe.rsplit('\\').next().unwrap_or(&self.exe)
    }
}

/// Top-level windows in Z order, topmost first.
pub fn list() -> Vec<Win> {
    let mut hwnds: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(collect), LPARAM(&mut hwnds as *mut _ as isize));
    }
    let me = unsafe { GetCurrentProcessId() };
    let admin = pid_elevated(me);
    hwnds.into_iter().filter_map(|h| info(h, me, admin)).collect()
}

unsafe extern "system" fn collect(hwnd: HWND, lp: LPARAM) -> BOOL {
    let v = unsafe { &mut *(lp.0 as *mut Vec<HWND>) };
    v.push(hwnd);
    TRUE
}

fn info(hwnd: HWND, me: u32, admin: bool) -> Option<Win> {
    unsafe {
        if !IsWindowVisible(hwnd).as_bool() || cloaked(hwnd) {
            return None;
        }
        let ex = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
        let app = ex.contains(WS_EX_APPWINDOW);
        let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        if !app && (ex.contains(WS_EX_TOOLWINDOW) || ex.contains(WS_EX_NOACTIVATE) || owned) {
            return None;
        }
        let title = text(hwnd);
        if title.is_empty() {
            return None;
        }
        let class = class_name(hwnd);
        if SKIP_CLASSES.contains(&class.as_str()) {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == me {
            return None;
        }
        let exe = if class == "ApplicationFrameWindow" { uwp_exe(hwnd, pid) } else { None }
            .unwrap_or_else(|| process_exe(pid));
        let locked = !admin && pid_elevated(pid);
        Some(Win { hwnd, title, class, exe, locked, minimized: IsIconic(hwnd).as_bool() })
    }
}

pub fn cloaked(hwnd: HWND) -> bool {
    let mut v = 0u32;
    unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, &mut v as *mut _ as *mut _, 4) }.is_ok() && v != 0
}

pub fn text(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    // GetWindowTextW sends WM_GETTEXT, which waits forever on a hung window
    if unsafe { IsHungAppWindow(hwnd) }.as_bool() {
        let n = unsafe { InternalGetWindowText(hwnd, &mut buf) } as usize;
        return String::from_utf16_lossy(&buf[..n]);
    }
    let n = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

pub fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

pub fn process_exe(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok();
        let _ = CloseHandle(h);
        if ok { String::from_utf16_lossy(&buf[..len as usize]) } else { String::new() }
    }
}

pub fn we_are_admin() -> bool {
    pid_elevated(unsafe { GetCurrentProcessId() })
}

fn pid_elevated(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut tok = HANDLE::default();
        let mut elevated = false;
        if OpenProcessToken(h, TOKEN_QUERY, &mut tok).is_ok() {
            let mut el = TOKEN_ELEVATION::default();
            let mut len = 0;
            if GetTokenInformation(
                tok,
                TokenElevation,
                Some(&mut el as *mut _ as *mut _),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut len,
            )
            .is_ok()
            {
                elevated = el.TokenIsElevated != 0;
            }
            let _ = CloseHandle(tok);
        }
        let _ = CloseHandle(h);
        elevated
    }
}

/// Store apps live in ApplicationFrameHost's frame; the real app owns a child window.
fn uwp_exe(frame: HWND, frame_pid: u32) -> Option<String> {
    let mut found = (frame_pid, 0u32);
    unsafe {
        let _ = EnumChildWindows(frame, Some(child_pid), LPARAM(&mut found as *mut _ as isize));
    }
    (found.1 != 0).then(|| process_exe(found.1)).filter(|s| !s.is_empty())
}

unsafe extern "system" fn child_pid(hwnd: HWND, lp: LPARAM) -> BOOL {
    let found = unsafe { &mut *(lp.0 as *mut (u32, u32)) };
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid != found.0 {
        found.1 = pid;
        return FALSE;
    }
    TRUE
}

/// The visible frame, without the invisible resize borders.
pub fn frame(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        if DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, &mut r as *mut _ as *mut _, 16).is_err() {
            let _ = GetWindowRect(hwnd, &mut r);
        }
    }
    r
}

pub fn resizable(hwnd: HWND) -> bool {
    let style = WINDOW_STYLE(unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32);
    style.contains(WS_THICKFRAME)
}
