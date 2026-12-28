# Security Policy

## Reporting a vulnerability

Report security issues privately — do not open a public issue.

- Telegram: [@AskKawaBot](https://t.me/AskKawaBot)

You will get a reply as soon as possible. A fix ships in the next release
when the report is confirmed.

## Scope notes

Klick has no accounts and sends no telemetry. Its only network use is
the update check: a request to GitHub's public releases API on start
(can be turned off in Settings), and, only when you click Install, the
download of that release's `Klick.exe`, verified against the SHA-256
checksum GitHub publishes for it before anything is replaced. Nothing
installs without your click. Otherwise Klick only produces the mouse
and keyboard input you configure it to produce, on your own machine.

Settings are stored as a plain text file (`klick.toml`) next to the exe,
or in `%LOCALAPPDATA%\Klick\` when that folder is not writable (the
Windows temp folder only if that is not writable either). The most
sensitive thing Klick handles is your own click setup on your own machine.

Only download Klick from this repository's Releases page.
