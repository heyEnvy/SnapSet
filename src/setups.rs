//! Named setups: which window goes in which slot, saved to %APPDATA%\SnapSet\setups.txt.
//!
//! File format, one line per record, fields separated by tabs:
//!   setup  <name>
//!   slot   <monitor device>  <layout id>  <slot #>  <exe path>  <window class>  <title>

use std::collections::HashMap;
use std::path::PathBuf;
use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{HSTRING, PCWSTR};

use crate::layouts::{self, Layout};
use crate::place::{self, Monitor};
use crate::wins::{self, Win};

#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub monitor: String,
    pub layout: String,
    pub slot: usize,
    pub exe: String,
    pub class: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub name: String,
    pub slots: Vec<Slot>,
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_default();
    base.join("SnapSet")
}

fn file() -> PathBuf {
    data_dir().join("setups.txt")
}

pub fn load() -> Vec<Setup> {
    parse(&std::fs::read_to_string(file()).unwrap_or_default())
}

pub fn save(all: &[Setup]) -> std::io::Result<()> {
    let path = file();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // write next to it first so a crash can't leave half a file
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, format(all))?;
    std::fs::rename(tmp, path)
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\r', '\n'], " ")
}

pub fn format(all: &[Setup]) -> String {
    let mut out = String::new();
    for s in all {
        out += &format!("setup\t{}\n", clean(&s.name));
        for p in &s.slots {
            out += &format!(
                "slot\t{}\t{}\t{}\t{}\t{}\t{}\n",
                clean(&p.monitor),
                p.layout,
                p.slot,
                clean(&p.exe),
                clean(&p.class),
                clean(&p.title)
            );
        }
    }
    out
}

pub fn parse(text: &str) -> Vec<Setup> {
    let mut all: Vec<Setup> = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f.as_slice() {
            ["setup", name] => all.push(Setup { name: name.to_string(), slots: Vec::new() }),
            ["slot", monitor, layout, slot, exe, class, title] => {
                let (Some(cur), Ok(slot)) = (all.last_mut(), slot.parse()) else { continue };
                cur.slots.push(Slot {
                    monitor: monitor.to_string(),
                    layout: layout.to_string(),
                    slot,
                    exe: exe.to_string(),
                    class: class.to_string(),
                    title: title.to_string(),
                });
            }
            _ => {}
        }
    }
    all
}

/// What sits in each slot right now: for every monitor, the topmost window whose frame
/// matches the slot. `chosen` maps monitor device to an index into `layouts`.
pub fn capture(mons: &[Monitor], layouts: &[Layout], chosen: &HashMap<String, usize>, list: &[Win]) -> Vec<Slot> {
    let mut out = Vec::new();
    for m in mons {
        let Some(&li) = chosen.get(&m.device) else { continue };
        for (i, w) in occupants(m, &layouts[li], list).into_iter().enumerate() {
            if let Some(w) = w {
                out.push(Slot {
                    monitor: m.device.clone(),
                    layout: layouts[li].id.clone(),
                    slot: i,
                    exe: w.exe.clone(),
                    class: w.class.clone(),
                    title: w.title.clone(),
                });
            }
        }
    }
    out
}

/// The window in each slot of `layout` on monitor `m`, if any.
pub fn occupants<'a>(m: &Monitor, layout: &Layout, list: &'a [Win]) -> Vec<Option<&'a Win>> {
    let tol = place::tolerance(m.dpi);
    let mut used: Vec<HWND> = Vec::new();
    layout
        .slots
        .iter()
        .map(|&f| {
            let r = place::slot_rect(m.work, f);
            let w = list.iter().find(|w| {
                !w.minimized
                    && !used.contains(&w.hwnd)
                    && place::fits(wins::frame(w.hwnd), r, tol, wins::resizable(w.hwnd))
            });
            if let Some(w) = w {
                used.push(w.hwnd);
            }
            w
        })
        .collect()
}

