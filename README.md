# Tailpane

A fast log tail viewer for Windows 11: many logs at once, in tabs and a grid you arrange, local or
over SSH, light on CPU and memory. One small exe, nothing to install.

![Tailpane with four logs in a grid, colored tabs and an error filter](docs/screenshot.png)

**Download:** the latest zip or exe from [Releases](https://github.com/aprofetb/tailpane/releases)
(Windows 11, x64). See [Run](#run) and the [code signing policy](#code-signing-policy).


- One tab per log, in a global tab list on top or as a vertical list on the left (Ctrl+Shift+B).
- Tabs that get new lines show a dot and a count; the view never switches by itself. The count clears
  when the log is visible in a pane and scrolled to the end.
- A grid of panes shows several logs at once. Build it by dragging tabs (or pane headers) onto a pane:
  the outer quarter of each side splits, the middle replaces or swaps; the grid edges add full-width or
  full-height panes. A preview shows where it will land. Dividers are draggable and snap to other
  dividers within 8 px so rows and columns line up (hold Alt to place freely); drag the point where
  horizontal and vertical dividers meet to move them together; middle-click (or
  Ctrl+click) a divider to merge the two panes beside it (an empty pane just gives up its space; if
  both show a log you choose which one stays). On a divider between two rows of panes (or two
  columns), click where it runs between the two panes to merge: they become one tall (or wide) pane
  and the rest stays stacked, e.g. [a | x] over [b | y] becomes [a / b] | x.
- Floating copy of a tab (pane header button, tab menu, Ctrl+Shift+N): opens expanded over the grid,
  with its own find, filter, wrap and zoom; shrink it to a card you can move and resize. Several at once.
- Picture in picture (pane header button, tab menu, Ctrl+Shift+P): a small window that stays on top
  of every app, to keep an eye on one log while you work elsewhere. Details below.
- Keep the main window on top of other apps: title bar pin (Ctrl+Shift+A).
- Workspaces: named sets of tabs and grids (e.g. Test and Prod), saved automatically, each in its own
  window side by side, with an optional color to tell the windows apart. Details below.
- Remote logs over SSH: host profiles (password or key file, secrets in Windows Credential Manager),
  command snippets with `{placeholders}`, host-key check, automatic reconnect.
- Local command tabs (output of any command, e.g. `kubectl logs -f`).
- Rotating logs whose name changes, e.g. TomEE's `catalina.2026-11-18.log`: give a folder and a
  pattern (`catalina.*.log`) and the tab follows the last matching file in name order, switching to
  the next one when it appears (at midnight, or while the PC was asleep). + menu › Open rotating
  log, or "Rotating log…" in an empty pane; "Pick a file…" fills in the folder and a pattern made
  from the file's name.
- Light, Dark and Dim (soft dark) themes, follow-system, and extra themes as JSON files. Pick one
  from the theme button in the title bar.
- Theme editor (Settings › Themes): start from any theme, change colors with a live preview, save.
- Interface scale (Settings › Appearance, 80 % to 200 %): makes everything in Tailpane larger or
  smaller, buttons, tabs, menus and log text alike, on top of Windows' display scaling. Applies at once.
  Also in the title bar's theme menu › Interface scale, and as "Larger interface" / "Smaller
  interface" (one step; no keys by default, assign them in Settings › Keyboard shortcuts).
- Shorten lines (Settings › Highlighting): rules that show a shorter text for the lines a pattern
  matches, e.g. drop the thread name and the package prefix. Display only; see "Shorten lines" below.
- Import/Export (Settings › Import / Export): one `.tailpane` file with settings, hosts, workspaces,
  host keys and themes; SSH passwords optionally included, encrypted with an export password.
- Find, include/exclude filter, highlight rules, go to line, clear view.
- Tab colors: right-click a tab or a pane header › Color to give a log a slim colored bar beside
  its title (in the tab strip or list, the pane header, floating copies and PiP windows), e.g. blue
  for every API log and magenta for the workers. The six colors are the theme's accent colors, so
  they follow light, dark and custom themes. Saved with the tab.
- "All panes" button in the Find and Filter bars: every visible pane and floating copy gets the same
  text and options; next / previous / close act on all of them. Each pane steps to its own next hit.
  A tab shown later picks the search up when it comes into view; hidden tabs do no work. PiP windows
  keep their own find and filter. Commands "Find in all panes" and "Filter all panes" open the bar
  with the button on (no keys by default; Settings › Keyboard shortcuts).
- Text selection like an editor: drag selects characters, Alt+drag a rectangle, the line-number
  gutter selects whole lines, double-click a word, triple-click a line.
- Per pane: wrap long lines, text zoom (+/-), horizontal scrollbar, and a menu to open a file, a
  remote log or a command directly into that pane (or show another tab there).
- Session info per pane (the (i) button): file path and size, or SSH host, user, auth method, snippet,
  parameters and the exact command run (and the reconnect variant), with copy buttons.
- Edit a tab's source on the spot (Edit… in the session info or the tab menu): the same form used to
  open it, pre-filled. SSH logs: host, snippet, parameters, title; commands: the command line; files:
  pick another file. The tab keeps its place, filter and view settings and restarts with the new source.

## Run

Download the zip (or the single exe) from the Releases page, or build it (below). It is one file with
nothing to install, and it does not need the Visual C++ Redistributable. The exe is not signed yet, so
Windows may show a SmartScreen warning the first time: More info › Run anyway.

Open files with Ctrl+O, by dropping them on the window, from an empty pane's buttons, or with
`tailpane.exe file1.log file2.log`.

## Workspaces

A workspace is a set of tabs and a grid, with its floating copies and PiP windows. Everything you
change is saved automatically. Each open workspace has its own window, so e.g. Test and Prod can run
side by side. Settings, SSH hosts, trusted host keys and themes are shared by all workspaces.

- The workspace name in the title bar opens its menu: switch to another workspace in this window
  (it opens where this window is), open one in a new window (an open one comes to the front), new,
  duplicate (tabs, grid, floating copies, PiP windows, color), rename, color, manage.
- A color tints the title bar of that workspace's window.
- The Grid menu arranges the panes (2 columns, 2 × 2…); the tabs stay. It can also rearrange the
  panes you already have, each keeping its tab: Tile evenly (a near-square grid of equal cells:
  4 panes → 2 × 2, 5 → 3 + 2), All in columns, All in rows, and Equal sizes (the arrangement stays,
  every divider goes back to equal shares).
- Starting Tailpane with no window open opens the last used workspace, or the one chosen in
  Settings › Workspaces › Startup workspace.
- Starting it while a window is open shows a picker: choose a workspace (an open one is brought to the
  front) or create a new empty one. "+" menu › Open a workspace in a new window… does the same.
- `tailpane.exe --workspace Prod [files…]` opens that workspace directly (creating it if needed); if it
  is already open, the files are handed to that window. `--profile` still works.
- Settings › Workspaces lists all workspaces: switch here, open in a new window, color, duplicate,
  rename, delete, startup workspace. Workspaces open in another window cannot be deleted.

Coming from 0.4 or older: profiles become workspaces (with their tabs, grid, floating copies and PiP
windows), and saved layouts become workspaces named after the layout. The settings of the profile used
last become the shared settings; each profile's old settings file is kept as
`settings-before-0.5.json`, and the old layouts folder as `layouts-before-0.5`.

## Keyboard

Default shortcuts below. Change, add or remove them in Settings › Keyboard shortcuts: search,
"Changed only", reset one or all. Press the new keys (a second key within a second makes a chord,
e.g. Ctrl+K then W); keys already used by another action move to the new one.

| Keys | Action |
|---|---|
| Ctrl+O / Ctrl+Shift+O / Ctrl+Shift+R | Open file / remote log (SSH) / local command |
| Ctrl+W, Ctrl+Shift+T | Close tab, reopen closed tab |
| Ctrl+Tab, Ctrl+Shift+Tab (Ctrl+PgDn/PgUp) | Next / previous tab |
| Ctrl+\\ , Ctrl+Shift+\\ , Ctrl+K W, F6 | Split right, split down, close pane, next pane |
| Ctrl+Shift+B | Tabs on top / on the left |
| Ctrl+, | Settings |
| Ctrl+F, F3, Shift+F3, Esc | Find, next, previous, close bars / clear selection |
| Ctrl+Shift+F or Ctrl+L | Open the filter (show / hide lines); Esc closes it. Reopening brings back the last texts, Aa and regex |
| End, Home, PgUp/PgDn, Up/Down | Follow end, top, page, line |
| Ctrl+G | Go to line |
| Ctrl+I | Session info for the focused pane (also the (i) button in each pane header) |
| Ctrl+Shift+N / Ctrl+Shift+P | Floating copy / picture in picture of the focused pane's tab |
| Ctrl+Shift+A | Keep the window on top of other apps (title bar pin) |
| Ctrl+C, Ctrl+A | Copy selection, select all |
| Ctrl+S / Ctrl+Shift+S | Save shown lines / the selection to a file |
| Alt+Z | Wrap long lines in this pane |
| Ctrl+= / Ctrl+- / Ctrl+0, Ctrl+wheel | Zoom this pane in / out / reset |
| Shift+Home / Shift+End | Scroll back to the first column / to the end of the longest line on screen |
| Ctrl+K Ctrl+K | Clear view (show only lines that arrive from now on) |

Mouse: drag to select text (Alt+drag for a rectangle), click or drag on the line numbers to select
whole lines, Shift+click to extend, double-click for a word, triple-click for a line. Text selections
copy the displayed text (tabs as spaces); whole-line selections copy the original lines. Turn on
Settings › Behavior › Copy on select to copy a mouse selection when you release the button, without
Ctrl+C (off by default). In wrapped panes selection is by whole lines. Right-click for a menu. Middle-click a tab
to close it, right-click a tab for edit, rename, encoding, reconnect, copy path, reveal in Explorer, etc.
Right-click a pane header for the same tab actions plus pane ones (open here, split, close pane).
The + menu also has Restart tabs on screen and Restart all tabs (files reopen, commands run again,
SSH logs reconnect); give them keys in Settings › Keyboard shortcuts if you use them often.
Scrolling up pauses following; scrolling back to the end resumes it.

Save lines to a file: right-click the log › Save selection to file… or Save shown lines to file….
"Shown lines" are all lines of the pane, not just the ones on screen: only the matches while a filter
is on, and only the lines after a Clear view. The selection is saved as Copy would copy it. The file
is UTF-8 with Windows line ends. Shortcuts: Ctrl+S (shown lines), Ctrl+Shift+S (selection).

## Floating copies and picture in picture

Both are extra views of a tab: the log is read once, however many views show it. The tab's grid pane
is not affected, and a log shown in a floating copy or PiP window counts as seen while that view
follows the end.

**Floating copy**: drawn over the grid, with the same buttons as a pane (follow, find, filter, wrap,
zoom, info). It opens expanded (the whole grid area, with a margin) for a good look right now. The
expand/shrink button, or a double-click on its header, switches to a card: drag its header to move it
and its bottom-right corner to resize it; click it to bring it to the front. The PiP button turns it
into a PiP window with the same filter.

**Picture in picture**: a borderless window that stays above all apps and has no taskbar button. Drag
its header to move it, drag an edge to resize it. Header buttons: follow, filter (click again to fold
the filter bar into a small chip while the filter keeps working), ⚙ options, show in Tailpane, close.
Options per window:
- Opacity (20–100%).
- Flash: the border lights up briefly when new lines arrive, either for any new line or only for
  lines the PiP shows (its filter matches). Defaults for new windows: Settings › Behavior.

Floating copies and PiP windows come back with their position, size and filter when Tailpane starts.
Closing the main window closes them too; closing the tab closes its copies.

## Remote logs (SSH)

1. Settings › Remote › Manage hosts (or Ctrl+Shift+O with no hosts yet): name, host, port, user, and a
   password or a key file (with optional passphrase). Secrets are stored in Windows Credential Manager
   under `Tailpane/ssh/<id>`, never in Tailpane's files.
2. Ctrl+Shift+O: pick the host and a snippet, fill the placeholders, check the "Will run" preview.
3. On first connection Tailpane shows the server's key fingerprint and asks whether to trust it.
   Trusted keys go to `known_hosts` (OpenSSH format). A changed key is refused.

The command runs on an SSH exec channel without a terminal; its output becomes the tab. If the
connection drops, Tailpane reconnects with backoff (1 s up to 30 s) and runs the snippet again with
`{lines}` set to `0`, so earlier lines are not repeated; marker lines show where this happened.
If the remote command exits by itself, the tab shows that and stops (right-click › Restart / reconnect).

Built-in snippets (editable in Settings › Remote):

- PowerShell (Windows hosts such as Bitvise SSH Server):
  `powershell.exe -NoLogo -NoProfile -NonInteractive -Command "[Console]::OutputEncoding=[Text.Encoding]::UTF8; Get-Content -LiteralPath '{path}' -Tail {lines} -Wait"`
- PowerShell, newest file matching a pattern (follows rotation): for logs whose name changes, such
  as TomEE's `catalina.2026-11-18.log`. Parameters `{folder}`, `{pattern}` (`catalina.*.log`) and
  `{tail}` (lines of history). A script on the server checks the folder once a second, follows the last
  matching file in name order (not by "last modified", which Windows does not keep current while the
  logger has the file open) and moves to the next file when it appears: the tab starts over with a
  "now catalina.2026-11-19.log" line. After a reconnect (e.g. when the PC wakes up) the tab also
  starts over, with the last `{tail}` lines of the newest file. Works whichever shell the SSH server
  runs commands with (cmd or PowerShell), and in a local command tab too.
- POSIX: `tail -n {lines} -F '{path}'`, plus `journalctl -f` and `docker logs -f`.

New built-in snippets are added once to an existing list; a built-in snippet you delete stays deleted.

A snippet can hold a PowerShell script in a `{script: ...}` block, e.g.
`powershell.exe -NoProfile -Command {script: $d='{folder}'; Get-ChildItem $d}`. The script, with its
placeholders filled in, is sent base64-encoded and decoded on the server, so the server's shell
cannot change it: `$` and quotes need no escaping, whether the SSH server runs commands with cmd or
PowerShell. (A plain `-Command "..."` breaks on a server whose shell is PowerShell, which expands every
`$name` inside the double quotes before `powershell.exe` sees them.) The braces inside must balance.
The "Will run" preview and the session info show the script readable.

Any command can clear its tab by printing `ESC ] tailpane;reset;NAME BEL` (NAME optional, shown in a
marker line); the rotating snippet uses this when it moves to the next file.

## Shorten lines

Settings › Highlighting › Shorten lines: each rule has a pattern (a regex) and a "Show as" text. What
the pattern matches is replaced by the "Show as" text, where `$1`, `$2`… are the pattern's groups
(`${1}` when a letter or digit follows, `$0` = the whole match; empty removes the match). Example:

| | |
|---|---|
| Line | `2026-11-22 15:30:04.611 [http-nio-8191-exec-5] [gtimer] INFO  m.s.io.ws.PublicComplaintProcessor - done` |
| Pattern | `^(\S+ \S+) \[[^\]]*\] \[[^\]]*\] (\w+\s+)(?:[\w$]+\.)*([\w$]+ - .*)$` |
| Show as | `$1 $2$3` |
| Shown | `2026-11-22 15:30:04.611 INFO  PublicComplaintProcessor - done` |

Rules run top to bottom, each on the result of the one before, and replace every match in the line.
Lines no pattern matches stay as they are, so a rule written for one log format leaves other logs
alone. The "Try it" box shows what a pasted line becomes. The log itself is never changed.

- Find, Copy and Save lines use the shortened text (what the pane shows).
- The filter still matches the whole original line, so you can filter by text a rule removed
  (e.g. a thread name).
- Highlight colors apply to the shortened text: a highlight rule for removed text no longer colors.
- Right-click a log › Show original lines (this pane) turns the rules off for that pane, floating
  copy or PiP window; it is saved with the tab. It can get a shortcut in Settings › Keyboard shortcuts.
- With rules on, Find in a very large log is slower: every line searched is shortened first.

## Themes

Settings › Appearance › Theme: Follow system, Light, Dark, or any installed theme. Extra themes are
`*.json` files in `%APPDATA%\Tailpane\themes`; they load immediately and reload when edited. The folder
contains a `README.txt` with a complete example. The format is the gpui-component theme set
(`{"name": ..., "themes": [{"name": ..., "mode": "dark", "colors": {...}}]}`); every color is optional.
Highlight-rule colors come from the theme palette (`base.red`, `base.yellow`, ...), so rules suit any theme.

## Import / Export

Settings › Import / Export writes one `.tailpane` JSON file with any of: settings, SSH hosts and
snippets, workspaces (with their colors), trusted host keys, user themes. Ticking "Include SSH passwords"
asks for an export password (8+ characters); the passwords and key passphrases are then encrypted with
XChaCha20-Poly1305 using a key derived from that password with Argon2id (64 MiB, 3 passes). The rest of
the file is not encrypted. There is no way to recover the export password.

Import shows what the file contains and lets you pick parts. Settings replace the current settings.
Hosts and snippets that match yours are updated; a host with the same id but another server, user or
sign-in, or a snippet with another command, is added as "Name (imported)", so your saved passwords stay
with your hosts. Passwords in the file are stored only for the hosts imported with it. Workspaces are
added (as "Name (imported)" if the name is taken). Host keys are added for hosts that have none yet.
Themes with the same name are replaced. Files exported by 0.4 or older still import (their saved
layouts become workspaces). A wrong password stops the import before anything is changed.

A file from someone else cannot run anything by itself. Before importing, the screen lists the tabs
that run a command, connect over SSH or open a network path, and the hosts whose keys would be
trusted. After importing, those tabs wait: each shows what it would do and a Run button (Edit… in the
tab menu also starts it).

## Theme editor

Settings › Themes: choose a theme to start from, click any color (window, accent, tabs, controls,
log-level colors) to change it; the whole window previews the result. Save writes a theme file to the
themes folder and selects it. Saved themes can be edited again or deleted from the same screen.
Leaving the screen without saving restores the selected theme.

## tail-bench

`target\release\tail-bench.exe` generates test logs and measures the engine:

| Command | What it does |
|---|---|
| `tail-bench gen <file> <MB>` | Writes a synthetic log of that size (timestamps, levels, workers, request ids, some `status=500`) |
| `tail-bench write <dir> <files> <lines/s> <seconds>` | Appends to `live-NN.log` files at a combined rate — a live workload to watch in Tailpane |
| `tail-bench index <file>` | Opens the file with the engine; reports time to the first visible lines, full index time and speed, index memory |
| `tail-bench search <file> <regex>` | Scans the whole file for a regex; reports hits and throughput |

## Settings

Appearance: theme, interface scale, tab position, log font, size, line height, line numbers, wrap, tab width, tab list
width, status bar. Reading: file check interval, background-tab check interval, screen update interval,
busy-log threshold, default encoding (per tab: right-click › Encoding), whole file or last N MB,
longest line shown, strip ANSI color codes, stream buffer size. Behavior: follow on open, keep the
window on top, Efficiency mode while minimized (Windows' low-priority, power-saving mode, used while the main window is minimized and no picture-in-picture window is open; on by default), picture-in-picture defaults, recent files. Workspaces: see above. Highlighting: rules (text or regex, case, color or `#rrggbb`,
whole line), and the Shorten lines rules. Remote: hosts and snippets.

## Files

Everything lives in `%APPDATA%\Tailpane` (override with the `TAILPANE_HOME` environment variable):

| File | Contents |
|---|---|
| `app.json` | Last used and startup workspace |
| `settings.json` | Settings (shared by all workspaces) |
| `workspaces\<name>\workspace.json` | Its tabs (with per-tab wrap and zoom), grid, floating copies and PiP windows |
| `workspaces\<name>\info.json` | Its name and color |
| `hosts.json` | SSH host profiles and snippets (no secrets) |
| `known_hosts` | Trusted SSH host keys |
| `themes\*.json` | Extra themes |

Stream output (SSH, commands) is buffered in `%TEMP%\tailpane-spool`, capped per tab (oldest half
dropped when full) and deleted when the tab closes.

## How following works

- Files are opened with read/write/delete sharing, so the writing program can keep appending, rename
  (rotate), truncate or delete the file while Tailpane has it open.
- The size is polled through the open handle (on-screen tabs every 250 ms, others every 1 s). Windows
  does not update directory metadata while the writer keeps its handle open, so change notifications
  alone would miss lines.
- Once a second the path is checked: a different file under the same name (rotation) is reopened, a
  missing file is waited for, a smaller size means truncation and a reload.
- Rotating logs: once a second the folder is listed and the last name matching the pattern is picked
  (ignoring case; digit runs compare as numbers, so `app.9.log` < `app.10.log`). A different file than
  the one shown replaces it (the tab starts over). If nothing matches, the tab waits and says so. File
  names are used, not the "last modified" time, which Windows does not keep current while the logger
  has the file open.
- Only every 64th line offset is kept: about 2 MB of index for a 1 GB / 9 M line file. While a big file
  is indexed, its last lines are shown immediately.
- Screen updates are batched (at most every 100 ms). When visible logs grow faster than the busy-log
  threshold (100 lines/s by default), updates slow down so each one shows a fresh screenful.

## Build

Requirements: Rust (the version in `rust-toolchain.toml`, MSVC) and Visual Studio C++ build tools with a
Windows SDK. The C runtime is linked statically (`.cargo/config.toml`).

Releases: push a tag `vX.Y.Z` matching the version in `Cargo.toml`; the Release workflow
(`.github/workflows/release.yml`) builds and tests on Windows and publishes the zip, the exe and
SHA-256 checksums with the notes from `CHANGELOG.md`. "Run workflow" builds without releasing.

```sh
scripts/cargo-retry.sh build --release -p tailpane          # target/release/tailpane.exe
scripts/cargo-retry.sh test -p tail-core -p tail-app -p tail-ssh -p tailpane
```

`scripts/cargo-retry.sh` retries only a transient compiler error seen on one development machine (see
`docs/spike-results.md`); plain `cargo` works the same otherwise.

| Crate | Purpose |
|---|---|
| `crates/tail-core` | Engine, no UI: line index, file following, streams, local commands, search, filters |
| `crates/tail-app` | Model, no UI: settings, sessions, grid tree and drop logic, workspaces, SSH host profiles, credentials |
| `crates/tail-ssh` | SSH command streams (russh): auth, known-hosts, keepalive, reconnect; `examples/test_server.rs` is a local test server (it prints a fresh key file to use) |
| `crates/tailpane` | The GPUI desktop app |
| `crates/tail-bench` | Workload generator and engine benchmarks |

The icon is drawn by `scripts/make_icon.py` (Pillow) into `crates/tailpane/assets/` and embedded by
`crates/tailpane/build.rs` (`tailpane.rc`).

Measurement scripts: `scripts/acceptance.ps1` (S1–S4, S7), `scripts/tail-cpu.ps1`,
`scripts/measure.ps1`. Results: `docs/acceptance-results.md`. Set `TAILPANE_TRACE=1` to log startup
timing and render counts to `%TEMP%\tailpane-startup.txt`.

## Code signing policy

Free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by
[SignPath Foundation](https://signpath.org/).

Signing is being set up: current releases are not signed yet.

- Committers and reviewers: [aprofetb](https://github.com/aprofetb)
- Approvers (each signed release is approved by hand): [aprofetb](https://github.com/aprofetb)

Signed files are built from this repository by GitHub Actions
([release workflow](.github/workflows/release.yml)).

Privacy: this program will not transfer any information to other networked systems unless
specifically requested by the user or the person installing or operating it. Tailpane only connects
to the SSH servers you add, and has no telemetry or update check.

## Contributing

Bug reports and ideas are welcome as issues; pull requests are not taken at the moment (see
[CONTRIBUTING.md](CONTRIBUTING.md)). Security problems: please report them privately as described in [SECURITY.md](SECURITY.md).

## License

MIT, see [LICENSE](LICENSE). Tailpane is built on [GPUI](https://github.com/zed-industries/zed) and
[gpui-kit](https://github.com/longbridge/gpui-kit) (Apache-2.0); the icons are from
[Lucide](https://lucide.dev) (ISC). The licenses of all bundled libraries are in
`THIRD-PARTY-NOTICES.html`, shipped with every release.
