//! The shortcut, saved to %APPDATA%\SnapSet\settings.txt as `hotkey <modifiers> <key>`.

use windows::Win32::UI::Input::KeyboardAndMouse::*;

/// Modifier bits as RegisterHotKey takes them, and a virtual key code.
pub type Hotkey = (u32, u32);

pub const DEFAULT_HOTKEY: Hotkey = (MOD_WIN.0 | MOD_ALT.0, 'Z' as u32);

fn file() -> std::path::PathBuf {
    crate::setups::data_dir().join("settings.txt")
}

pub fn load_hotkey() -> Hotkey {
    let text = std::fs::read_to_string(file()).unwrap_or_default();
    text.lines()
        .find_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            match f.as_slice() {
                ["hotkey", m, k] => Some((m.parse().ok()?, k.parse().ok()?)),
                _ => None,
            }
        })
        .unwrap_or(DEFAULT_HOTKEY)
}

pub fn save_hotkey(k: Hotkey) -> std::io::Result<()> {
    std::fs::create_dir_all(crate::setups::data_dir())?;
    std::fs::write(file(), format!("hotkey\t{}\t{}\n", k.0, k.1))
}

/// Like "Win+Alt+Z".
pub fn name((mods, vk): Hotkey) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (bit, label) in [(MOD_WIN, "Win"), (MOD_CONTROL, "Ctrl"), (MOD_ALT, "Alt"), (MOD_SHIFT, "Shift")] {
        if mods & bit.0 != 0 {
            parts.push(label.into());
        }
    }
    parts.push(key_name(vk));
    parts.join("+")
}

fn key_name(vk: u32) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk).unwrap().to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x6F),
        _ => {
            let mut scan = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_VSC) } << 16;
            // arrows and the Insert/Home/PageUp block would read as numpad keys without this
            if matches!(
                VIRTUAL_KEY(vk as u16),
                VK_LEFT | VK_UP | VK_RIGHT | VK_DOWN | VK_PRIOR | VK_NEXT | VK_END | VK_HOME | VK_INSERT | VK_DELETE
            ) {
                scan |= 1 << 24;
            }
            let mut buf = [0u16; 32];
            let n = unsafe { GetKeyNameTextW(scan as i32, &mut buf) } as usize;
            if n > 0 { String::from_utf16_lossy(&buf[..n]) } else { format!("key {vk}") }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(name(DEFAULT_HOTKEY), "Win+Alt+Z");
        assert_eq!(name((MOD_CONTROL.0 | MOD_SHIFT.0, 0x70 + 11)), "Ctrl+Shift+F12");
    }
}
