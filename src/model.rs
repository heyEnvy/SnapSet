//! What the picker is doing and what each key means, with no Win32 in it.
//! The view turns key presses into `Key`s, passes in how many things there are to move
//! between (`Ctx`), and carries out the `Cmd` that comes back.

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Naming {
    Setup,
    Layout,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    /// layout strip and the screen map
    Slots,
    /// choosing a window for this slot
    Pick(usize),
    /// typing a name for a new setup or layout
    Name(Naming),
    Settings,
    /// choosing what to give a key to: Enter for the layout shown, 1-9 for a setup
    PickTarget,
    /// waiting for a new shortcut; the view reads the keys itself
    Capture,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Key {
    Left,
    Right,
    Up,
    Down,
    Enter,
    Esc,
    Back,
    Delete,
    Tab,
    /// only the settings page reads this; elsewhere a space arrives as a typed character
    Space,
    /// 1 to 9
    Digit(usize),
    /// Ctrl+S, M and the like, as an upper-case letter
    Letter(char),
    /// Ctrl+,
    Comma,
}

#[derive(Clone, Copy, Default)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
}

/// What the model needs to know about the world to read a key.
pub struct Ctx<'a> {
    pub layouts: usize,
    pub slots: usize,
    pub setups: usize,
    /// windows left after filtering
    pub rows: usize,
    /// the layout shown is one you saved
    pub custom: bool,
    pub setup_name: &'a str,
    pub layout_name: &'a str,
}

#[derive(PartialEq, Debug)]
pub enum Cmd {
    None,
    Close,
    NextMonitor,
    /// move the window at `row` of the filtered list into `slot`
    Place { slot: usize, row: usize },
    Restore(usize),
    ReplaceSetup(usize),
    DeleteSetup(usize),
    SaveSetup(String),
    SaveLayout(String),
    DeleteLayout,
    /// start choosing a key for the layout shown
    BindLayout,
    /// ...or for setup `n`
    BindSetup(usize),
    /// settings row 0 is the shortcut, 1 start with Windows, 2 run as administrator
    Setting(usize),
}

pub const SETTING_ROWS: usize = 3;

pub struct Model {
    pub mode: Mode,
    /// index of the layout shown
    pub layout: usize,
    /// the filter in `Pick`, the name in `Name`
    pub text: String,
    /// selected row in the window list or on the settings page
    pub sel: usize,
}

impl Model {
    pub fn new(layout: usize) -> Self {
        Model { mode: Mode::Slots, layout, text: String::new(), sel: 0 }
    }

    pub fn key(&mut self, k: Key, m: Mods, c: &Ctx) -> Cmd {
        match self.mode {
            Mode::Slots => self.slots_key(k, m, c),
            Mode::Pick(slot) => match k {
                Key::Esc => self.go(Mode::Slots),
                Key::Up => self.step(-1, c.rows),
                Key::Down | Key::Tab => self.step(1, c.rows),
                Key::Enter if c.rows > 0 => {
                    self.mode = Mode::Slots;
                    Cmd::Place { slot, row: self.sel.min(c.rows - 1) }
                }
                Key::Back => self.edit(|t| _ = t.pop()),
                _ => Cmd::None,
            },
            Mode::Name(what) => match k {
                Key::Esc => self.go(Mode::Slots),
                Key::Enter => {
                    let name = self.text.trim().to_string();
                    self.go(Mode::Slots);
                    match (name.is_empty(), what) {
                        (true, _) => Cmd::None,
                        (false, Naming::Setup) => Cmd::SaveSetup(name),
                        (false, Naming::Layout) => Cmd::SaveLayout(name),
                    }
                }
                Key::Back => self.edit(|t| _ = t.pop()),
                _ => Cmd::None,
            },
            Mode::Settings => match k {
                Key::Esc => self.go(Mode::Slots),
                Key::Up => self.step(-1, SETTING_ROWS),
                Key::Down | Key::Tab => self.step(1, SETTING_ROWS),
                Key::Enter | Key::Space => Cmd::Setting(self.sel),
                _ => Cmd::None,
            },
            Mode::PickTarget => match k {
                Key::Esc => self.go(Mode::Slots),
                Key::Enter => {
                    self.go(Mode::Slots);
                    Cmd::BindLayout
                }
                Key::Digit(n) if n <= c.setups => {
                    self.go(Mode::Slots);
                    Cmd::BindSetup(n - 1)
                }
                _ => Cmd::None,
            },
            Mode::Capture => Cmd::None,
        }
    }

