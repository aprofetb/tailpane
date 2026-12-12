# Changelog

## Unreleased

Fixes:

- "Color whole line" now highlights a line even when the matching text is offscreen to the right.
- Highlight rules and Find now color a match that is cut off by the right edge of the pane, and a
  rule ending in `$` no longer treats the pane edge as the end of the line.

## 0.8.0 (2026-12-09)

Security:

- Updated the RSA library used for SSH connections to address CVE-2023-49092.

New:

- Copy on select (Settings › Behavior, off by default): text selected with the mouse goes to the
  clipboard when you release the button, without Ctrl+C. Ctrl+A (select all) still needs Ctrl+C.

## 0.7.1 (2026-12-01)

Fixes:

- The "Imported tab, not started" panel now follows the pane's zoom, and scrolls when the pane is
  too small to show it all, so Run can always be reached.

## 0.7.0 (2026-11-25)

Security:

- Importing a `.tailpane` file made by someone else no longer runs, connects or opens anything without
  asking:
  - Imported tabs that run a command, connect over SSH or open a network path (`\\server\share`)
    no longer start when their workspace opens. Each shows what it would do and a Run button
    (Edit… in the tab menu also starts it). The import screen lists these tabs before you import.
  - An imported host with the same id as one of yours but another server, user or sign-in is added
    as "Name (imported)" instead of replacing yours, so your saved password never goes to another
    server. The same for a snippet with another command. Passwords in the file are only stored for
    the hosts imported with it.
  - Trusted host keys from the file are listed before importing, and a key is not added for a host
    that already has one here.
  - Encrypted files that ask for absurd key-derivation work are refused (they could freeze the app).
- A host already trusted with one kind of key that now offers another kind gets a clear warning
  ("New kind of host key") instead of the first-connection question.
- SSH snippets: placeholder values can no longer break out of their quotes. PowerShell's typographic
  quotes (’ ‘) are escaped too, the Get-Content preset runs as an encoded script, and the POSIX
  presets quote `{lines}`, `{unit}` and `{container}`. Saved tabs and snippets that use the old preset
  text are updated.
- The rotating-log reset sequence only works with a token unique to the tab, so a line in a log can no
  longer clear the tab. Other streams (commands, `tail -F`) no longer react to it at all.
- Workspace names like CON or NUL (reserved by Windows) get a safe folder name.

New:

- Tab colors: right-click a tab or a pane header › Color (None, Blue, Cyan, Green, Yellow, Red,
  Magenta) puts a slim colored bar beside the log's title in the tab strip or list, the pane header,
  floating copies and PiP windows, so related logs (e.g. all API logs) are easy to spot in a mixed
  grid. The colors are the theme's six accent colors (Settings › Themes edits them), so they adapt
  to light, dark and custom themes. Saved with the tab: it survives moves, renames, restarts,
  workspace export/import and duplicating a workspace.
- "All panes" button in the Find and Filter bars: every visible pane and floating copy gets the same
  text and options. With it on, Enter / F3 / Shift+F3 step every pane to its own next or previous
  hit, and closing the bar (or removing the filter) does so in all of them; switching the button off
  leaves each pane with what it has. A tab shown later picks the search up when it comes into view;
  hidden tabs do no work. PiP windows keep their own find and filter. Commands "Find in all panes"
  and "Filter all panes" open the bar with the button on (no keys by default).
- Shorten lines (Settings › Highlighting): rules that show a shorter text for the lines a pattern
  matches. Each rule is a regex and a "Show as" text with `$1`, `$2`… for the pattern's groups, e.g.
  to drop the thread name and the package prefix of a Java log line. Display only: the log is not
  changed, and lines no pattern matches stay as they are. Find, Copy and Save lines use the shortened
  text; the filter still matches the whole original line. A "Try it" box shows what a pasted line
  becomes. Right-click a log › Show original lines (this pane) turns the rules off for one pane,
  floating copy or PiP window (saved with the tab; no keys by default).
