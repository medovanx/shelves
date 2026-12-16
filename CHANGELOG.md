# Changelog

All notable changes to Shelves are listed here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow [Semantic Versioning](https://semver.org/).

## [1.3.0] - 2026-12-16

### Changed
- Shelves is rewritten in Rust. Nothing is meant to work differently: shelves, the desktop Shelves draws, menus, settings and updates behave as before, and your layout, settings and snapshots in `%APPDATA%\Shelves` carry over as they are.
- `Shelves.exe` is about 2.5 MB instead of 58 MB, as it no longer carries the .NET runtime inside it.

### Fixed
- If Shelves failed while starting up, the desktop icons it had already hidden stayed hidden. It now puts them back before it restarts.
- Signing out, restarting or shutting down could leave shelved icons hidden: Shelves put them back, then could hide them again before Windows ended the session. They now stay back. If the shutdown is cancelled, Shelves hides the shelved icons again.
- Closing Shelves with `taskkill` (without /F) left it running but deaf to some messages, such as `Shelves.exe --exit` and Explorer restarting. It now keeps working normally; use Exit in the tray menu to close it.
- After an "update available" notification, clicking any later Shelves notification opened Settings too. Only the update notification does now.
- Shelves stopped responding while Windows asked for admin rights to add or remove "New shelf" in the desktop's menu. It now keeps working while the prompt is up.
- The mouse wheel over a number box in Settings stepped the value twice per notch. It steps once now.

## [1.2.3] - 2026-12-01

### Fixed
- Dragging icons out of a shelf onto the Recycle Bin, a folder or a program on the desktop just put them back on the desktop. They now go in the bin, move into the folder or open with the program, as when dragged from the desktop, and the target lights up while you drag.
- Icons dropped on the Recycle Bin (or a folder or program) after the drag had passed over another window stayed where they were. They now go in the bin as on Windows' own desktop.
- Dragging icons over the Recycle Bin, a folder or a program now shows what the drop will do beside the mouse ("Move to Recycle Bin", "Copy to …", "Open with …"), as Windows does.
- Desktop icons went back to a column on the left after restarting Shelves or Windows. Shelves now keeps where each icon sits and puts it back.
- A game or app that changed the display mode could leave its picture stuck on the desktop. Shelves now has the desktop repaint itself after every display change.

## [1.2.2] - 2026-11-29

### Fixed
- The Recycle Bin's icon on the desktop Shelves draws, and in shelves, now changes when the bin is emptied or filled.

## [1.2.1] - 2026-11-29

### Fixed
- Exiting or restarting Shelves could push visible desktop icons into other cells: a hidden icon went back to its old spot even when another icon now sat there, and Windows' grid then moved one of them aside. A spot counts as taken whenever any icon is in that cell.

### Added
- Ctrl+Shift+C copies the selected icons' paths, as Explorer's "Copy as path" does (on the desktop Shelves draws and in shelves).

## [1.2.0] - 2026-11-21

### Added
- Shelves can draw the desktop icons itself (tray menu or Settings, General: "Shelves draws the desktop icons"). Windows' own icons are hidden while it runs, so nothing Windows does when an icon is dropped can shuffle them. Icons are selected, opened, renamed, cut, copied, dragged (several at once, each at its own spot), dropped on folders, the Recycle Bin or other apps, and get the real right-click menus, the desktop's own menu included. Windows' icons come back when Shelves exits.
- While icons are dragged with "Align icons to grid" on, the cells they would land on light up.
- Show grid slots while moving icons (tray menu or Settings, General): faint outlines of the grid's cells while icons are dragged.
- Windows' own right-click menus in Shelves follow dark mode.

### Fixed
- Refresh from the desktop's menu put moved icons back: Windows brings every hidden icon back for a moment and bumps the others aside. Shelves now puts them back where they were.
- Moving icons twice in a row could throw them back toward where an earlier drag started, or far across the desktop. Each drag now only undoes its own drop, and the grid ignores shelved icons Explorer shows for a moment.
- Dropping an icon froze the desktop for over a second: Shelves waited on Explorer for every hidden icon it put back, and redrew every shelf each time. A drop now settles in about a third of a second.
- Moving icons on the desktop pushed other icons aside and could leave the moved ones somewhere else: while Windows handles a drop it pulls every hidden icon on screen and shuffles the rest to make room. Shelves now keeps the screen still through that, puts the dragged icons where they were dropped and every other icon back where it was.
- Dragging an icon out of a shelf onto the desktop asked about a file that "already exists": Windows treated it as a file move. Shelves now moves icons to the desktop or into another shelf itself, and only hands the drag to Windows over another app.
- "Align icons to grid" pulled every hidden icon back onto the desktop: Windows will not let icons sit off screen while it is on. Shelves now takes the setting over while it runs and snaps icons to the grid itself, and hands it back to Windows when it exits. It is in the tray menu and in Settings, General, and turning it on from the desktop's menu works too.

## [1.1.2] - 2026-11-21

### Fixed
- Moving an icon on the desktop could make another icon jump to a corner, or the dragged one snap back: Shelves sometimes re-hid the wrong icon after files were added or removed.
- "Align icons to grid" can stay on: hidden icons each get their own spot, so Windows no longer spreads them back over the desktop.

## [1.1.1] - 2026-11-18

### Fixed
- Start with Windows works again on recent Windows 11 builds, which skip a startup entry unless it is also marked as enabled in Windows' startup list. Turning it on now writes that mark too.

## [1.1.0] - 2026-11-17

### Added
- "New shelf" in the desktop's own right-click menu (Settings, General; Windows asks for admin rights once).
- Import from a Fences backup file: its daily snapshots or a .reg export of its settings.
- Pin a shelf open so it never rolls up.

### Changed
- The tray menu's first line reads "Shelves v" and the version.

## [1.0.1] - 2026-11-17

### Added
- Start with Windows in the tray menu.

## [1.0.0] - 2026-11-17

The first release.

### Added
- Shelves that hold your real desktop icons, with Windows' own icons, Explorer's right-click menu, rename, delete and drag and drop.
- Draw a shelf by right-dragging on the empty desktop.
- Roll up by double-clicking the title, and hover to peek inside. Rolling up is animated and happens as soon as the mouse leaves.
- Docking to all four screen edges. Side shelves roll into a vertical tab with a sideways title facing the screen edge.
- Tabs inside a shelf, each with its own icons or folder. Drag a tab to move it; the others slide aside.
- Folder portals that show a folder's contents live.
- Colour and opacity for all shelves, and per shelf from its menu.
- Double-click the empty desktop to hide everything.
- Frosted glass from a blurred copy of the wallpaper, in Windows' dark or light theme.
- Icon labels get the desktop's shadow when Windows' "drop shadows for icon labels" is on.
- Multi-monitor layouts that survive resolution, scaling and taskbar changes.
- Daily and manual snapshots, and Restore desktop.
- Import from Stardock Fences.
- Settings in English and Arabic, start with Windows, and automatic updates from GitHub Releases.

[1.1.2]: https://github.com/medovanx/shelves/releases/tag/v1.1.2
[1.1.1]: https://github.com/medovanx/shelves/releases/tag/v1.1.1
[1.1.0]: https://github.com/medovanx/shelves/releases/tag/v1.1.0
[1.0.1]: https://github.com/medovanx/shelves/releases/tag/v1.0.1
[1.0.0]: https://github.com/medovanx/shelves/releases/tag/v1.0.0
