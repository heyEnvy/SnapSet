//! Monitors, the built-in layouts, and moving a window into a slot.

use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::wins;

#[derive(Clone)]
pub struct Monitor {
    pub handle: HMONITOR,
    /// like \\.\DISPLAY1, used to find the same screen again
    pub device: String,
    pub work: RECT,
    pub full: RECT,
    pub primary: bool,
    pub dpi: u32,
}

/// Sorted left to right, then top to bottom.
pub fn monitors() -> Vec<Monitor> {
    let mut v: Vec<Monitor> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(HDC::default(), None, Some(add_monitor), LPARAM(&mut v as *mut _ as isize));
    }
    v.sort_by_key(|m| (m.full.left, m.full.top));
    v
}

unsafe extern "system" fn add_monitor(h: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
    let v = unsafe { &mut *(lp.0 as *mut Vec<Monitor>) };
    if let Some(m) = monitor_info(h) {
        v.push(m);
    }
    TRUE
}

pub fn monitor_info(h: HMONITOR) -> Option<Monitor> {
    let mut mi = MONITORINFOEXW::default();
    mi.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    unsafe {
        if !GetMonitorInfoW(h, &mut mi.monitorInfo).as_bool() {
            return None;
        }
        let (mut dx, mut dy) = (96, 96);
        let _ = GetDpiForMonitor(h, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let end = mi.szDevice.iter().position(|&c| c == 0).unwrap_or(mi.szDevice.len());
        Some(Monitor {
            handle: h,
            device: String::from_utf16_lossy(&mi.szDevice[..end]),
            work: mi.monitorInfo.rcWork,
            full: mi.monitorInfo.rcMonitor,
            primary: mi.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
            dpi: dx,
        })
    }
}

pub fn monitor_at_cursor() -> Option<Monitor> {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
        monitor_info(MonitorFromPoint(pt, MONITOR_DEFAULTTOPRIMARY))
    }
}

/// x, y, width, height as fractions of the work area
pub type Frac = (f32, f32, f32, f32);

pub struct Layout {
    pub id: &'static str,
    pub name: &'static str,
    pub slots: &'static [Frac],
}

const T: f32 = 1.0 / 3.0;

pub const LAYOUTS: &[Layout] = &[
    Layout { id: "halves", name: "Halves", slots: &[(0.0, 0.0, 0.5, 1.0), (0.5, 0.0, 0.5, 1.0)] },
    Layout { id: "thirds", name: "Thirds", slots: &[(0.0, 0.0, T, 1.0), (T, 0.0, T, 1.0), (2.0 * T, 0.0, T, 1.0)] },
    Layout { id: "wide-left", name: "Big + small", slots: &[(0.0, 0.0, 2.0 * T, 1.0), (2.0 * T, 0.0, T, 1.0)] },
    Layout {
        id: "main-stack",
        name: "Main + stack",
        slots: &[(0.0, 0.0, 0.5, 1.0), (0.5, 0.0, 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)],
    },
    Layout {
        id: "grid",
        name: "Grid",
        slots: &[(0.0, 0.0, 0.5, 0.5), (0.5, 0.0, 0.5, 0.5), (0.0, 0.5, 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)],
    },
    Layout {
        id: "center",
        name: "Center focus",
        slots: &[(0.0, 0.0, 0.25, 1.0), (0.25, 0.0, 0.5, 1.0), (0.75, 0.0, 0.25, 1.0)],
    },
    Layout { id: "rows", name: "Top + bottom", slots: &[(0.0, 0.0, 1.0, 0.5), (0.0, 0.5, 1.0, 0.5)] },
    Layout { id: "full", name: "Full screen", slots: &[(0.0, 0.0, 1.0, 1.0)] },
];

pub fn layout(id: &str) -> Option<usize> {
    LAYOUTS.iter().position(|l| l.id == id)
}

/// Pixel rect of a slot. Neighbouring slots share their edges exactly.
pub fn slot_rect(work: RECT, f: Frac) -> RECT {
    let w = (work.right - work.left) as f32;
    let h = (work.bottom - work.top) as f32;
    let x = |fx: f32| work.left + (w * fx).round() as i32;
    let y = |fy: f32| work.top + (h * fy).round() as i32;
    RECT { left: x(f.0), top: y(f.1), right: x(f.0 + f.2), bottom: y(f.1 + f.3) }
}