- Settings › Appearance › Interface scale (80 % to 200 %, default 100 %): makes everything in Tailpane
  larger or smaller (buttons, tabs, menus, dialogs, PiP windows and log text alike) on top of Windows'
  display scaling, for Tailpane only. It applies at once to every open window; Font size and per-pane
  zoom stay relative to it. A change to GPUI's Windows backend, kept in `vendor/` (see
  `vendor/README.md`). Also in the title bar's theme menu › Interface scale, which also has "Larger
  interface" and "Smaller interface" (one step up or down; no keys by default, assign them in
  Settings › Keyboard shortcuts).

Fixes:

- Interface text uses US spelling (Color, Behavior).
- A filter in a pane whose log is not growing showed "scanning 0%" and no lines until the mouse moved
  over the pane (e.g. filters restored at start): the pane now redraws while its filter scans.
- Settings rows with many choices (Theme, Interface scale) wrap onto a second line in a narrow window
  instead of running past the right edge.

## 0.6.0 (2026-11-19)

Performance:

- Idle CPU is about a tenth of what it was: an open window with nothing changing no longer wakes up
  at every screen refresh (120 times a second on a 120 Hz display). Measured with 10 files open:
  1.1-1.6 % of a core before, 0.1-0.2 % after. The window still updates at once when a log grows or
  you move the mouse or type. This is a change to GPUI's Windows backend, kept in `vendor/`
  (see `vendor/README.md`).
- Efficiency mode while minimized: with the main window minimized and no picture-in-picture window
  open, Tailpane switches itself to Windows' Efficiency mode (low priority, power saving; the leaf in
  Task Manager) and back when the window is restored. Logs are still followed. On by default;
  Settings › Behavior › Efficiency mode while minimized turns it off.

New:

- Save lines to a file: right-click the log › Save selection to file… or Save shown lines to file…
  (all lines of the pane; with a filter on, only the matches; after Clear view, only the lines since).
  Written in the background as UTF-8 with Windows line ends, so a large log does not freeze the
  window; a notification says how many lines went where. Shortcuts: Ctrl+S (shown lines) and
  Ctrl+Shift+S (selection).
- The filter (eye) of each pane, floating copy and PiP window remembers its last "Show lines
  containing…" and "Hide lines containing…" texts and the Aa and regex options: closing the filter
  shows all lines again, reopening it brings them back and applies them. Also after a restart,
  where a filter that was switched off stays off.
- Grid menu › Rearrange the panes you have: Tile evenly (a near-square grid of equal cells:
  4 panes → 2 × 2, 5 → 3 + 2, 7 → 3 + 2 + 2), All in columns, All in rows, and Equal sizes (keeps
  the arrangement and resets every divider). Each pane keeps its tab.
- Shift+End scrolls a pane to the end of the longest line on screen (the opposite of Shift+Home);
  also "Scroll to line end" in the log's right-click menu.
- Edit a tab's source on the spot: Edit… in the session info dialog and in the tab menu opens the
  form used to open that kind of tab, pre-filled. SSH logs: host, snippet, parameters and title;
  commands: the command line; files: pick another file. Saving keeps the tab in its place with its
  filter and view settings and restarts it with the new source (only if the source changed). If
  another tab already shows that source, Tailpane switches to it instead.
- Right-click a pane header for a menu: the shown tab's Edit, Rename, Encoding, Restart / reconnect,
  Info, Floating copy, Picture in picture (and Copy path, Reveal in Explorer for files); open a file,
  remote log or command in that pane; split right or down; close the pane; close the tab.
