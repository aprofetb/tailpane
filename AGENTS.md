# Notes for AI coding agents

Tailpane is a Rust + GPUI log tail viewer for Windows 11. The README describes the features, the
build requirements and the crates; this file holds only what is not obvious from the code.

## Layout

- `crates/tail-core`: engine, no UI (line index, following, streams, search, filters).
- `crates/tail-app`: model, no UI (settings, sessions, grid, workspaces, hosts, import/export).
- `crates/tail-ssh`: SSH command streams (russh), host keys.
- `crates/tailpane`: the GPUI desktop app.
- `crates/tail-bench`: workload generator and benchmarks.
- `vendor/gpui-pre-windows`: a patched copy of a GPUI crate. Read `vendor/README.md` before
  changing it, and keep `gpui-pre-windows.patch` in step.

## Build and test

```sh
cargo build -p tailpane        # debug app: target/debug/tailpane.exe
cargo test --workspace         # what CI runs (with --locked)
```

- The toolchain is pinned in `rust-toolchain.toml` with the minimal profile: `cargo fmt` and
  `cargo clippy` may not be installed, and CI does not run them. Match the surrounding style by hand.
- Tests alone are not enough for UI changes. Run the debug app and look at the result. Set
  `TAILPANE_HOME` to a scratch folder so the real settings in `%APPDATA%\Tailpane` are not touched.
- Never stop, replace or rebuild over a running `target\release\tailpane.exe`: it may be the
  maintainer's own session. Check that none is running before a release build.

## Rules

- US spelling everywhere (color, behavior), in code, UI text and docs.
- Every user-visible change gets an entry under `## Unreleased` in `CHANGELOG.md`, written for
  users, and the README is updated when behavior it describes changes.
- Commit messages: a short imperative subject, no tool or AI signature lines.
- Do not add network calls, telemetry or update checks. The README promises that Tailpane only
  connects to the SSH servers the user adds.
- New dependencies need a license accepted in `about.toml` (the release builds
  `THIRD-PARTY-NOTICES.html` from it).

## Areas that need extra care

- Importing `.tailpane` files (`crates/tail-app/src/bundle.rs`), held tabs, saved credentials and
  SSH host-key checks (`crates/tail-ssh`): a file from someone else must never run a command,
  connect, or reuse a saved password without the user agreeing first. Keep the tests for this.
- `.github/workflows/` and `crates/tailpane/build.rs`: releases are built (and will be signed)
  from these, so change them only when the task asks for it.

## Releasing

Follow `docs/publishing.md`. Release only when the maintainer asks.
