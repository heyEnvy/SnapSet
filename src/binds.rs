//! Optional keys for setups and layouts, saved to %APPDATA%\SnapSet\keys.txt, one per line:
//! `setup <name> <modifiers> <key>` or `layout <id> <modifiers> <key>`. A key works from
//! anywhere: a setup's key restores it, a layout's key moves the windows on screen into it.

use std::path::PathBuf;

use crate::settings::Hotkey;

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Setup(String),
    Layout(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Bind {
    pub target: Target,
    pub key: Hotkey,
}

#[derive(Debug)]
pub enum SetError {
    /// another setup or layout already has this key
    Taken(Target),
    Io(std::io::Error),
}

fn file() -> PathBuf {
    crate::setups::data_dir().join("keys.txt")
}

pub fn load() -> Vec<Bind> {
    parse(&std::fs::read_to_string(file()).unwrap_or_default())
}

pub fn find(all: &[Bind], target: &Target) -> Option<Hotkey> {
    all.iter().find(|b| &b.target == target).map(|b| b.key)
}

/// Gives `target` this key, or with `None` takes its key away.
pub fn set(target: Target, key: Option<Hotkey>) -> Result<(), SetError> {
    let mut all = load();
    all.retain(|b| b.target != target);
    if let Some(key) = key {
        if let Some(other) = all.iter().find(|b| b.key == key) {
            return Err(SetError::Taken(other.target.clone()));
        }
        all.push(Bind { target, key });
    }
    write(&all).map_err(SetError::Io)
}

fn write(all: &[Bind]) -> std::io::Result<()> {
    let path = file();
    std::fs::create_dir_all(crate::setups::data_dir())?;
    // write next to it first so a crash can't leave half a file
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, format(all))?;
    std::fs::rename(tmp, path)
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\r', '\n'], " ")
}

fn format(all: &[Bind]) -> String {
    all.iter()
        .map(|b| {
            let (kind, name) = match &b.target {
                Target::Setup(n) => ("setup", n),
                Target::Layout(n) => ("layout", n),
            };
            format!("{kind}\t{}\t{}\t{}\n", clean(name), b.key.0, b.key.1)
        })
        .collect()
}

fn parse(text: &str) -> Vec<Bind> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let [kind, name, mods, vk] = f.as_slice() else { return None };
            let target = match *kind {
                "setup" => Target::Setup(name.to_string()),
                "layout" => Target::Layout(name.to_string()),
                _ => return None,
            };
            Some(Bind { target, key: (mods.parse().ok()?, vk.parse().ok()?) })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(t: Target, k: u32) -> Bind {
        Bind { target: t, key: (2, k) }
    }

    #[test]
    fn round_trip() {
        let all = vec![bind(Target::Setup("Coding".into()), 0x31), bind(Target::Layout("my:Wide".into()), 0x32)];
        assert_eq!(parse(&format(&all)), all);
    }

    #[test]
    fn junk_lines_are_ignored() {
        assert!(parse("setup\tNo key\nnonsense\nlayout\tx\ty\tz\n\n").is_empty());
    }

    #[test]
    fn find_looks_up_by_target() {
        let all = vec![bind(Target::Setup("Coding".into()), 0x31)];
        assert_eq!(find(&all, &Target::Setup("Coding".into())), Some((2, 0x31)));
        assert_eq!(find(&all, &Target::Layout("Coding".into())), None);
    }
}
