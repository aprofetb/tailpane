# Vendored crates

## gpui-pre-windows 0.3.12 (GPUI's Windows backend, Apache-2.0)

A copy of the crates.io crate with one change, used through `[patch.crates-io]` in the workspace
`Cargo.toml`. `gpui-pre-windows.patch` is that change as a diff against the published crate.

**The change: an idle window stops requesting frames.** Upstream invalidates every window at every
vsync, so a window with nothing to draw still wakes two threads at the display's refresh rate. With
the change, a window goes idle after a frame request in which GPUI neither drew, presented nor asked
for another frame (the rule GPUI's macOS backend uses), and the vsync thread sleeps while every
window is idle. GPUI's frame waker ends the idle state at once. As a safety net each window is still
offered a frame every 250 ms. Details: `gpui-pre-windows/src/frame_demand.rs`.

Measured on a 120 Hz display, release build, 10 files open and not changing: 1.1–1.6 % of a core
before, 0.1–0.2 % after.

**Updating GPUI:** when `gpui-kit` moves to another `gpui-pre-windows` version, replace the folder
with the new crate from `~/.cargo/registry/src/*/gpui-pre-windows-<version>` (without `Cargo.lock`
and `.cargo-ok`) and apply `gpui-pre-windows.patch` again (`patch -p1` inside the folder). Check idle
CPU and that the window still updates at once: a line appended to an open file, tooltips, typing.

**Removing it:** delete the `[patch.crates-io]` section and this folder.

Tests of the change: `cargo test --manifest-path vendor/gpui-pre-windows/Cargo.toml --lib frame_demand`
(copy the workspace `Cargo.lock` next to that manifest first).
