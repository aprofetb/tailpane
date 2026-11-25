# Security

Tailpane connects to servers over SSH, stores SSH passwords in Windows Credential Manager and can run
local commands, so security problems matter.

## Reporting a problem

Please do **not** open a public issue for a security problem. Report it privately instead:
GitHub › this repository › Security › **Report a vulnerability**. Include what you found, how to
reproduce it and the Tailpane version (Settings › About).

You will get an answer as soon as possible. Once a fix is released, the problem is described in
`CHANGELOG.md`.

## Supported versions

Only the latest release gets fixes.

## What Tailpane does with secrets

- SSH passwords and key-file passphrases are stored in Windows Credential Manager, never in the JSON
  settings files.
- Host keys are checked against Tailpane's own trusted-keys list: a host seen for the first time is
  shown to you to accept, and a host whose key changed is refused.
- An export (`.tailpane` file) contains SSH passwords only when "Include SSH passwords" is ticked, and
  then they are encrypted with an export password you choose.
- Importing a `.tailpane` file never runs anything by itself: imported tabs that run a command,
  connect over SSH or open a network path wait for you to click Run, and an imported host never
  takes over the saved password of one of yours.