/// Picks a window for each slot. Each window is used once. Exact titles win first,
/// then the most shared title words, then any window of the same app.
pub fn match_windows(slots: &[Slot], list: &[Win]) -> Vec<Option<HWND>> {
    let mut picked: Vec<Option<HWND>> = vec![None; slots.len()];
    // by file name, because updates move many apps to a new versioned folder
    let same_app = |s: &Slot, w: &Win| w.exe_name().eq_ignore_ascii_case(file_name(&s.exe)) && w.class == s.class;
    let words = |t: &str| t.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>();
    let score = |s: &Slot, w: &Win| {
        let a = words(&s.title);
        words(&w.title).iter().filter(|x| x.len() > 1 && a.contains(x)).count()
    };
    for pass in 0..3 {
        for (i, s) in slots.iter().enumerate() {
            if picked[i].is_some() {
                continue;
            }
            let free = list.iter().filter(|w| same_app(s, w) && !picked.contains(&Some(w.hwnd)));
            let best = match pass {
                0 => free.into_iter().find(|w| w.title == s.title),
                1 => free.map(|w| (score(s, w), w)).filter(|x| x.0 > 0).max_by_key(|x| x.0).map(|x| x.1),
                _ => free.into_iter().next(),
            };
            picked[i] = best.map(|w| w.hwnd);
        }
    }
    picked
}

pub struct RestoreReport {
    pub placed: usize,
    pub launched: usize,
    pub problems: Vec<String>,
}

/// Puts every window of `setup` in its slot, starting apps that aren't open.
/// Blocks while launched apps start, so call it off the UI thread.
pub fn restore(setup: &Setup) -> RestoreReport {
    let mons = place::monitors();
    let layouts = layouts::all();
    let list = wins::list();
    let picked = match_windows(&setup.slots, &list);
    let mut report = RestoreReport { placed: 0, launched: 0, problems: Vec::new() };
    let mut waiting: Vec<&Slot> = Vec::new();
    for (s, h) in setup.slots.iter().zip(&picked) {
        match h {
            Some(h) => put(*h, s, &mons, &layouts, &list, &mut report),
            None => waiting.push(s),
        }
    }
    if waiting.is_empty() {
        return report;
    }

    // start each missing app once per window it needs
    let before: Vec<HWND> = list.iter().map(|w| w.hwnd).collect();
    let admin = wins::we_are_admin();
    for s in &waiting {
        if !launchable(&s.exe) {
            report.problems.push(format!("{} isn't open and SnapSet can't start it", app_name(&s.exe)));
            continue;
        }
        // When SnapSet runs as admin, apps it starts directly would be admin too.
        // Explorer starts them as the normal user instead.
        let (file, args) = if admin {
            (HSTRING::from("explorer.exe"), HSTRING::from(crate::util::quote(&s.exe)))
        } else {
            (HSTRING::from(&s.exe), HSTRING::new())
        };
        let r = unsafe { ShellExecuteW(None, PCWSTR::null(), &file, &args, PCWSTR::null(), SW_SHOWNORMAL) };
        if r.0 as usize > 32 {
            report.launched += 1;
        } else {
            report.problems.push(format!("couldn't start {}", app_name(&s.exe)));
        }
    }
    waiting.retain(|s| launchable(&s.exe));

    let start = Instant::now();
    let mut seen = before;
    while !waiting.is_empty() && start.elapsed() < Duration::from_secs(20) {
        sleep(Duration::from_millis(300));
        let now = wins::list();
        let fresh: Vec<Win> = now.iter().filter(|w| !seen.contains(&w.hwnd)).cloned().collect();
        if fresh.is_empty() {
            continue;
        }
        let slots: Vec<Slot> = waiting.iter().map(|s| (*s).clone()).collect();
        let got = match_windows(&slots, &fresh);
        let mut left = Vec::new();
        for (s, h) in waiting.into_iter().zip(got) {
            match h {
                Some(h) => {
                    // a new window often moves itself right after it appears
                    sleep(Duration::from_millis(400));
                    seen.push(h);
                    put(h, s, &mons, &layouts, &now, &mut report);
                }
                None => left.push(s),
            }
        }
        waiting = left;
    }
    for s in waiting {
        report.problems.push(format!("{} didn't open a window in time", app_name(&s.exe)));
    }
    report
}

