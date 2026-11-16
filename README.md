# Tailpane

A fast log tail viewer for Windows 11.

- One tab per log, in a global tab list on top or as a vertical list on the left (Ctrl+Shift+B).
- Tabs that get new lines show a dot and a count; the view never switches by itself. The count clears
  when the log is visible in a pane and scrolled to the end.
- A grid of panes shows several logs at once. Build it by dragging tabs (or pane headers) onto a pane:
  the outer quarter of each side splits, the middle replaces or swaps; the grid edges add full-width or
  full-height panes. A preview shows where it will land. Dividers are draggable.
- Save the grid under a name (Layout menu). A saved layout holds the arrangement and its tabs, and can
  be set to open at startup.
- Remote logs over SSH: host profiles (password or key file, secrets in Windows Credential Manager),
  command snippets with `{placeholders}`, host-key check, automatic reconnect.
- Local command tabs (output of any command, e.g. `kubectl logs -f`).
- Light and dark themes, follow-system, and extra themes as JSON files.
- Find, include/exclude filter, highlight rules, line selection and copy, go to line, clear view.

## Run

`target\release\tailpane.exe` — a single file, nothing to install. Open files with Ctrl+O, by dropping
them on the window, or with `tailpane.exe file1.log file2.log` ("Open with" works: a second launch
hands its files to the running window).

## Keyboard

| Keys | Action |
|---|---|
| Ctrl+O / Ctrl+Shift+O / Ctrl+Shift+R | Open file / remote log (SSH) / local command |
| Ctrl+W, Ctrl+Shift+T | Close tab, reopen closed tab |
| Ctrl+Tab, Ctrl+Shift+Tab (Ctrl+PgDn/PgUp) | Next / previous tab |
| Ctrl+\\ , Ctrl+Shift+\\ , Ctrl+K W, F6 | Split right, split down, close pane, next pane |
| Ctrl+Shift+B | Tabs on top / on the left |
| Ctrl+, | Settings |
| Ctrl+F, F3, Shift+F3, Esc | Find, next, previous, close bars / clear selection |
| Ctrl+Shift+F or Ctrl+L | Filter (show / hide lines) |
| End, Home, PgUp/PgDn, Up/Down | Follow end, top, page, line |
| Ctrl+G | Go to line |
| Ctrl+C, Ctrl+A | Copy selected lines, select all |
| Ctrl+K Ctrl+K | Clear view (show only lines that arrive from now on) |

Mouse: click a line to select, Shift+click or drag to extend, right-click for a menu. Middle-click a tab
to close it, right-click a tab for rename, encoding, reconnect, copy path, reveal in Explorer, etc.
Scrolling up pauses following; scrolling back to the end resumes it.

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
- POSIX: `tail -n {lines} -F '{path}'`, plus `journalctl -f` and `docker logs -f`.

## Themes

Settings › Appearance › Theme: Follow system, Light, Dark, or any installed theme. Extra themes are
`*.json` files in `%APPDATA%\Tailpane\themes`; they load immediately and reload when edited. The folder
contains a `README.txt` with a complete example. The format is the gpui-component theme set
(`{"name": ..., "themes": [{"name": ..., "mode": "dark", "colors": {...}}]}`); every colour is optional.
Highlight-rule colours come from the theme palette (`base.red`, `base.yellow`, ...), so rules suit any theme.

## Settings

Appearance: theme, tab position, log font, size, line height, line numbers, wrap, tab width, tab list
width, status bar. Reading: file check interval, background-tab check interval, screen update interval,
busy-log threshold, default encoding (per tab: right-click › Encoding), whole file or last N MB,
longest line shown, strip ANSI colour codes, stream buffer size. Behaviour: follow on open, restore
session, layout at startup, recent files. Highlighting: rules (text or regex, case, colour or `#rrggbb`,
whole line). Remote: hosts and snippets.

## Files

Everything lives in `%APPDATA%\Tailpane` (override with the `TAILPANE_HOME` environment variable):

| File | Contents |
|---|---|
| `settings.json` | Settings |
| `workspace.json` | Open tabs, grid and active tab, restored on start |
| `layouts\*.json` | Saved layouts (arrangement plus the tabs in it) |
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
- Only every 64th line offset is kept: about 2 MB of index for a 1 GB / 9 M line file. While a big file
  is indexed, its last lines are shown immediately.
- Screen updates are batched (at most every 100 ms). When visible logs grow faster than the busy-log
  threshold (100 lines/s by default), updates slow down so each one shows a fresh screenful.

## Build

Requirements: Rust stable (MSVC) and Visual Studio C++ build tools with a Windows SDK.

```sh
scripts/cargo-retry.sh build --release -p tailpane          # target/release/tailpane.exe
scripts/cargo-retry.sh test -p tail-core -p tail-app -p tail-ssh -p tailpane
```

`scripts/cargo-retry.sh` retries only a transient compiler error seen on this machine (see
`docs/spike-results.md`); plain `cargo` works the same otherwise.

| Crate | Purpose |
|---|---|
| `crates/tail-core` | Engine, no UI: line index, file following, streams, local commands, search, filters |
| `crates/tail-app` | Model, no UI: settings, sessions, grid tree and drop logic, layouts, SSH profiles, credentials |
| `crates/tail-ssh` | SSH command streams (russh): auth, known-hosts, keepalive, reconnect; `examples/test_server.rs` is a local test server |
| `crates/tailpane` | The GPUI desktop app |
| `crates/tail-bench` | Workload generator and engine benchmarks |

Measurement scripts: `scripts/acceptance.ps1` (S1–S4, S7), `scripts/tail-cpu.ps1`,
`scripts/measure.ps1`. Results: `docs/acceptance-results.md`. Set `TAILPANE_TRACE=1` to log startup
timing and render counts to `%TEMP%\tailpane-startup.txt`.
