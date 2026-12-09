use windows::Win32::Foundation::HWND;
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::*;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONINFORMATION, MB_OK, MESSAGEBOX_STYLE, MessageBoxW};
use windows::core::HSTRING;

pub const APP: &str = "SnapSet";

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn exe_path() -> String {
    let mut buf = vec![0u16; 1024];
    let n = unsafe { GetModuleFileNameW(None, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// Quotes an argument, doubling trailing backslashes.
pub fn quote(arg: &str) -> String {
    let trailing = arg.len() - arg.trim_end_matches('\\').len();
    format!("\"{}{}\"", arg, "\\".repeat(trailing))
}

pub fn msg(hwnd: Option<HWND>, text: &str, style: MESSAGEBOX_STYLE) -> i32 {
    unsafe { MessageBoxW(hwnd.unwrap_or_default(), &HSTRING::from(text), &HSTRING::from(APP), style).0 }
}
pub fn info(hwnd: Option<HWND>, text: &str) {
    msg(hwnd, text, MB_OK | MB_ICONINFORMATION);
}

pub fn reg_get_str(sub: &str, name: &str) -> Option<String> {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(sub), 0, KEY_READ, &mut key).is_err() {
            return None;
        }
        let name = HSTRING::from(name);
        let mut buf = [0u16; 1024];
        let mut len = (buf.len() * 2) as u32;
        let ok = RegGetValueW(key, None, &name, RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut len))
            .is_ok();
        let _ = RegCloseKey(key);
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        ok.then(|| String::from_utf16_lossy(&buf[..end]))
    }
}

pub fn reg_set_str(sub: &str, name: &str, value: &str) -> bool {
    unsafe {
        let mut key = HKEY::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(sub),
            0,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
        .is_err()
        {
            return false;
        }
        let data = wide(value);
        let bytes = std::slice::from_raw_parts(data.as_ptr() as *const u8, data.len() * 2);
        let ok = RegSetValueExW(key, &HSTRING::from(name), 0, REG_SZ, Some(bytes)).is_ok();
        let _ = RegCloseKey(key);
        ok
    }
}

pub fn reg_delete_value(sub: &str, name: &str) {
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &HSTRING::from(sub), 0, KEY_SET_VALUE, &mut key).is_ok() {
            let _ = RegDeleteValueW(key, &HSTRING::from(name));
            let _ = RegCloseKey(key);
        }
    }
}

/// Turns this process's menus dark, like Desktop+. Uses the uxtheme entries Windows 10 and 11 keep at ordinals 135 and 136; if they are missing, the menus stay light.
pub fn dark_menus() {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::core::{PCSTR, w};
    unsafe {
        let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) else { return };
        if let Some(set) = GetProcAddress(ux, PCSTR(135 as *const u8)) {
            let set: extern "system" fn(i32) -> i32 = std::mem::transmute(set);
            set(2); // ForceDark
        }
        if let Some(flush) = GetProcAddress(ux, PCSTR(136 as *const u8)) {
            let flush: extern "system" fn() = std::mem::transmute(flush);
            flush();
        }
    }
}
