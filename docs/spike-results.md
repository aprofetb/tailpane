# Phase 0 spike results (2026-11-15)

Machine: Windows 11 Pro 10.0.26300, 16 logical CPUs, 64 GB RAM. Rust 1.100.0 (MSVC).

## Correction (later the same day)

The "time to window" column below was measured with `Process.MainWindowHandle`, which GPUI satisfies
early with a hidden helper window. Timing inside the GPUI hello-world shows ≈340 ms to create the
platform and ≈580 ms until the app callback runs, so the real time to a visible window is ≈600–700 ms
for GPUI on this machine, not 170–230 ms. The egui numbers were measured the same way and may be
affected too. The scripts now wait for the visible, titled window (`scripts/findwin.ps1`).
Idle CPU of a visible GPUI hello-world, measured over 30 s: 0.73 %.

## Hello-world window, release build, no LTO (original measurements)

| Framework | Exe size | Time to window (see correction) | Private working set | Working set | Private bytes | Threads | Idle CPU |
|---|---|---|---|---|---|---|---|
| GPUI via `gpui-kit 0.9.1` (DirectX) | 19.1 MB | 170–230 ms (757 ms cold) | **14 MB** | 59 MB | 138 MB | 42 | 0–0.3 % |
| egui/eframe 0.37 on wgpu (default) | 14.1 MB | 140 ms | – | 161 MB | 367 MB | 34 | 0–0.6 % |
| egui/eframe 0.37 on glow (OpenGL) | 5.8 MB | 124–145 ms | 34 MB | 68 MB | 62 MB | 13 | 0 % |

Decision: **GPUI + gpui-component**: lowest private working set (the S4 metric) and suitable building
blocks. With the correction, egui/glow may start faster; that was not re-measured.

## Engine (tail-core), 1 GB file, 9,265,208 lines, warm file cache

| Measure | Result |
|---|---|
| Tail preview available | 2.0–2.4 ms |
| Full line index | 245–271 ms (≈3.8–4.2 GB/s) |
| Index memory | 2 MB |
| Read last 60 lines after indexing | 0.1 ms |
| Regex scan of the whole file (`status=500`, 225,981 hits) | 1,064 ms |

## Build environment note

On this machine `rustc` intermittently fails with "only metadata stub found for `rlib` dependency `core`"
when several compiler processes run in parallel. The failing crate changes on every run and plain
retries succeed, which points to on-access antivirus scanning briefly blocking reads of the standard
library files (Defender real-time protection is on; exclusions need administrator rights and were not
changed). `scripts/cargo-retry.sh` retries only that specific error.