/// How far the frame can be off and still count as sitting in the slot.
pub fn tolerance(dpi: u32) -> i32 {
    (12 * dpi / 96) as i32
}

pub fn fits(frame: RECT, slot: RECT, tol: i32, resizable: bool) -> bool {
    let close = |a: i32, b: i32| (a - b).abs() <= tol;
    if resizable {
        return close(frame.left, slot.left)
            && close(frame.top, slot.top)
            && close(frame.right, slot.right)
            && close(frame.bottom, slot.bottom);
    }
    // fixed-size windows get centered in the slot
    close((frame.left + frame.right) / 2, (slot.left + slot.right) / 2)
        && close((frame.top + frame.bottom) / 2, (slot.top + slot.bottom) / 2)
}

#[derive(Debug)]
pub enum PlaceError {
    Gone,
    Hung,
    Admin,
}

impl std::fmt::Display for PlaceError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            PlaceError::Gone => "the window was closed",
            PlaceError::Hung => "the app isn't responding",
            PlaceError::Admin => "it runs as administrator, so Windows won't let SnapSet move it",
        })
    }
}

/// Moves and resizes `hwnd` so its visible frame covers `target` on monitor `mon`.
pub fn place(hwnd: HWND, mon: HMONITOR, target: RECT) -> Result<(), PlaceError> {
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return Err(PlaceError::Gone);
        }
        if IsHungAppWindow(hwnd).as_bool() {
            return Err(PlaceError::Hung);
        }
        // moving to a monitor with another DPI makes the app rescale itself a bit later
        let mut recheck = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) != mon;
        if IsIconic(hwnd).as_bool() || IsZoomed(hwnd).as_bool() {
            let _ = ShowWindowAsync(hwnd, SW_RESTORE);
            // wait for the restore animation to finish moving it
            settle(hwnd, Duration::from_millis(600), || false);
            recheck = true;
        }
        let resizable = wins::resizable(hwnd);
        // A second pass is needed when the window changes DPI on the way: its borders
        // and sometimes its own size change once it lands on the new monitor.
        for _ in 0..3 {
            let mut outer = RECT::default();
            let _ = GetWindowRect(hwnd, &mut outer);
            let fr = wins::frame(hwnd);
            let (bl, bt, br, bb) =
                (fr.left - outer.left, fr.top - outer.top, outer.right - fr.right, outer.bottom - fr.bottom);
            let want = if resizable {
                target
            } else {
                let (w, h) = (fr.right - fr.left, fr.bottom - fr.top);
                let x = (target.left + target.right - w) / 2;
                let y = (target.top + target.bottom - h) / 2;
                RECT { left: x, top: y, right: x + w, bottom: y + h }
            };
            let flags = SWP_NOACTIVATE
                | SWP_NOOWNERZORDER
                | SWP_ASYNCWINDOWPOS
                | if resizable { SET_WINDOW_POS_FLAGS(0) } else { SWP_NOSIZE };
            if SetWindowPos(
                hwnd,
                HWND_TOP,
                want.left - bl,
                want.top - bt,
                want.right - want.left + bl + br,
                want.bottom - want.top + bt + bb,
                flags,
            )
            .is_err()
            {
                return Err(if IsWindow(hwnd).as_bool() { PlaceError::Admin } else { PlaceError::Gone });
            }
            let done =
                || MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) == mon && fits(wins::frame(hwnd), want, 1, true);
            settle(hwnd, Duration::from_millis(500), done);
            if done() && recheck {
                sleep(Duration::from_millis(150));
            }
            if done() {
                return Ok(());
            }
        }
        // still off, usually because the app has a minimum size bigger than the slot
        Ok(())
    }
}

/// Waits for `done`, or for the window to stop moving, or for `max` to run out.
fn settle(hwnd: HWND, max: Duration, done: impl Fn() -> bool) {
    let start = Instant::now();
    let mut last = RECT::default();
    let mut same = 0;
    while start.elapsed() < max {
        sleep(Duration::from_millis(15));
        if done() {
            return;
        }
        let mut r = RECT::default();
        unsafe {
            let _ = GetWindowRect(hwnd, &mut r);
        }
        if r == last {
            same += 1;
            // the async move may not have started yet, so don't trust early quiet
            if same >= 4 && start.elapsed() > Duration::from_millis(120) {
                return;
            }
        } else {
            same = 0;
            last = r;
        }
    }
}
