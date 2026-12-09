#![windows_subsystem = "windows"]

mod binds;
mod icons;
mod layouts;
mod model;
mod picker;
mod place;
mod settings;
mod setups;
mod startup;
mod tray;
mod util;
mod wins;

use windows::Win32::Foundation::HWND;

fn main() {
    util::dark_menus();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        [] => tray::run(),
        ["--list"] => list(),
        ["--monitors"] => {
            for (i, m) in place::monitors().iter().enumerate() {
                let (w, r) = (m.work, m.full);
                println!(
                    "{}\t{}\tscreen {},{} {}x{}\twork {},{} {}x{}\tdpi {}{}",
                    i + 1,
                    m.device,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    w.left,
                    w.top,
                    w.right - w.left,
                    w.bottom - w.top,
                    m.dpi,
                    if m.primary { "\tprimary" } else { "" }
                );
            }
        }
        ["--layouts"] => {
            for l in layouts::all() {
                println!("{}\t{}\t{} slots", l.id, l.name, l.slots.len());
            }
        }
        ["--place", hwnd, mon, layout, slot] => place_cmd(hwnd, mon, layout, slot),
        ["--restore", name] => match setups::load().into_iter().find(|s| s.name.eq_ignore_ascii_case(name)) {
            Some(s) => {
                let r = setups::restore(&s);
                println!("placed {}, launched {}", r.placed, r.launched);
                for p in r.problems {
                    println!("problem: {p}");
                }
            }
            None => println!("no setup called {name}"),
        },
        _ => util::info(
            None,
            "Usage:\n\nsnapset\t\t\ttray icon, Win+Alt+Z opens the picker\n\
             snapset --list\t\tprint windows\n\
             snapset --monitors\tprint monitors\n\
             snapset --layouts\tprint layouts\n\
             snapset --place <hwnd> <monitor #> <layout> <slot #>\n\
             snapset --restore <setup name>",
        ),
    }
}

fn list() {
    for w in wins::list() {
        let f = wins::frame(w.hwnd);
        println!(
            "{}\t{}\t{}\t{},{} {}x{}{}{}\t{}",
            w.hwnd.0 as isize,
            w.exe_name(),
            w.class,
            f.left,
            f.top,
            f.right - f.left,
            f.bottom - f.top,
            if w.minimized { " min" } else { "" },
            if w.locked { " admin" } else { "" },
            w.title
        );
    }
}

fn place_cmd(hwnd: &str, mon: &str, layout: &str, slot: &str) {
    let h = match hwnd.strip_prefix("0x") {
        Some(hex) => isize::from_str_radix(hex, 16).ok(),
        None => hwnd.parse().ok(),
    };
    let mons = place::monitors();
    let m = mon.parse::<usize>().ok().and_then(|i| mons.get(i.wrapping_sub(1)));
    let all = layouts::all();
    let f = layouts::find(&all, layout).and_then(|li| slot.parse::<usize>().ok().and_then(|s| all[li].slots.get(s)));
    let (Some(h), Some(m), Some(f)) = (h, m, f) else {
        return println!("bad arguments");
    };
    let hwnd = HWND(h as *mut _);
    let target = place::slot_rect(m.work, *f);
    let t = std::time::Instant::now();
    let r = place::place(hwnd, m.handle, target);
    let got = wins::frame(hwnd);
    println!(
        "{:?} in {} ms; wanted {},{} {}x{} got {},{} {}x{}",
        r.map_err(|e| e.to_string()),
        t.elapsed().as_millis(),
        target.left,
        target.top,
        target.right - target.left,
        target.bottom - target.top,
        got.left,
        got.top,
        got.right - got.left,
        got.bottom - got.top
    );
}
