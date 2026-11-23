# Publishing checklist

Notes for the maintainer: releasing a version, and the one-time steps around making the project public.

## Releasing a version

1. `Cargo.toml`: set `version`, then `cargo update --workspace` (updates `Cargo.lock`).
2. `crates/tailpane/tailpane.rc`: the same version (`FILEVERSION`, `PRODUCTVERSION` and the strings).
3. `CHANGELOG.md`: rename `## Unreleased` to `## X.Y.Z (YYYY-MM-DD)`.
4. Commit "Tailpane X.Y.Z", tag `vX.Y.Z` (annotated), push both. The Release workflow tests, builds
   and publishes the zip, the exe, `SHA256SUMS.txt` and `THIRD-PARTY-NOTICES.html`.

## Code signing (removes the SmartScreen warning)

Unsigned, the exe shows "Windows protected your PC" until enough people have downloaded it. Options:

- [Azure Trusted Signing](https://learn.microsoft.com/azure/trusted-signing/): low monthly cost,
  identity validation required; check that it is open to individuals in your country. Signs from
  GitHub Actions with `azure/trusted-signing-action`.
- [SignPath Foundation](https://signpath.org/): free certificates for open-source projects, after
  an application; signs releases built by GitHub Actions.
- A regular code-signing certificate (OV/EV) from a certificate authority.

Sign `tailpane.exe` after the Build step and before Package, so the zip, the single exe and the
checksums all cover the signed file.

## winget

After a release, submit a manifest to [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs)
(the zip contains a portable exe):

```powershell
winget install wingetcreate
wingetcreate new https://github.com/aprofetb/tailpane/releases/download/vX.Y.Z/tailpane-X.Y.Z-windows-x64.zip
```

Answers: package id `aprofetb.Tailpane` (or your choice), installer type `zip`, nested installer
type `portable`, nested file `tailpane-X.Y.Z-windows-x64\tailpane.exe`, command alias `tailpane`,
license MIT. For later versions:
`wingetcreate update aprofetb.Tailpane -v X.Y.Z -u <zip url> --submit`.

## Making the repository public (one time)

- GitHub › Settings › General › Danger zone › Change visibility › Public. All history, Actions
  logs, releases and issues become visible.
- Settings › Code security: turn on Dependabot alerts, secret scanning and private vulnerability
  reporting (`SECURITY.md` points to it).
- Settings › Branches: protect `main` (require the CI check for pull requests).
- About (repository home page): description, website, topics such as `log-viewer`, `tail`,
  `windows`, `rust`, `gpui`, `ssh`.
