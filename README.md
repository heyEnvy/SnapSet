# SnapSet

Dragging and resizing windows into place by hand gets old. With SnapSet you press Win+Alt+Z, pick a layout, click a slot and choose which window goes there. The window moves and resizes to fill that slot.

Once your windows are where you want them, save the arrangement as a setup ("Coding", "Streaming", whatever). Restoring it later puts every window back in its slot and starts any app that isn't open.

SnapSet is a single ~460 KB exe with no installer. It sits in the tray using under 1 MB of RAM and no CPU while idle.

## Download

Get `SnapSet.exe` from the [latest release](https://github.com/heyEnvy/SnapSet/releases/latest) and double-click it. There's nothing to install. Its icon appears in the tray, which may be hidden under the `^` arrow.

The first time you run it, Windows may say "Windows protected your PC", because the exe isn't signed. Click **More info**, then **Run anyway**.

Move the exe somewhere it can stay (a folder in Documents works) before you turn on Start with Windows, since Windows remembers where it was.

## Using it

Run `snapset.exe` and its icon shows up in the tray. Press **Win+Alt+Z** (you can change it in Settings) or click the icon to open the picker:

1. Pick a layout from the tabs along the top: halves, thirds, big + small, main + stack, a 2x2 grid, center focus, top + bottom, or full screen.
2. If you have more than one monitor, choose the screen at the top right.
3. Click a slot. A list of your open windows appears, and the one you choose moves straight into that slot.
4. Click **Save as setup...**, type a name and press Enter.

Setups appear as buttons along the bottom of the picker. Click one, or press its number key (1 to 9), to restore it. Right-click a setup to replace it with the windows that are in slots now, or to delete it. You can also restore setups from the tray menu without opening the picker.

The picker shows which window is already in each slot. A window counts as being in a slot when its edges line up with the slot's, so windows you snapped yourself with Windows' own snapping show up too.

Esc or a click outside the picker closes it.

## Settings

Click **Settings** at the top of the picker, or pick *Settings...* from the tray menu.

- **Shortcut**: click it and press the combination you want, like Ctrl+Alt+S. It needs at least one of Ctrl, Alt, Shift or Win. If another app already has that combination, SnapSet says so and you can try another.
- **Start with Windows**: puts SnapSet in the tray when you sign in.
- **Run as administrator**: lets SnapSet move apps that run as admin, such as Task Manager. Windows asks for permission once when you turn it on, and SnapSet restarts with admin rights. After that it gets them without asking, including at sign-in and when you open it again yourself.

## How setups are matched

A setup remembers each window's app, window class and title, and which monitor, layout and slot it was in. When you restore it, SnapSet looks for a window from the same app with the exact same title first, then for one whose title shares the most words, then takes any window of that app. Each window is used only once, so two editor windows go back to their own slots.

If no window matches, SnapSet starts the app and waits up to 20 seconds for its window to appear. It starts the exe without any arguments, so you get the app's normal start-up window, not the file you had open.

If a saved monitor isn't connected, its windows go to the main screen instead.

Setups are stored in `%APPDATA%\SnapSet\setups.txt`, a plain text file with one tab-separated line per window. The shortcut goes in `settings.txt` next to it.

Start with Windows is a normal `HKCU\...\Run` entry. With Run as administrator on, SnapSet uses a scheduled task named SnapSet instead, set to run with highest privileges. That's what lets it start as admin without a UAC prompt every time. Turning the option off deletes the task.

## Command line

```
snapset                       tray icon, the shortcut opens the picker
snapset --list                print the windows SnapSet can move
snapset --monitors            print monitors with their work areas and DPI
snapset --layouts             print the layout ids
snapset --place <hwnd> <monitor #> <layout> <slot #>
snapset --restore <setup name>
```

Slots and monitors are numbered the way `--layouts` and `--monitors` list them (slots from 0, monitors from 1).

## Limits

- Windows doesn't let a normal app move windows of apps running as administrator. They're marked "(admin app)" in the list. Picking one opens Settings, where you can turn on Run as administrator.
- Store apps (the new Notepad, Calculator and others) are matched and moved like any other window, but SnapSet can't start them when they're closed.
- Some apps have a minimum size bigger than a small slot. They end up as small as they can go, starting at the slot's corner.
- Windows that can't be resized at all are centered in the slot at their own size.
- Windows on other virtual desktops aren't listed.

## Build

```
cargo build --release
```

I build it with the GNU toolchain (`stable-x86_64-pc-windows-gnu`). The exe ends up in `target\release\snapset.exe`. `cargo test` runs the tests for the setup file format and window matching.

## How it works

The window list uses the same rules as Alt+Tab: visible, not cloaked, not a tool window, and not owned by another window. Windows that hang are skipped when asking for titles and icons, so a frozen app can't freeze the picker.

Windows 10 and 11 draw windows with invisible resize borders a few pixels wide. SnapSet measures them with `DWMWA_EXTENDED_FRAME_BOUNDS` and adds them back, so the visible edges of neighbouring windows meet exactly. When a window moves to a monitor with a different scaling, it changes its own size once it arrives, so SnapSet checks again after the move and corrects it.

MIT licensed.
