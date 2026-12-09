# Changelog

All notable changes to Klick are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.2.0] - 2026-12-09

### Fixed

- Press durations at the widest setting (short press, maximum
  variation) no longer pile onto exactly the requested length on
  about a third of presses; the sampler keeps resampling until a
  draw lands in range, as it was always meant to.
- A run that reaches its click limit on the same click that
  completes a burst no longer takes the full burst rest before
  stopping; it stops at once.
- Picked-point coordinates from a hand-edited settings file are
  now bounded like the area's, so an extreme value can no longer
  wrap the pointer to the wrong side of the screen.
- A second launch can no longer break the running copy's
  settings save: the folder-writability probe used the save
  temp's filename and could delete it mid-save. It uses its own
  name now.
- A failed settings-backup refresh is now written to the log
  instead of passing silently.
- Restarting as administrator now waits up to ~30 s for the old
  copy to close (it always closes — it launched the new one), so
  a slow shutdown can no longer leave no Klick running.
- Quitting from the tray without ever opening the window no
  longer resets the saved window size to the default.
- During a point-pick countdown the controls and tabs are now
  locked, like they are during a hotkey capture, so the landing
  pick cannot silently undo a change made underneath it.
- The click-rate graph no longer shows the previous run's bars
  when a run is stopped and a new one started while the window
  is hidden in the tray.

## [0.1.1] - 2026-12-09

### Fixed

- "Start in the tray" now works: with the setting on, Klick starts
  hidden in the tray on every launch (including the Start-with-Windows
  `--tray` launch) instead of opening its window. The window framework
  shows the window after the first frame regardless of the requested
  hidden start; the app now orders the hidden state again at creation
  so it is applied in the same turn.

## [0.1.0] - 2026-12-08

### Added

- First release: precise auto clicking, set as clicks per second or as a millisecond interval
- Human-like randomization: uniform, Gaussian and log-normal timing, press-duration jitter, random breaks
- Click positions: the pointer, one fixed spot, a random pixel in an area, or a route of points
- Any mouse button or keyboard key as the click target, single or double click
- Toggle or hold trigger, speed ramp, burst rests, click and time limits
- Safety corner and a global emergency stop (Ctrl + Shift + F12)
- Test pad, live click graph and run summary
- Tray icon, start with Windows, dark and light themes