fn put(h: HWND, s: &Slot, mons: &[Monitor], layouts: &[Layout], list: &[Win], report: &mut RestoreReport) {
    let Some(layout) = layouts::find(layouts, &s.layout).map(|li| &layouts[li]) else {
        report.problems.push(format!("{}: the layout \"{}\" no longer exists", app_name(&s.exe), s.layout));
        return;
    };
    let Some(f) = layout.slots.get(s.slot) else { return };
    let Some(m) = mons.iter().find(|m| m.device == s.monitor).or_else(|| mons.iter().find(|m| m.primary)) else {
        return;
    };
    if list.iter().any(|w| w.hwnd == h && w.locked) {
        report.problems.push(format!("{} runs as administrator, so it can't be moved", app_name(&s.exe)));
        return;
    }
    match place::place(h, m.handle, place::slot_rect(m.work, *f)) {
        Ok(()) => report.placed += 1,
        Err(e) => report.problems.push(format!("{}: {e}", app_name(&s.exe))),
    }
}

/// Store apps can't be started from their exe path.
fn launchable(exe: &str) -> bool {
    !exe.is_empty() && !exe.to_lowercase().contains("\\windowsapps\\") && !exe.ends_with("ApplicationFrameHost.exe")
}

fn file_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

pub fn app_name(exe: &str) -> String {
    let file = file_name(exe);
    file.strip_suffix(".exe").or_else(|| file.strip_suffix(".EXE")).unwrap_or(file).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(title: &str) -> Slot {
        Slot {
            monitor: r"\\.\DISPLAY1".into(),
            layout: "halves".into(),
            slot: 0,
            exe: r"C:\Apps\code.exe".into(),
            class: "Chrome_WidgetWin_1".into(),
            title: title.into(),
        }
    }

    fn win(h: isize, title: &str) -> Win {
        Win {
            hwnd: HWND(h as *mut _),
            title: title.into(),
            class: "Chrome_WidgetWin_1".into(),
            exe: r"c:\apps\Code.exe".into(),
            locked: false,
            minimized: false,
        }
    }

    #[test]
    fn round_trip() {
        let all = vec![
            Setup { name: "Coding".into(), slots: vec![slot("main.rs - snapset"), slot("tab\there")] },
            Setup { name: "Empty".into(), slots: vec![] },
        ];
        let back = parse(&format(&all));
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].slots[0], all[0].slots[0]);
        assert_eq!(back[0].slots[1].title, "tab here");
        assert!(back[1].slots.is_empty());
    }

    #[test]
    fn ignores_junk_lines() {
        let s = parse("slot\tbefore any setup\nsetup\tA\nslot\tx\thalves\tnope\te\tc\tt\nwhatever\n");
        assert_eq!(s.len(), 1);
        assert!(s[0].slots.is_empty());
    }

    #[test]
    fn matching_prefers_exact_then_words_then_any() {
        let slots = vec![slot("notes.md - work"), slot("main.rs - snapset"), slot("gone")];
        let list = vec![win(1, "main.rs - snapset"), win(2, "todo.md - work"), win(3, "other")];
        let got = match_windows(&slots, &list);
        assert_eq!(got, vec![Some(HWND(2 as *mut _)), Some(HWND(1 as *mut _)), Some(HWND(3 as *mut _))]);
    }

    #[test]
    fn app_moved_to_new_folder_still_matches() {
        let mut w = win(1, "main.rs - snapset");
        w.exe = r"C:\Users\me\AppData\Local\Discord\app-1.0.9200\code.exe".into();
        assert_eq!(match_windows(&[slot("main.rs - snapset")], &[w]), vec![Some(HWND(1 as *mut _))]);
    }

    #[test]
    fn each_window_used_once() {
        let slots = vec![slot("a"), slot("a")];
        let got = match_windows(&slots, &[win(1, "a")]);
        assert_eq!(got, vec![Some(HWND(1 as *mut _)), None]);
    }

    #[test]
    fn other_apps_never_match() {
        let mut w = win(1, "main.rs - snapset");
        w.class = "Notepad".into();
        assert_eq!(match_windows(&[slot("main.rs - snapset")], &[w]), vec![None]);
    }

    #[test]
    fn app_names() {
        assert_eq!(app_name(r"C:\x\Code.exe"), "Code");
        assert_eq!(app_name("notepad"), "notepad");
    }
}
