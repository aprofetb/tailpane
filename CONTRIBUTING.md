# Contributing

Thanks for your interest in Tailpane.

- **Bugs and ideas:** please open an issue; the templates ask for what helps most. For a security
  problem, see [SECURITY.md](SECURITY.md) instead.
- **Pull requests:** Tailpane does not take pull requests at the moment. If you have a fix or an
  idea, describe it in an issue.

## Building from source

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
$env:TAILPANE_HOME = "$env:TEMP	ailpane-dev"; .	arget\debug	ailpane.exe
```
