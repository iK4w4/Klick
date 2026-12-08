<p align="center"><img src="assets/icon.png" width="128" alt="Klick icon"></p>

# Klick

A precise, minimal auto clicker for Windows 10/11. Single portable exe, no installer, no account.

![Release](https://img.shields.io/github/v/release/iK4w4/klick) ![Platform](https://img.shields.io/badge/platform-Windows%2010%2F11-blue) ![Built with](https://img.shields.io/badge/built%20with-Rust-orange) ![Size](https://img.shields.io/badge/size-~1.9%20MB-green) ![License](https://img.shields.io/badge/license-CC%20BY--NC%204.0-lightgrey)

[![YouTube](https://img.shields.io/badge/YouTube-Subscribe-red?logo=youtube)](https://www.youtube.com/@iK4w4) [![Telegram](https://img.shields.io/badge/Telegram-Channel-blue?logo=telegram)](https://t.me/iK4w4) [![AskKawaBot](https://img.shields.io/badge/Contact-@AskKawaBot-blue?logo=telegram)](https://t.me/AskKawaBot)

## Screenshots

![Clicker tab, dark theme](screenshots/clicker_dark.png)

![Clicker tab while running](screenshots/clicker_running.png)

![Advanced tab](screenshots/advanced.png)

![Settings tab](screenshots/settings.png)

![Clicker tab, light theme](screenshots/clicker_light.png)

## What it does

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
- Live numbers while running: clicks per second, click count, time, and how close the measured timing is to the target.
- An input check card shows whether your hotkey is held, what the last press did, and whether mouse and keyboard input is arriving.
- If the app in front runs as administrator, Windows blocks the clicks; Klick notices and offers a one-click restart as administrator.
- Dark and light themes, always on top, tray icon (left click shows the window; the menu has Show/Hide and Exit), start with Windows, start in the tray, sounds on start and stop.
- Settings are locked while a run is active, so a run cannot click the app's own switches.

## Download and use

Download the exe from the [releases page](https://github.com/iK4w4/Klick/releases) and run it. No install.

Set the speed, press START, or tap the hotkey (Mouse 5 by default) anywhere. Tap it again to stop.

## Settings file

Settings are saved automatically to `klick.toml` next to the exe when that folder is writable, otherwise to `%LOCALAPPDATA%\Klick\`. A `.bak` copy is kept for recovery, and a small log sits next to the settings file.

## Build from source

Requires Rust (stable) and the MSVC build tools.

```bat
cargo build --release
cargo test
```

The binary is `target\release\klick.exe`.

## License

CC BY-NC 4.0 — use it and change it with credit to iK4w4, no commercial use. Full text in the LICENSE file.

<p align="center">
  <a href="https://github.com/iK4w4"><img src="https://img.shields.io/badge/Made_by-iK4w4-333" alt="Made by iK4w4"></a>
  <a href="https://t.me/iK4w4"><img src="https://img.shields.io/badge/Telegram-@iK4w4-333?logo=telegram&logoColor=white" alt="Telegram"></a>
  <a href="https://github.com/iK4w4/Klick"><img src="https://img.shields.io/badge/GitHub-iK4w4-333?logo=github&logoColor=white" alt="GitHub"></a>
</p>
