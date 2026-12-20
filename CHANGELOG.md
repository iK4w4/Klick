# Changelog

All notable changes to Klick are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.3.2] - 2026-12-21

### Changed

- **Fixed window frame:** Klick now opens at exactly 960 × 660 and stays that size — no resize grips, no maximize or fullscreen button, and old saved window sizes no longer change it.
- **Small displays:** if the monitor work area cannot contain the fixed frame at its current scaling, Klick uses the largest fixed size that fits whole instead of opening partly off-screen.
- **Buttons:** tab pill, segmented controls, chips, switches and buttons now have smoother edges and eased hover, pressed and selected states with no rough seams.
- **Speed readout:** the "= one click every …" and "= … clicks per second" notes now sit right next to the speed field instead of far away at the edge of the panel.

### Fixed

- **Monitor changes:** moving Klick between displays or changing scaling/taskbar space restores the exact fixed size, or the correct smaller clamped size, without a stale scrollbar or shifted layout.
- **Spot, Area and Route:** switching Where mode no longer pushes Stop after off the bottom of the fixed window — Click and the limits stay pinned in place, and a long route list scrolls inside its own area only.
- **Warnings:** the administrator and run warnings now appear over the panel where you can see them, instead of below the test pad where they needed scrolling to find.
- **Alignment:** every tab now fills its panels evenly with no dead space at the bottom, dividers line up across panels, and switching modes or toggling a limit no longer shifts the rows around it.
- **Emergency stop capture:** a fast Ctrl + Shift + F12 can no longer be captured as a plain F12 hotkey, and F12 can no longer be set as the press target where it would stop its own run.
- **Burst rests and sounds:** rests now last exactly as long as set even after a late click, and the start/stop tones no longer double up or play for a run that never started.
- **Tray and second launch:** a tray icon or show request that fails now says so instead of silently doing nothing.
- **Hotkey listening:** Klick no longer restarts its own mouse/keyboard listening while you type or use the mouse during a slow Spot, Area or Route run, or a run with a long press — it was mistaking its own cursor moves and presses for yours.
- **Rest after 1 click:** with Double clicks, "Rest after 1 clicks" now rests after every press instead of half as often as set.
- **Startup warnings:** if more than one part of Klick fails to start, the first and most serious warning now stays on screen instead of being replaced by a later one.

## [0.3.1] - 2026-12-20

### Fixed

- **Resizing the window:** stretching the window small and then big no longer leaves a permanent scrollbar or a shifted, clipped layout — the layout is now computed from the current window size every frame, so a fitting tab always fits exactly and the scrollbar only appears when content genuinely needs more room.
- **Input check age:** the "Last press" age, held state and hook counts now tick live on their own — they no longer freeze until the mouse moves.
- **Point picks and hiding:** hiding or minimizing Klick during a point-pick countdown no longer leaves the hotkey swallowed until the window returns.
- **Display scaling:** the test pad and the capture Cancel button now hit-test correctly at 125%/150% scaling, and the pad area no longer stays live on other tabs.
- **Emergency chord and capture:** Ctrl + Shift + F12 can no longer become the new hotkey when pressed while another app is in front.
- **New hotkey test tap:** a quick tap right after capturing a new hotkey is no longer lost.
- **Timing numbers:** a double click cut short by a limit now counts the presses that actually landed, and a click no longer fires exactly on the time-limit boundary.
- **Small widths:** the About credit buttons shrink to fit instead of clipping at the minimum window width.
- **Warnings:** a tray icon that cannot be created now says so, and resetting settings clears stale run warnings.

## [0.3.0] - 2026-12-20

### Changed

- The whole interface is remade: glass panels, a gradient accent and one clean alignment grid across all three tabs, in both dark and light themes.
- The Clicker tab is now a run deck — speed, START, the live numbers and the test pad together on the left, with click, position and stop-after setup grouped quietly on the right.
- Advanced and Settings use the same two-panel layout, so every setting sits in a predictable place, with a visible scrollbar when a state needs more room.
- The default window is now wide (960 × 660) so the whole Clicker tab is visible at once; narrow windows stack the panels into one column.
- Same functions, same settings file — existing settings carry over unchanged.

### Fixed

- **Alignment at small sizes:** panels, rows and controls stay aligned and readable at narrow and minimum window widths.
- **Header and footer:** the header and footer no longer overlap the content, even with banners or warnings showing.
- **Control columns:** labels and controls line up in one clean column on every tab.
- **Click-rate graph:** remade as a smooth chart that fills its width from the first sample, with a dashed line at the target speed.
- **Disabled controls:** locked settings stay legible instead of fading into the background.
- **Keyboard focus:** focus rings are clearly visible on the control you are on.
- **Stop on mouse move:** grabbing the mouse now stops a run even while it is waiting between clicks, bursts or breaks.
- **Cancelling a point pick:** pressing Esc cancels a pick even when another app is in front.
- **Accuracy line:** the timing accuracy readout shows the real measured values.
- **Settings backup:** the backup copy can no longer be overwritten by a broken or empty settings file.
- **Tray wake:** clicking the tray icon reliably brings the window back.
- **Emergency stop and capture safety:** the emergency chord and hotkey capture can no longer trigger a click press of their own.
- **Restarting a run:** a fresh run starts from clean state, with no leftovers from the previous one.
- **Tall windows:** no phantom scrollbar when everything fits, no empty void at the panel bottoms, and nothing slides beneath the footer when the window is stretched.
- **Advanced settings:** Exact now means exact everywhere, stop-on-move works together with return-the-pointer, warm-up works at any length, and pointer settings disable themselves when they cannot act.
- **Failed start warning:** if a run cannot start, Klick now says so instead of failing silently.
- **Green glow around the panels:** the backdrop glow that poured around the panel corners is gone; the background is clean and flat in both themes.
- **Tray icon size:** the tray and taskbar icon now fills its frame and reads at the same size as neighbouring icons.
- **Capture banner:** listening for a hotkey or picking a point no longer shrinks the panels or moves START; the notice floats over the window with its Cancel button.
- **Selected items and button labels:** the selected row in dropdowns and pressed button labels are clearly readable in both themes.
- **Point picks and the hotkey:** the trigger can no longer start a run during a point-pick countdown, and the banner Cancel button really cancels instead of answering the capture.
- **Keyboard trigger:** a keyboard trigger now works while Klick is focused, even after tabbing through controls.
- **Reset all:** resetting settings also unregisters Start with Windows and clears the last run's numbers.
- **Graph target in Double mode:** the dashed target line now matches the presses-per-second the chart plots.
- **About block:** the credit and action buttons sit on one aligned grid with even spacing, in both themes.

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
