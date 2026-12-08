# Security Policy

## Reporting a vulnerability

Report security issues privately — do not open a public issue.

- Telegram: [@AskKawaBot](https://t.me/AskKawaBot)

You will get a reply as soon as possible. A fix ships in the next release
when the report is confirmed.

## Scope notes

Klick is a fully offline app: it makes no network calls, has no accounts,
and sends no telemetry. It only produces the mouse and keyboard input you
configure it to produce, on your own machine.

Settings are stored as a plain text file (`klick.toml`) next to the exe,
or in `%LOCALAPPDATA%\Klick\` when that folder is not writable. The most
sensitive thing Klick handles is your own click setup on your own machine.

Only download Klick from this repository's Releases page.
