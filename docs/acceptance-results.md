# Acceptance results

## Re-run (2026-11-18, release build 0.5.1, right after a PC restart)

Same machine and method as below. `scripts/acceptance.ps1` now writes its test workspaces to
`workspaces\Default\workspace.json` (since 0.5.0 the old location was ignored, so the script would
have measured an empty window). Repeated runs are listed to show the spread.

| # | Criterion | Target | Measured | Change vs 2026-11-15 | Result |
|---|---|---|---|---|---|
| S1 | Start to usable window | < 200 ms | 446–488 ms warm (1,528 ms first run after the restart) | faster (was 664–723) | **Not met** |
| S2 | Idle CPU, files not changing | 0 % | 1.09, 1.25, 1.41, 1.56, 1.64 %; **after the idle fix: 0.10, 0.21, 0.21 %** | higher, then about a tenth (was 0.8–1.0) | **Not met** (close) |
| S3 | CPU, 10 files at 1,000 lines/s, 4 visible panes | < 2 % | 1.88, 3.02, 3.33, 3.44 %; after the idle fix: 1.98, 1.98, 2.40 % | wider spread (was 2.0–2.7) | **Not met** (borderline) |
| S4 | Memory, 10 × 100 MB files | < 100 MB private working set | 30.7 MB (31.6 MB while tailing) | +2.7 MB | Met |
| S5 | 1 GB file: tail visible / indexing | < 100 ms, background | tail preview 2.0–2.2 ms; full index 229–231 ms | same | Met |
| S7 | Single exe, < 20 MB | < 20 MB | 21.9 MiB (22.9 MB) | +1.9 MiB of features | **Not met** |

S6, S8–S10 were not re-measured.

- **S2, cause:** measured per thread, the idle cost was GPUI's: its main thread (≈0.7 %) and its vsync
  thread (≈0.35 %) woke at every screen refresh, 120 times a second on this 120 Hz display, to find
  nothing to draw. Tailpane's file watcher took ≈0.1 %. An empty window cost the same 0.94 %. Why the
  2026-11-15 figure was lower was not established (the display's refresh rate then is not known).
- **S2, fix:** GPUI's Windows backend is patched (`vendor/README.md`) so an idle window stops requesting
  frames. After: 0.11 % for an empty window, 0.10–0.21 % with 10 files, of which the file watcher
  (size check 4 times a second, rotation check once a second per file) is about half. Checked in the
  app with the 250 ms safety tick disabled: a line appended while idle, tooltips, typing, find
  highlight, wheel scrolling, maximize and live tailing all updated at once.
- CPU per thread is from cycle counters (`QueryThreadCycleTime`); tick-based CPU time over-bills
  threads that wake on a timer.
- **S3:** identical runs ranged from 1.88 % to 3.44 %, so a single run cannot show whether it meets the
  target.

## First run (2026-11-15, release build)

Machine: Windows 11 Pro 10.0.26300, 16 logical CPUs, 64 GB RAM, NVIDIA RTX 2070 SUPER.
CPU % is percent of one core, from process CPU time (15.6 ms resolution, so windows of 15–30 s).
The window is kept visible (topmost, not focused) during CPU measurements: an occluded window does not
render, which would hide UI cost. Scripts: `scripts/acceptance.ps1`, `scripts/tail-cpu.ps1`.

### Performance criteria

| # | Criterion | Target | Measured | Result |
|---|---|---|---|---|
| S1 | Start to usable window | < 200 ms | 664–723 ms warm (≈1.4 s first run after a build) | **Not met** |
| S2 | Idle CPU, files not changing | 0 % | 0.8–1.0 % (GPUI hello-world measured the same way: 0.73 %) | **Not met** (framework baseline) |
| S3 | CPU, 10 files at 1,000 lines/s, 4 visible panes | < 2 % | 2.0–2.7 % at the default busy-log threshold | **Not met** (borderline) |
| S4 | Memory, 10 × 100 MB files | < 100 MB private working set | 28 MB (26.6 MB while tailing) | Met |
| S5 | 1 GB file: tail visible / indexing | < 100 ms, background | tail preview 2.0–2.4 ms; full index 245–271 ms | Met |
| S6 | No dropped frames while scrolling a 1 GB file | 60 Hz | not measured (no frame-timing tool used); scrolling is by line, independent of file size | **Not verified** |
| S7 | Single exe, no runtime install, < 20 MB | < 20 MB | 19.98 MiB (20.9 MB decimal), no installer or runtime | Met (barely) |
| S8 | Writer can append, rename, truncate, delete | — | automated tests (`tail-core/tests/follow.rs`) | Met |
| S9 | MVP features work | — | see below | Met, except where noted |
| S10 | Bitvise snippet streams, shows state, reconnects | — | verified against a local russh test server, not against Bitvise | **Partly verified** |

#### Where the time goes

- **S1:** Tailpane's own startup (settings, themes, fonts, engine, first render) takes about 10 ms. The
  rest is GPUI's Windows platform setup (≈340 ms before the app callback, ≈230 ms more before the
  window): the GPUI hello-world shows the same 340 / 580 ms. The phase 0 figure of ~200 ms was a
  measurement error (the script detected a hidden helper window). Getting under 200 ms would need
  changes inside GPUI or a different UI framework.
- **S2:** no Tailpane code runs while idle (render counters stay at 0); the cost is GPUI's frame handling
  for a visible window and matches a bare GPUI window.
- **S3:** Tailpane's own render code is ≈0.3 % of a core; the rest is GPUI laying out the text of each
  newly drawn line (≈150 µs per line). The adaptive update rate keeps drawn lines near the busy-log
  threshold (Settings › Reading). With all logs hidden the same workload costs ≈0.4 %. Lowering the
  threshold to 80 lines/s or the update rate to 1 s brings it under 2 % (measured 1.88 % at 1 s).

### Functional checks performed

Automated (48 tests): engine (appends while the writer holds the file open, rotation by rename,
truncation, delete and recreate, file appearing later, UTF-16, initial tail limit, long-line cut,
ANSI stripping, stream spool compaction, local command stream, filters, find with wrap-around), model
(settings defaults and clamping, BOM-tolerant JSON, grid edits including "2×2 by dragging only",
saved layout round trip, Credential Manager round trip, template placeholders), SSH (password and key
auth, untrusted key refused, wrong password not retried, unreachable host retried, remote exit, reconnect
after the server drops the connection, connect timeout paused during a host-key prompt), UI logic
(highlight segment merging, tab expansion).

In the running app (driven with mouse and keyboard, checked with screenshots): top and vertical tabs,
unread counts on hidden tabs without auto-switch, drag a tab onto a pane edge to split, divider resize,
2×2 preset, save layout and reload it, filter with original line numbers, find with highlight and
paused follow, settings sections, light and dark themes, add SSH host (password stored only in
Credential Manager), host-key prompt, remote tab streaming, reconnect after server restart, single
instance hand-off of a file argument.

Not exercised in the UI: key-file login (covered by tests), theme JSON hot reload, rename/encoding
dialogs, local command dialog (engine path tested), Go to line.
