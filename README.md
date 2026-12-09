# SnapSet

SnapSet puts windows where you want them without dragging. Press Win+Alt+Z, press a number to pick a slot, type a few letters of the window's name and press Enter. The window moves and resizes to fill the slot.

When your windows are arranged the way you like, save the arrangement as a setup. Restoring it later puts every window back in its slot and starts any app that isn't open. If you like a layout you built by hand, save that too and it becomes one of your own layouts.

It's a single exe of about 550 KB with no installer. It sits in the tray and uses no CPU while idle.

## Download

Get `SnapSet.exe` from the [latest release](https://github.com/heyEnvy/SnapSet/releases/latest) and double-click it. Its icon appears in the tray, which may be hidden under the `^` arrow.

The exe isn't signed, so Windows may say "Windows protected your PC" the first time. Click More info, then Run anyway.

Move the exe somewhere it can stay (a folder in Documents works) before you turn on Start with Windows, since Windows remembers where it was.

## Using it

Press Win+Alt+Z or click the tray icon. The picker shows a strip of layouts along the top and a map of your screen below it, with each slot numbered.

1. Pick a layout with Left and Right (or Tab). The built-in ones are halves, thirds, big + small, main + stack, a 2x2 grid, center focus, top + bottom and full screen. Layouts you saved come after them.
2. Press the slot's number, 1 to 9. A list of open windows replaces the map.
3. Type to filter the list by title or app name, move with Up and Down, and press Enter. The window moves into the slot.
4. Press Esc to go back a step. Esc on the map closes the picker.

You never need the mouse, but it works too: click a layout, a slot, then a window. The icons at the top right save a setup, save a layout, switch screens and open Settings, and hovering one shows its key.

With more than one monitor, M switches screens. The picker opens on the screen your cursor is on and remembers which layout each screen used last.

The map shows which window is already in each slot. A window counts as being in a slot when its edges line up with the slot's, so windows you snapped with Windows' own snapping show up too.

### Keys

| Key | Does |
| --- | --- |
| Left, Right, Tab | change layout |
| 1 to 9 | pick that slot |
| M | next screen |
| Ctrl+S | save the windows in slots as a setup |
| Ctrl+1 to 9 | restore setup 1 to 9 |
| Shift+1 to 9 | replace that setup with what's in slots now |
| Ctrl+Shift+1 to 9 | delete that setup |
| Ctrl+L | save the windows on this screen as a layout |
| Ctrl+K | give a key to the layout shown (Enter) or to setup 1 to 9 |
| Delete | remove the layout shown, if it's one of yours |
| Ctrl+, | settings |
| Esc | back, then close |

Replacing or deleting a setup, and deleting a layout, asks you to confirm. Setups also work from the tray menu, and right-clicking one in the picker offers restore, replace, delete and a key.

## Your own layouts

Arrange windows however you like on a screen, open the picker and press Ctrl+L. Type a name and press Enter. SnapSet reads where each visible window sits on that screen and turns them into slots, rounded to the nearest percent of the screen. The new layout appears after the built-in ones, and from then on you pick windows for its slots like any other layout.

Windows that overlap another by more than a tenth are skipped, as are tiny ones, and a layout holds at most nine slots. Layouts are stored in `%APPDATA%\SnapSet\layouts.txt`.

A layout is only a shape. The windows go in a setup. A setup remembers which layout it used, so if you delete a layout that a setup depends on, restoring that setup reports the missing layout and skips those windows.

## Keys for setups and layouts

Any setup or layout can have its own key, so one press switches to it from anywhere, without opening the picker. This is optional, and nothing has a key until you give it one.

Press Ctrl+K in the picker, then Enter for the layout shown or 1 to 9 for a setup, then the combination you want, like Ctrl+Alt+1. It needs at least one of Ctrl, Alt, Shift or Win. Backspace removes a key, and Esc cancels. You can also right-click a setup or a layout and choose Set key. A key shows next to its setup, and hovering a layout in the strip shows its name and key.

- A setup's key restores that setup, as if you had picked it from the tray menu.
- A layout's key moves the topmost windows on the screen your cursor is on into that layout's slots. They keep their left-to-right order, minimized windows and admin apps are left alone, and extra windows stay where they are.

SnapSet refuses a combination that another app or another setup already uses. Keys are stored in `%APPDATA%\SnapSet\keys.txt`, and deleting a setup or layout removes its key.

## Settings

Press Ctrl+, or click Settings, or choose *Settings...* from the tray menu. Move with Up and Down and press Enter to change a row.

- Shortcut: press Enter, then the combination you want, like Ctrl+Alt+S. It needs at least one of Ctrl, Alt, Shift or Win. If another app already has that combination, SnapSet says so and you can try another.
- Start with Windows: puts SnapSet in the tray when you sign in.
- Run as administrator: lets SnapSet move apps that run as admin, such as Task Manager. Windows asks for permission once when you turn it on and SnapSet restarts with admin rights. After that it gets them without asking, including at sign-in.

## How setups are matched

A setup remembers each window's app, window class and title, plus the monitor, layout and slot it was in. On restore, SnapSet looks for a window from the same app with the exact same title, then for one whose title shares the most words, then takes any window of that app. Each window is used once, so two editor windows go back to their own slots.

If no window matches, SnapSet starts the app and waits up to 20 seconds for its window. It starts the exe with no arguments, so you get the app's normal start-up window, not the file you had open.

If a saved monitor isn't connected, its windows go to the main screen.

Setups are stored in `%APPDATA%\SnapSet\setups.txt`, one tab-separated line per window. The shortcut goes in `settings.txt` next to it.

Start with Windows is a normal `HKCU\...\Run` entry. With Run as administrator on, SnapSet uses a scheduled task named SnapSet that runs with highest privileges, so it can start as admin without a prompt each time. Turning the option off deletes the task.

## Command line

```
snapset                       tray icon, the shortcut opens the picker
snapset --list                print the windows SnapSet can move
snapset --monitors            print monitors with their work areas and DPI
snapset --layouts             print the layout ids, built-in and your own
snapset --place <hwnd> <monitor #> <layout> <slot #>
snapset --restore <setup name>
```

Monitors are numbered from 1 and slots from 0, as `--monitors` and `--layouts` list them.

## Limits

- Windows doesn't let a normal app move windows of apps running as administrator. They're marked "(admin app)" in the list, and picking one opens Settings so you can turn on Run as administrator.
- Store apps (the new Notepad, Calculator and others) are matched and moved like any other window, but SnapSet can't start them when they're closed.
- Some apps have a minimum size bigger than a small slot. They end up as small as they can go, starting at the slot's corner.
- Windows that can't be resized are centered in the slot at their own size.
- Windows on other virtual desktops aren't listed.

## Build

```
cargo build --release
```

I build with the GNU toolchain (`stable-x86_64-pc-windows-gnu`). The exe ends up in `target\release\snapset.exe`. `cargo test` covers the key handling, the layout and setup file formats, and window matching.

## How it works

The window list follows the same rules as Alt+Tab: visible, not cloaked, not a tool window, and not owned by another window. Windows that hang are skipped when asking for titles and icons, so a frozen app can't freeze the picker.

Windows 10 and 11 draw windows with invisible resize borders a few pixels wide. SnapSet measures them with `DWMWA_EXTENDED_FRAME_BOUNDS` and adds them back, so the visible edges of neighbouring windows meet. When a window moves to a monitor with different scaling it resizes itself on arrival, so SnapSet checks again after the move and corrects it.

To take keyboard focus when it opens, the picker briefly shares input with whichever window was in front, the usual way to bring a window forward from a hotkey.

In the source, `model.rs` holds what the picker is doing and what each key means, with no Windows calls, which is why the keyboard behaviour has tests. `picker.rs` draws it and carries out what the model asks for. `layouts.rs` owns the built-in and saved layouts.

The picker uses a semi-transparent background and draws in Poppins, with the accent color Desktop+ shares. A Latin subset of the font (about 30 KB) is built into the exe and loaded for the picker only, so nothing is installed on your system. Poppins is under the SIL Open Font License, included in `assets/fonts/OFL-Poppins.txt`.

MIT licensed, except the font.
