//! Window icons, menu bitmaps, and SnapSet's own icon.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::UI::Shell::{SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGetFileInfoW};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::HSTRING;

/// Icons for one picker session. Only the ones loaded from exe files are ours to free.
#[derive(Default)]
pub struct Cache {
    known: Vec<(isize, HICON)>,
    owned: Vec<HICON>,
}

impl Cache {
    pub fn get(&mut self, hwnd: HWND, exe: &str) -> HICON {
        if let Some(&(_, i)) = self.known.iter().find(|k| k.0 == hwnd.0 as isize) {
            return i;
        }
        let icon = window_icon(hwnd).unwrap_or_else(|| {
            let i = exe_icon(exe);
            if !i.is_invalid() {
                self.owned.push(i);
            }
            i
        });
        self.known.push((hwnd.0 as isize, icon));
        icon
    }
}

impl Drop for Cache {
    fn drop(&mut self) {
        for i in self.owned.drain(..) {
            unsafe {
                let _ = DestroyIcon(i);
            }
        }
    }
}

fn window_icon(hwnd: HWND) -> Option<HICON> {
    for kind in [ICON_BIG, ICON_SMALL2] {
        let mut r = 0usize;
        // a hung app would freeze us here without the timeout
        let ok = unsafe {
            SendMessageTimeoutW(hwnd, WM_GETICON, WPARAM(kind as usize), LPARAM(0), SMTO_ABORTIFHUNG, 100, Some(&mut r))
        };
        if ok.0 != 0 && r != 0 {
            return Some(HICON(r as *mut _));
        }
    }
    for idx in [GCLP_HICON, GCLP_HICONSM] {
        let r = unsafe { GetClassLongPtrW(hwnd, idx) };
        if r != 0 {
            return Some(HICON(r as *mut _));
        }
    }
    None
}

fn exe_icon(exe: &str) -> HICON {
    let mut sfi = SHFILEINFOW::default();
    unsafe {
        SHGetFileInfoW(
            &HSTRING::from(exe),
            FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut sfi),
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        );
    }
    sfi.hIcon
}

/// 32-bit DIB section, top-down. Returns the bitmap and its pixels.
fn dib(size: i32) -> (HBITMAP, *mut u32) {
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    let bmp = unsafe { CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits, HANDLE::default(), 0) }
        .unwrap_or_default();
    (bmp, bits as *mut u32)
}

/// Premultiplied ARGB bitmap of an icon, for menu items. Drawing it once on black and
/// once on white gives the alpha for any icon, with or without its own alpha channel.
pub fn menu_bitmap(icon: HICON, size: i32) -> HBITMAP {
    if icon.is_invalid() {
        return HBITMAP::default();
    }
    unsafe {
        let dc = CreateCompatibleDC(HDC::default());
        let (black, pb) = dib(size);
        let (white, pw) = dib(size);
        if black.is_invalid() || white.is_invalid() {
            let _ = DeleteDC(dc);
            return HBITMAP::default();
        }
        let n = (size * size) as usize;
        let pb = std::slice::from_raw_parts_mut(pb, n);
        let pw = std::slice::from_raw_parts_mut(pw, n);
        pw.fill(0x00FF_FFFF);
        for bmp in [black, white] {
            let old = SelectObject(dc, bmp);
            let _ = DrawIconEx(dc, 0, 0, icon, size, size, 0, HBRUSH::default(), DI_NORMAL);
            SelectObject(dc, old);
        }
        let _ = GdiFlush();
        for (b, w) in pb.iter_mut().zip(pw.iter()) {
            let (bg, wg) = ((*b >> 8) & 0xFF, (*w >> 8) & 0xFF);
            let alpha = 255 - (wg.saturating_sub(bg)).min(255);
            *b = (alpha << 24) | (*b & 0x00FF_FFFF);
        }
        let _ = DeleteObject(white);
        let _ = DeleteDC(dc);
        black
    }
}

/// The app icon: a big tile and two small ones, like the "Main + stack" layout.
pub fn app_icon(size: i32) -> HICON {
    let (color, px) = dib(size);
    if color.is_invalid() {
        return HICON::default();
    }
    let px = unsafe { std::slice::from_raw_parts_mut(px, (size * size) as usize) };
    let s = size as f32;
    let gap = (s / 16.0).max(1.0);
    let edge = (s / 16.0).round();
    let mid = (s / 2.0).round();
    // (left, top, right, bottom, color) in pixels; colors are opaque so no premultiplying
    let tiles = [
        (edge, edge + s / 16.0, mid - gap / 2.0, s - edge - s / 16.0, 0xFF4C_C2FFu32),
        (mid + gap / 2.0, edge + s / 16.0, s - edge, mid - gap / 2.0, 0xFFE8_E8E8),
        (mid + gap / 2.0, mid + gap / 2.0, s - edge, s - edge - s / 16.0, 0xFFE8_E8E8),
    ];
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            px[(y * size + x) as usize] =
                tiles.iter().find(|t| fx >= t.0 && fx < t.2 && fy >= t.1 && fy < t.3).map_or(0, |t| t.4);
        }
    }
    unsafe {
        let mask = CreateBitmap(size, size, 1, 1, None);
        let info = ICONINFO { fIcon: TRUE, hbmMask: mask, hbmColor: color, ..Default::default() };
        let icon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(mask);
        let _ = DeleteObject(color);
        icon
    }
}
