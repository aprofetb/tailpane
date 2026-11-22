# Vendored crates

## gpui-pre-windows 0.3.12 (GPUI's Windows backend, Apache-2.0)

A copy of the crates.io crate with two changes, used through `[patch.crates-io]` in the workspace
`Cargo.toml`. `gpui-pre-windows.patch` holds both as a diff against the published crate (new files
included).

**The change: an idle window stops requesting frames.** Upstream invalidates every window at every
vsync, so a window with nothing to draw still wakes two threads at the display's refresh rate. With
the change, a window goes idle after a frame request in which GPUI neither drew, presented nor asked
for another frame (the rule GPUI's macOS backend uses), and the vsync thread sleeps while every
window is idle. GPUI's frame waker ends the idle state at once. As a safety net each window is still
offered a frame every 250 ms. Details: `gpui-pre-windows/src/frame_demand.rs`.

Measured on a 120 Hz display, release build, 10 files open and not changing: 1.1–1.6 % of a core
before, 0.1–0.2 % after.

**The second change: an interface scale.** Settings › Appearance › Interface scale multiplies GPUI's scale
factor (the display's DPI / 96) by a factor of Tailpane's own, everywhere the backend computes it:
window creation, display bounds and DPI changes, so windows and displays agree on logical pixels.
`set_ui_scale` (called by Tailpane at start and when the setting changes) stores the factor and
posts a message to every window, which then takes the new scale factor and reports a resize to GPUI;
the window keeps its size on screen. Details: `gpui-pre-windows/src/ui_scale.rs`.

**Updating GPUI:** when `gpui-kit` moves to another `gpui-pre-windows` version, replace the folder
with the new crate from `~/.cargo/registry/src/*/gpui-pre-windows-<version>` (without `Cargo.lock`
and `.cargo-ok`) and apply `gpui-pre-windows.patch` again (`patch -p1` inside the folder). Check idle
CPU and that the window still updates at once: a line appended to an open file, tooltips, typing.
Then change Settings › Appearance › Interface scale with a PiP window open: both windows rescale at
once, and clicks, dragging a divider and selecting text still land under the mouse.

**Removing it:** delete the `[patch.crates-io]` section and this folder.

Tests of the changes: `cargo test --manifest-path vendor/gpui-pre-windows/Cargo.toml --lib -- frame_demand ui_scale`
(copy the workspace `Cargo.lock` next to that manifest first).

Remaking the patch after changing the copy: `diff -ruN --strip-trailing-cr a b` with `a` the published
crate and `b` this folder (both without `Cargo.lock`, `.cargo-ok` and `target`).
