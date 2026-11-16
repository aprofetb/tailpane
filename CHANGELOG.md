# Changelog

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
- Fix: switching back to Light/Dark after another theme kept that theme's colours (the built-in
  themes were dropped whenever the themes folder was reloaded).
- Fix: a tab's new-line count now clears as soon as it is shown or scrolled to the end, even when
  no new lines arrive.
- The pane filter button is labelled "Filter".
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
