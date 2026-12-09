//! Layouts: the built-in set plus the ones you save. A layout is only geometry,
//! slots as fractions of a screen's work area. Custom layouts live in
//! %APPDATA%\SnapSet\layouts.txt, one line each: `layout <name> <slot> <slot> ...`
//! with a slot written as `x,y,w,h` in thousandths.

use std::path::PathBuf;

use windows::Win32::Foundation::RECT;

use crate::place::Frac;

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// what setups remember; custom layouts are `my:<name>`
    pub id: String,
    pub name: String,
    pub slots: Vec<Frac>,
    pub custom: bool,
}

/// Slot keys are the digits 1-9.
pub const MAX_SLOTS: usize = 9;

const T: f32 = 1.0 / 3.0;

const BUILTIN: &[(&str, &str, &[Frac])] = &[
    ("halves", "Halves", &[(0.0, 0.0, 0.5, 1.0), (0.5, 0.0, 0.5, 1.0)]),
    ("thirds", "Thirds", &[(0.0, 0.0, T, 1.0), (T, 0.0, T, 1.0), (2.0 * T, 0.0, T, 1.0)]),
    ("wide-left", "Big + small", &[(0.0, 0.0, 2.0 * T, 1.0), (2.0 * T, 0.0, T, 1.0)]),
    ("main-stack", "Main + stack", &[(0.0, 0.0, 0.5, 1.0), (0.5, 0.0, 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)]),
    ("grid", "Grid", &[(0.0, 0.0, 0.5, 0.5), (0.5, 0.0, 0.5, 0.5), (0.0, 0.5, 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)]),
    ("center", "Center focus", &[(0.0, 0.0, 0.25, 1.0), (0.25, 0.0, 0.5, 1.0), (0.75, 0.0, 0.25, 1.0)]),
    ("rows", "Top + bottom", &[(0.0, 0.0, 1.0, 0.5), (0.0, 0.5, 1.0, 0.5)]),
    ("full", "Full screen", &[(0.0, 0.0, 1.0, 1.0)]),
];

/// Built-in layouts first, then your own in the order you saved them.
pub fn all() -> Vec<Layout> {
    let mut v: Vec<Layout> = BUILTIN
        .iter()
        .map(|&(id, name, slots)| Layout { id: id.into(), name: name.into(), slots: slots.to_vec(), custom: false })
        .collect();
    v.extend(parse(&std::fs::read_to_string(file()).unwrap_or_default()));
    v
}

pub fn find(all: &[Layout], id: &str) -> Option<usize> {
    all.iter().position(|l| l.id == id)
}

/// Saves `slots` under `name`, replacing a custom layout of the same name.
pub fn save(name: &str, slots: Vec<Frac>) -> std::io::Result<()> {
    let name = clean(name);
    let mut mine: Vec<Layout> = all().into_iter().filter(|l| l.custom).collect();
    let layout = Layout { id: format!("my:{name}"), name, slots, custom: true };
    match mine.iter().position(|l| l.id.eq_ignore_ascii_case(&layout.id)) {
        Some(i) => mine[i] = layout,
        None => mine.push(layout),
    }
    write(&mine)
}

pub fn delete(id: &str) -> std::io::Result<()> {
    let mine: Vec<Layout> = all().into_iter().filter(|l| l.custom && l.id != id).collect();
    write(&mine)
}

fn file() -> PathBuf {
    crate::setups::data_dir().join("layouts.txt")
}

fn write(mine: &[Layout]) -> std::io::Result<()> {
    let path = file();
    std::fs::create_dir_all(crate::setups::data_dir())?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, format(mine))?;
    std::fs::rename(tmp, path)
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\r', '\n'], " ").trim().to_string()
}

fn format(mine: &[Layout]) -> String {
    let k = |v: f32| (v * 1000.0).round() as i32;
    let mut out = String::new();
    for l in mine {
        out += &format!("layout\t{}", l.name);
        for s in &l.slots {
            out += &format!("\t{},{},{},{}", k(s.0), k(s.1), k(s.2), k(s.3));
        }
        out.push('\n');
    }
    out
}