    /// A typed character. Only the window filter and the name box take text.
    pub fn ch(&mut self, ch: char) {
        if matches!(self.mode, Mode::Pick(_) | Mode::Name(_)) && !ch.is_control() {
            self.text.push(ch);
            self.sel = 0;
        }
    }

    /// Switches to a screen with its own chosen layout.
    pub fn show_layout(&mut self, i: usize) {
        self.layout = i;
    }

    fn slots_key(&mut self, k: Key, m: Mods, c: &Ctx) -> Cmd {
        let wrap = |i: usize, d: isize| (i as isize + d).rem_euclid(c.layouts.max(1) as isize) as usize;
        match (k, m.ctrl, m.shift) {
            (Key::Esc, ..) => Cmd::Close,
            (Key::Left, ..) | (Key::Tab, _, true) => {
                self.layout = wrap(self.layout, -1);
                Cmd::None
            }
            (Key::Right, ..) | (Key::Tab, _, false) => {
                self.layout = wrap(self.layout, 1);
                Cmd::None
            }
            (Key::Digit(n), false, false) if n <= c.slots => self.go(Mode::Pick(n - 1)),
            (Key::Digit(n), true, false) if n <= c.setups => Cmd::Restore(n - 1),
            (Key::Digit(n), false, true) if n <= c.setups => Cmd::ReplaceSetup(n - 1),
            (Key::Digit(n), true, true) if n <= c.setups => Cmd::DeleteSetup(n - 1),
            (Key::Letter('M'), false, _) => Cmd::NextMonitor,
            (Key::Letter('S'), true, _) => {
                self.go(Mode::Name(Naming::Setup));
                self.text = c.setup_name.to_string();
                Cmd::None
            }
            (Key::Letter('L'), true, _) => {
                self.go(Mode::Name(Naming::Layout));
                self.text = c.layout_name.to_string();
                Cmd::None
            }
            (Key::Delete, ..) if c.custom => Cmd::DeleteLayout,
            (Key::Letter('K'), true, _) => self.go(Mode::PickTarget),
            (Key::Comma, true, _) => self.go(Mode::Settings),
            _ => Cmd::None,
        }
    }

    fn go(&mut self, mode: Mode) -> Cmd {
        self.mode = mode;
        self.text.clear();
        self.sel = 0;
        Cmd::None
    }

    fn step(&mut self, d: isize, n: usize) -> Cmd {
        if n > 0 {
            self.sel = (self.sel as isize + d).rem_euclid(n as isize) as usize;
        }
        Cmd::None
    }

    fn edit(&mut self, f: impl FnOnce(&mut String)) -> Cmd {
        f(&mut self.text);
        self.sel = 0;
        Cmd::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods { ctrl: false, shift: false };
    const CTRL: Mods = Mods { ctrl: true, shift: false };

    fn ctx(rows: usize) -> Ctx<'static> {
        Ctx { layouts: 8, slots: 3, setups: 2, rows, custom: false, setup_name: "Setup 1", layout_name: "Layout 1" }
    }

    #[test]
    fn arrows_wrap_around_the_layouts() {
        let mut m = Model::new(0);
        m.key(Key::Left, NONE, &ctx(0));
        assert_eq!(m.layout, 7);
        m.key(Key::Right, NONE, &ctx(0));
        m.key(Key::Right, NONE, &ctx(0));
        assert_eq!(m.layout, 1);
    }

    #[test]
    fn digit_opens_the_window_list_and_enter_places() {
        let mut m = Model::new(0);
        assert_eq!(m.key(Key::Digit(2), NONE, &ctx(5)), Cmd::None);
        assert_eq!(m.mode, Mode::Pick(1));
        m.key(Key::Down, NONE, &ctx(5));
        m.key(Key::Down, NONE, &ctx(5));
        assert_eq!(m.key(Key::Enter, NONE, &ctx(5)), Cmd::Place { slot: 1, row: 2 });
        assert_eq!(m.mode, Mode::Slots);
    }