- Rotating logs whose name changes (e.g. TomEE's `catalina.2026-11-18.log`): a tab that follows the
  last file, in name order, matching a pattern in a folder (`catalina.*.log`). When a later one
  appears (at midnight, or while the PC was asleep or hibernating) the tab switches to it and starts
  over; no restart or refresh needed. Open it from the + menu, an empty pane ("Rotating log…") or a
  pane menu; "Pick a file…" fills in the folder and a pattern made from the file's name, and the form
  shows which file would be followed. The status bar, tab tooltip and session info name the file
  followed now; Edit… changes the folder or pattern.
- The same for remote logs: a new built-in SSH snippet "PowerShell: newest file matching a pattern
  (follows rotation)" with `{folder}`, `{pattern}` and `{tail}`. A script on the Windows server follows
  the last matching file in name order and moves to the next one when it appears; the tab starts over
  with a "now <file>" line. After a reconnect (e.g. the PC woke up) the tab starts over with the last
  `{tail}` lines of the newest file, so it never stays on yesterday's file. Existing snippet lists get
  it once (a built-in snippet you delete stays deleted). It works whichever shell the SSH server runs
  commands with: the first version of this snippet failed with parse errors on servers whose shell is
  PowerShell; snippet lists and tabs made with it are upgraded automatically.
- Snippets can hold a PowerShell script in a `{script: ...}` block: it is sent base64-encoded, so `$`
  and quotes in it need no escaping for the server's shell (cmd or PowerShell).
- Commands (SSH or local) can clear their tab by printing `ESC ] tailpane;reset;NAME BEL`.
- + menu: Restart tabs on screen, Restart all tabs (no keys by default; assign them in Settings ›
  Keyboard shortcuts).
- Copy buttons on the remote log form's "Will run" preview and on every command, path and parameter
  row of the session info. For commands they copy the command exactly as sent (a `{script: ...}`
  block base64-encoded), ready to paste into a terminal on the server.

Fixes:

- With many tabs on top (or a narrow window), the tabs pushed the title bar buttons (grid, pin, tab
  position, theme, settings) and even minimize, maximize and close out of the window. Those buttons
  now always keep their place; the tab strip takes the room left and scrolls (mouse wheel over the
  tabs), and "+" stays visible right after it. Long workspace names are shortened in the title bar
  (full name in the tooltip).
- The mouse wheel over the tabs scrolls the tab list (top or left); the active tab is scrolled into
  view when it changes (e.g. a new tab, or one chosen from a pane).

## 0.5.1 (2026-11-17)

New:

- Settings › Keyboard shortcuts: every action with its keys; change, add, remove or reset them (one
  or all), search, "Changed only". Recording takes chords (Ctrl+K then W); keys already used by
  another action move to the new one. Changes apply at once, and button tooltips and menus show the
  current keys.
- Where horizontal and vertical borders meet, drag the junction to move them all at once (the
  borders that meet there light up on hover and while dragging; snapping and Alt work as for single
  borders).
- The title bar's theme button opens a menu with every installed theme (and the theme editor)
  instead of toggling light/dark. Light/dark toggling is still available as a keyboard shortcut
  (Settings › Keyboard shortcuts).
- Title bar: the Grid button is icon-only like the others, "Show tabs on top" has a matching icon,
  and there is space between the app name and the workspace color dot.

Fixes:

- If another program (e.g. antivirus) briefly had a settings, workspace or hosts file open, it was
  read as missing and Tailpane started with defaults, which the next save would write over the real
  file. Reading and saving now wait for the file (up to about 2 s).
- A tab's filter came back after a restart with only its "show" text: the "hide" text and the match
  case and regex options are now restored too (also in floating copies and PiP windows).
- At some zoom levels (depending on font size and display scaling) the selection and the
  current-line highlight drifted away from the text.
- Dragging a scrollbar (horizontal or vertical) also selected the line under it.

Other:

- The SSH tests and the local test server generate their keys at run time; no keys are kept in the
  repository.

## 0.5.0 (2026-11-16)

Profiles and saved layouts are replaced by one idea: workspaces.

- A workspace is a set of tabs and a grid (with floating copies and PiP windows), saved automatically.
  Each open workspace has its own window; several can run side by side.
- Workspace menu in the title bar: switch to another workspace in this window (it opens in the same
  place), open one in a new window, new, duplicate, rename, color, manage.
- Each workspace can have a color; its window's title bar is tinted with it.
- Settings are shared by all workspaces.
- The Layout menu is now Grid: arrangements only (2 columns, 2 x 2, ...).
- Settings > Profiles is now Settings > Workspaces (switch here, open in a new window, color,
  duplicate, rename, delete, startup workspace).
- Settings > Behavior: "Restore tabs and grid on start" and "Open at startup" are gone (workspaces
  always reopen as you left them).
- Command line: `--workspace NAME` (`--profile` still works).
- Import/Export: settings, workspaces (with colors), hosts, host keys, themes. Files from older
  versions still import; their saved layouts become workspaces.
- Export stops with a message if a saved password cannot be read, instead of leaving it out.
- The exe no longer needs the Visual C++ Redistributable (the C runtime is built in).
- MIT license. Releases are built and published by GitHub Actions (zip, exe, SHA-256 checksums).
- Upgrading: profiles become workspaces, saved layouts become workspaces named after the layout, and
  the settings of the profile used last become the shared settings. The old per-profile settings are
  kept as `settings-before-0.5.json`, the old layouts folder as `layouts-before-0.5`.

## 0.4.5 (2026-11-16)

- The tab menu and the pane header tooltips show the shortcuts for Floating copy (Ctrl+Shift+N)
  and Picture in picture (Ctrl+Shift+P).

## 0.4.4 (2026-11-16)

- Fix: an empty bubble followed the mouse while dragging a grid divider.

## 0.4.3 (2026-11-16)

- Dragged grid dividers snap to any parallel divider within 8 px, so panes in different rows (or
  columns) line up exactly. Hold Alt while dragging to place a divider freely.
- A dragged divider's center now stays exactly under the mouse.

## 0.4.2 (2026-11-16)

- Merge panes from different splits: on a divider between two rows of panes (or two columns),
  middle-click or Ctrl+click where it runs between the two panes to merge them into one tall (or
  wide) pane; the other panes stay stacked. Example: [a | x] over [b | y] becomes [a / b] | x.
- Fix: after splitting a pane with its header button, the new pane is the focused one (clicking a
  tab now fills it instead of replacing the original pane's log).
- Fix: closing a pane with its header button no longer leaves the focus on the removed pane.

## 0.4.1 (2026-11-16)

- Floating copies open expanded over the grid; the new expand/shrink button (or a double-click on
  the header) switches between that and the movable, resizable card.
- Fix: the title bar buttons (pin, light/dark, tab position) did nothing until something in the
  window had the keyboard focus (e.g. after a PiP window opened). Shortcuts and menu items had the
  same problem; the window now keeps the focus inside the app when nothing else has it.

## 0.4.0 (2026-11-16)

- Floating copy of a tab: a movable, resizable card over the grid with its own find, filter, wrap,
  zoom and follow (pane header button, tab menu, Ctrl+Shift+N). Several at once.
- Picture in picture: a tab in a small borderless window that stays on top of other apps, without a
  taskbar button (pane header button, tab menu, Ctrl+Shift+P, or from a floating copy). Its own
  filter (the bar folds into a chip), opacity, and a border flash on new lines (any line, or only lines
  it shows); "show in Tailpane" and close buttons. Defaults in Settings › Behavior.
- Floating copies and PiP windows are restored with their position, size and view settings.
- Keep the main window on top of other apps: title bar pin, Ctrl+Shift+A, Settings › Behavior.
- Merge two panes: middle-click or Ctrl+click the divider between them. An empty pane gives its space
  to the other side; if both show a log, a dialog asks which one stays (the other tab stays open).
- Closing the main window now quits Tailpane (PiP windows included).
- Fix: pressing Enter in the remote log dialog opened nothing and closed the dialog; it now opens the
  log (or keeps the dialog open and says what is missing).
- Fix: "Open remote log…" in SSH hosts now preselects the host selected there.
- Enter in the SSH hosts form saves the host instead of closing the dialog.

## 0.3.2 (2026-11-16)

Fixes from two code reviews.

- Command tabs run in a Windows job object: closing the tab ends the whole process tree (e.g. a
  shell and the program it started), not just the direct child.
- Wrapped lines no longer overlap, and the newest lines stay visible at the bottom while following.
- Find from the top of a file now finds a match on the first line.
- Find and filter on files in legacy encodings (UTF-16, windows-1252, …) match non-ASCII text.
- Command/SSH output: the encoding is detected from the first output (BOM, UTF-16) and kept when the
  buffer is compacted; a search interrupted by a reset or compaction is retried.
- A stream that drops old lines no longer shifts the view in filtered or cleared panes.
- Spool cleanup only removes buffers that no other Tailpane window has open.
- Snippet values are inserted once (a value containing `{name}` is not expanded again), and single
  quotes in values are escaped inside single-quoted arguments (PowerShell `''`, POSIX `'\''`).
- Dragging a grid divider to the edge keeps both panes visible (also for very small splits).
- The pane header highlight for Find/Filter updates when the bar is closed with Esc.
- Profiles: names that differ only in punctuation or Unicode case no longer share an instance or
  collide on disk; duplicate names stay within the length limit; a failed case-only rename is
  rolled back; "already open" profiles that have just closed are started instead.
- Settings › Profiles no longer reads the disk on every redraw; running status refreshes every 2 s.
- Ctrl+L behaves like Ctrl+Shift+F: it opens the filter (or moves to it); Esc closes it.

## 0.3.1 (2026-11-15)

- Settings › Profiles: open, create, duplicate (settings and tabs), rename, delete profiles; startup
  profile moved here. Rename/delete are refused while a profile is open.
- Ctrl+Shift+F only opens the filter (or moves to it); Esc closes it. Closing the filter keeps the
  keyboard focus in the pane.
- Find, Filter and Wrap buttons are highlighted while active; Wrap uses an icon.
- Appearance › Labels on pane buttons (off by default) shows text next to header icons.

## 0.3.0 (2026-11-15)

- Theme editor (Settings › Themes): live preview, save as theme file, edit or delete user themes;
  accent hover/pressed shades derived automatically.
- Import/Export (Settings › Import / Export) of settings, hosts and snippets, layouts, host keys and
  themes; SSH secrets optionally included, encrypted with Argon2id + XChaCha20-Poly1305.
- The pane filter button is icon-only again.

## 0.2.2 (2026-11-15)

- New theme: Dim (soft dark), lower contrast than Dark.
- Fix: switching back to Light/Dark after another theme kept that theme's colors (the built-in
  themes were dropped whenever the themes folder was reloaded).
- Fix: a tab's new-line count now clears as soon as it is shown or scrolled to the end, even when
  no new lines arrive.
- The pane filter button is labeled "Filter".
- Instances that use a different settings folder (TAILPANE_HOME) no longer share profile locks.

## 0.2.1 (2026-11-15)

- Session info dialog: (i) button in each pane header, tab menu › Info…, Ctrl+I. Shows the file path
  and size, or the SSH host, user, auth method, snippet, parameters, exact command and reconnect
  command; live status, lines and size; copy buttons; Reveal in Explorer for files.
- The local test SSH server listens on port 2299 by default (port configurable).

## 0.2.0 (2026-11-15)

- Profiles: separate tabs, grid and settings per profile, one window per profile running side by side;
  a picker when another instance is running; `--profile NAME`; startup profile setting.
- Per-pane wrap toggle (Wrap button, Alt+Z) and text zoom (-/+/reset, Ctrl+= / Ctrl+- / Ctrl+0,
  Ctrl+wheel), saved with each tab.
- Horizontal scrollbar in each pane; Shift+Home scrolls back to the first column.
- Editor-like selection: drag for text across lines, Alt+drag for a rectangle, gutter for whole lines,
  double-click word, triple-click line; dragging past the edge scrolls.
- Open a file, remote log or command directly into a pane: buttons and right-click menu on empty panes,
  replace menu in busy pane headers (also "show tab here").
- Dialog inputs get keyboard focus when the dialog opens (Go to line, Save layout, Rename, Run command,
  Open remote log, SSH hosts).
- App icon (exe, window, taskbar, title bar).

## 0.1.0 (2026-11-15)

First version.
