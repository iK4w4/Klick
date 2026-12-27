<p align="center">
  <img src="assets/icon.png" width="128" alt="Klick icon">
</p>

<h1 align="center">Klick</h1>

<p align="center">
  A precise, minimal auto clicker for Windows 10/11.<br>
  One portable exe — no installer, no accounts, no cloud.
</p>

<p align="center">
  <a href="https://github.com/iK4w4/Klick/releases"><img align="absmiddle" src="https://flat.badgen.net/github/tag/iK4w4/Klick?label=release&amp;color=8b5cf6&amp;cache=3600" alt="Release"></a>
  <img align="absmiddle" src="https://flat.badgen.net/badge/platform/Windows%2010%20%2F%2011/333" alt="Platform">
  <img align="absmiddle" src="https://flat.badgen.net/badge/built%20with/Rust/007ec6" alt="Built with">
  <img align="absmiddle" src="https://flat.badgen.net/badge/download%20size/%7E6.3%20MB/brightgreen" alt="Download size">
  <img align="absmiddle" src="https://flat.badgen.net/badge/license/CC%20BY-NC%204.0/333" alt="License">
</p>

<p align="center">
  <a href="https://www.youtube.com/@iK4w4"><img align="absmiddle" src="https://flat.badgen.net/badge/YouTube/%40iK4w4/FF0000?icon=youtube" alt="YouTube"></a>
  <a href="https://t.me/iK4w4"><img align="absmiddle" src="https://flat.badgen.net/badge/Telegram/%40iK4w4/26A5E4?icon=telegram" alt="Telegram"></a>
  <a href="https://t.me/AskKawaBot"><img align="absmiddle" src="https://flat.badgen.net/badge/Telegram%20Bot/%40AskKawaBot/26A5E4?icon=telegram" alt="Telegram Bot"></a>
</p>

## Screenshots

![Clicker tab, dark theme](screenshots/clicker_dark.png?v=045)
*Clicker — set the speed, pick the button, press START*

![Advanced tab](screenshots/advanced.png?v=045)
*Advanced — rhythm, timing, breaks and pointer*

![Profiles tab](screenshots/profiles.png?v=045)
*Profiles — saved setups and auto profile switch*

![Settings tab](screenshots/settings.png?v=045)
*Settings — theme, tray, startup and input check*

## Download

Get `Klick.exe` from the [Releases](https://github.com/iK4w4/Klick/releases) page and run it. No install.

Set the speed, press START, or tap the hotkey (Mouse 5 by default) anywhere. Tap it again to stop.

## Features

- Speed as clicks per second or as an interval in milliseconds, set by typing, the slider, or a preset.
- Clicks any mouse button (left, right, middle, Mouse 4, Mouse 5) or any keyboard key, single or double.
- The hotkey is any mouse button or key you choose. Toggle mode: tap to start, tap again to stop. Hold mode: clicks only while you hold it. It works no matter what else you are holding.
- `Ctrl + Shift + F12` stops a run instantly, from any app. Holding the pointer in the top-left corner of the screen for half a second also stops it.
- Click where the pointer is, at one fixed spot, at a random pixel inside an area, or along a route of points (loop, back and forth, or random). Optional scatter around the point, pointer return after each click, and stop when you grab the mouse.
- Rhythm presets (Exact, Subtle, Natural, Bursty) plus timing variation: uniform, bell curve, or long tail.
- Breaks: pause every so often, rest after a number of clicks, and a warm-up that eases from a slower start to full speed.
- Press length and its variation, and the gap between the two clicks of a double click.
- Stop after a number of clicks and/or a length of time.
- A test pad on the main tab counts the clicks it receives, so a setup can be checked without leaving the app.
- Live numbers while running: clicks per second, click count, time, and how close the measured timing is to the target. Plus all-time totals (clicks and time) that add up across runs and restarts.
- Named profiles on the Profiles tab: save a setup under a name, load or delete it later; overwriting or deleting asks for a second click. Profiles are saved beside the settings file.
- Auto profile switch (off by default): when the app in front matches a window name you set, that name's profile loads; when it goes away, the previous profile returns. A running clicker is never interrupted.
- An input check card shows whether your hotkey is held, what the last press did, and whether mouse and keyboard input is arriving.
- If the app in front runs as administrator, Windows blocks the clicks; Klick notices and offers a one-click restart as administrator.
- Fixed-size 960 × 660 window with no resize grips, maximize or fullscreen button; on a display too small for that frame it uses the largest fixed size that fits whole, and it re-checks that fit when the monitor, scaling or taskbar space changes.
- Dark and light themes, always on top, tray icon (left click shows the window; the menu has Show/Hide and Exit), start with Windows, start in the tray, sounds on start and stop.
- Updates check themselves on start (can be turned off in Settings): when a newer Klick is out, a banner shows what changed, and installing only ever happens on your click. The download is verified against its SHA-256 checksum before anything is replaced, and if a new version fails to start, Klick goes back to the previous one by itself.
- Clicker, Advanced and Profiles settings are locked while a run is active, so a run cannot click the app's own switches.

## Where your data lives

Settings are saved automatically to `klick.toml` next to the exe when that folder is writable, otherwise to `%LOCALAPPDATA%\Klick\`. Named profiles live in a `profiles\` folder beside it. A `.bak` copy is kept for recovery, and a small log sits next to the settings file. Nothing leaves your machine except the update check, which only asks GitHub for the latest release number and, when you click Install, downloads that release.

## Build from source

Requires Rust (stable) and the MSVC build tools.

```bat
cargo build --release
cargo test
```

The binary is `target\release\klick.exe`.

## Security

Klick has no accounts and no telemetry. Its only network use is the update check against GitHub's public releases (can be turned off in Settings); nothing installs without your click, and the download is verified against its SHA-256 checksum before anything is replaced. Otherwise it only sends the mouse and keyboard input you set it to send, on your own machine. See [SECURITY.md](SECURITY.md) for how to report a problem.

## Credits

Created by **iK4w4** —
[GitHub](https://github.com/iK4w4) ·
[YouTube](https://www.youtube.com/@iK4w4) ·
Telegram [@AskKawaBot](https://t.me/AskKawaBot)

## License

CC BY-NC 4.0 — use it and change it with credit to iK4w4, no commercial use. Full text in the LICENSE file.

<p align="center">
  <a href="https://github.com/iK4w4"><img align="absmiddle" src="https://flat.badgen.net/badge/Made%20by/iK4w4/333" alt="Made by iK4w4"></a>
  <a href="https://t.me/iK4w4"><img align="absmiddle" src="https://flat.badgen.net/badge/Telegram/%40iK4w4/333?icon=telegram" alt="Telegram"></a>
  <a href="https://github.com/iK4w4/Klick"><img align="absmiddle" src="https://flat.badgen.net/badge/GitHub/iK4w4/333?icon=github" alt="GitHub"></a>
</p>
