# Contributing

Thanks for your interest in Tailpane. Bug reports, ideas and pull requests are welcome.

- **Bugs and ideas:** open an issue (the templates ask for what helps most). For a security problem,
  see [SECURITY.md](SECURITY.md) instead.
- **Larger changes:** please open an issue first, so we can agree on the approach before you spend
  time on it.

## Building and testing

Requirements: Windows 11 (x64), Rust (the version in `rust-toolchain.toml`, installed
automatically by `rustup`), and Visual Studio C++ build tools with a Windows SDK.

```sh
cargo build -p tailpane                 # target/debug/tailpane.exe
cargo test --workspace                  # what CI runs
cargo build --release -p tailpane       # target/release/tailpane.exe
```

Set `TAILPANE_HOME` to a scratch folder to run a build with its own settings and workspaces, so your
everyday Tailpane is not touched:

```powershell
$env:TAILPANE_HOME = "$env:TEMP\tailpane-dev"; .\target\debug\tailpane.exe
```

## Pull requests

- Keep each pull request to one change, with tests for engine and model code (`crates/tail-core`,
  `crates/tail-app`, `crates/tail-ssh`).
- Check the change in the running app, not only in tests, and say what you checked.
- Speed and low resource use are the point of Tailpane: avoid work while idle, and avoid work for
  logs that are not on screen.
- User-visible changes get a line under `## Unreleased` in `CHANGELOG.md`, and in `README.md` when
  they add or change a feature.
- Plain, US-English wording in the interface and docs.

By contributing you agree that your contribution is licensed under the [MIT License](LICENSE).