    #[test]
    fn digit_past_the_last_slot_does_nothing() {
        let mut m = Model::new(0);
        m.key(Key::Digit(4), NONE, &ctx(5));
        assert_eq!(m.mode, Mode::Slots);
    }

    #[test]
    fn typing_filters_and_resets_the_selection() {
        let mut m = Model::new(0);
        m.key(Key::Digit(1), NONE, &ctx(5));
        m.key(Key::Down, NONE, &ctx(5));
        m.ch('c');
        m.ch('h');
        assert_eq!((m.text.as_str(), m.sel), ("ch", 0));
        m.key(Key::Back, NONE, &ctx(5));
        assert_eq!(m.text, "c");
        // nothing matches, so Enter has nothing to place
        assert_eq!(m.key(Key::Enter, NONE, &ctx(0)), Cmd::None);
        assert_eq!(m.mode, Mode::Pick(0));
    }

    #[test]
    fn escape_goes_back_one_level_then_closes() {
        let mut m = Model::new(0);
        m.key(Key::Digit(1), NONE, &ctx(1));
        assert_eq!(m.key(Key::Esc, NONE, &ctx(1)), Cmd::None);
        assert_eq!(m.key(Key::Esc, NONE, &ctx(1)), Cmd::Close);
    }

    #[test]
    fn ctrl_digit_restores_only_setups_that_exist() {
        let mut m = Model::new(0);
        assert_eq!(m.key(Key::Digit(2), CTRL, &ctx(0)), Cmd::Restore(1));
        assert_eq!(m.key(Key::Digit(3), CTRL, &ctx(0)), Cmd::None);
    }

    #[test]
    fn naming_starts_with_a_suggestion_and_saves_the_trimmed_name() {
        let mut m = Model::new(0);
        m.key(Key::Letter('S'), CTRL, &ctx(0));
        assert_eq!(m.text, "Setup 1");
        for _ in 0..7 {
            m.key(Key::Back, NONE, &ctx(0));
        }
        m.ch(' ');
        m.ch('a');
        assert_eq!(m.key(Key::Enter, NONE, &ctx(0)), Cmd::SaveSetup("a".into()));
        assert_eq!(m.mode, Mode::Slots);
    }

    #[test]
    fn empty_name_saves_nothing() {
        let mut m = Model::new(0);
        m.key(Key::Letter('L'), CTRL, &ctx(0));
        m.text.clear();
        assert_eq!(m.key(Key::Enter, NONE, &ctx(0)), Cmd::None);
    }

    #[test]
    fn only_custom_layouts_can_be_deleted() {
        let mut m = Model::new(0);
        assert_eq!(m.key(Key::Delete, NONE, &ctx(0)), Cmd::None);
        let c = Ctx { custom: true, ..ctx(0) };
        assert_eq!(m.key(Key::Delete, NONE, &c), Cmd::DeleteLayout);
    }

    #[test]
    fn binding_a_key_asks_what_for_first() {
        let mut m = Model::new(0);
        m.key(Key::Letter('K'), CTRL, &ctx(0));
        assert_eq!(m.mode, Mode::PickTarget);
        assert_eq!(m.key(Key::Digit(2), NONE, &ctx(0)), Cmd::BindSetup(1));
        m.key(Key::Letter('K'), CTRL, &ctx(0));
        assert_eq!(m.key(Key::Digit(3), NONE, &ctx(0)), Cmd::None);
        assert_eq!(m.key(Key::Enter, NONE, &ctx(0)), Cmd::BindLayout);
        assert_eq!(m.mode, Mode::Slots);
    }

    #[test]
    fn settings_rows_wrap_and_toggle() {
        let mut m = Model::new(0);
        m.key(Key::Comma, CTRL, &ctx(0));
        m.key(Key::Up, NONE, &ctx(0));
        assert_eq!(m.key(Key::Enter, NONE, &ctx(0)), Cmd::Setting(SETTING_ROWS - 1));
        assert_eq!(m.key(Key::Esc, NONE, &ctx(0)), Cmd::None);
        assert_eq!(m.mode, Mode::Slots);
    }
}