fn parse(text: &str) -> Vec<Layout> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut f = line.split('\t');
        let (Some("layout"), Some(name)) = (f.next(), f.next()) else { continue };
        let slots: Vec<Frac> = f
            .filter_map(|t| {
                let n: Vec<f32> = t.split(',').filter_map(|v| v.parse::<f32>().ok()).map(|v| v / 1000.0).collect();
                (n.len() == 4).then(|| (n[0], n[1], n[2], n[3]))
            })
            .collect();
        if !slots.is_empty() {
            out.push(Layout { id: format!("my:{name}"), name: name.into(), slots, custom: true });
        }
    }
    out
}

/// Turns window frames (topmost first) into slots. Edges snap to whole percents, windows
/// that overlap a kept one by more than a tenth of the smaller are skipped, and the
/// result reads left to right, then top to bottom.
pub fn from_frames(work: RECT, frames: &[RECT]) -> Vec<Frac> {
    let (w, h) = ((work.right - work.left) as f32, (work.bottom - work.top) as f32);
    let edge = |v: i32, origin: i32, size: f32| (((v - origin) as f32 / size).clamp(0.0, 1.0) * 100.0).round() / 100.0;
    let mut kept: Vec<(f32, f32, f32, f32)> = Vec::new(); // left, top, right, bottom
    for f in frames {
        let (l, t) = (edge(f.left, work.left, w), edge(f.top, work.top, h));
        let (r, b) = (edge(f.right, work.left, w), edge(f.bottom, work.top, h));
        let (sw, sh) = (r - l, b - t);
        if sw < 0.05 || sh < 0.05 {
            continue;
        }
        let overlaps = kept.iter().any(|k| {
            let ow = (r.min(k.2) - l.max(k.0)).max(0.0);
            let oh = (b.min(k.3) - t.max(k.1)).max(0.0);
            ow * oh > 0.1 * (sw * sh).min((k.2 - k.0) * (k.3 - k.1))
        });
        if !overlaps && kept.len() < MAX_SLOTS {
            kept.push((l, t, r, b));
        }
    }
    kept.sort_by(|a, b| (a.1, a.0).partial_cmp(&(b.1, b.0)).unwrap());
    kept.into_iter().map(|(l, t, r, b)| (l, t, r - l, b - t)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(l: i32, t: i32, r: i32, b: i32) -> RECT {
        RECT { left: l, top: t, right: r, bottom: b }
    }

    #[test]
    fn round_trip() {
        let mine = vec![Layout {
            id: "my:Wide".into(),
            name: "Wide".into(),
            slots: vec![(0.0, 0.0, 0.7, 1.0), (0.7, 0.0, 0.3, 1.0)],
            custom: true,
        }];
        assert_eq!(parse(&format(&mine)), mine);
    }

    #[test]
    fn junk_lines_are_ignored() {
        assert!(parse("layout\tNo slots\nnonsense\nlayout\tBad\tx,y\n").is_empty());
    }

    #[test]
    fn frames_become_ordered_slots() {
        let work = rect(0, 0, 1000, 500);
        // stacked on the right comes first in z-order, big window on the left last
        let s = from_frames(work, &[rect(500, 250, 1000, 500), rect(500, 0, 1000, 250), rect(0, 0, 500, 500)]);
        assert_eq!(s, vec![(0.0, 0.0, 0.5, 1.0), (0.5, 0.0, 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)]);
    }

    #[test]
    fn overlapping_and_tiny_frames_are_skipped() {
        let work = rect(0, 0, 1000, 1000);
        let s = from_frames(work, &[rect(0, 0, 600, 1000), rect(300, 0, 1000, 1000), rect(0, 0, 20, 20)]);
        assert_eq!(s, vec![(0.0, 0.0, 0.6, 1.0)]);
    }

    #[test]
    fn built_ins_come_first_and_ids_are_unique() {
        let l = all();
        assert_eq!(l[0].id, "halves");
        let mut ids: Vec<_> = l.iter().map(|x| x.id.clone()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), l.len());
    }
}
