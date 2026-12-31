# Changelog

All notable changes to Klick are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.4.7] - 2026-12-31

### Fixed

- **Emergency stop:** Ctrl + Shift + F12 now stops a run even when another app has claimed that shortcut, instead of the chord being swallowed with nothing happening.
- **Emergency stop with F12 target:** when F12 is the press target and the keyboard fallback is active, the emergency chord still stops the run instead of being read as the clicker's own press.
- **Corner stop:** holding the pointer in the top-left corner now stops Spot, Area and Route runs even when the visit falls between the corner watch samples.
- **Stuck button or key:** if releasing a press fails, Klick now keeps retrying the release while idle instead of leaving the button or key down until the next run.
- **Trigger while hidden:** hiding Klick with a text field focused no longer leaves the hotkey ignored, so the press that should stop a run always gets through.
- **Keys typed in Klick:** a trigger key typed into a Klick text field can no longer start a run after focus leaves the field.
- **Superseded run:** a run that was already replaced can no longer stop the new run with its old reason or limit.
- **Second launch:** launching Klick again in the first moment after it starts now reliably brings the running copy forward instead of exiting silently.
- **Speed readout:** the live speed graph target now follows speed edits and profile switches made during a run.
- **Input check label:** a press swallowed for capture is no longer misreported as the emergency stop chord.
- **Update cleanup:** update cleanup never deletes your own files that merely share a name prefix with Klick's update files.
- **Update rollback names:** rolling back never overwrites the last kept failed copy when every numbered name is taken.
- **Unguarded start:** if the single-instance guard itself fails, that copy runs without touching update counting, cleanup, rollback notices or healthy-start confirmation, so it can never disturb a running copy.

## [0.4.6] - 2026-12-28

### Fixed

- **Random pauses:** a short random pause no longer makes the clicks after it come faster than the speed you set; the timing stays anchored to the schedule.
- **Time limit:** a press can no longer land after the stop-after time has already run out.
- **PrintScreen and Pause targets:** PrintScreen no longer presses nothing, and Pause no longer presses NumLock or Left Ctrl instead; both keys now press themselves.
- **Update rollback record:** a release tag with build text after a `+` can no longer corrupt the small record that counts failed starts, so rollback protection stays intact.
- **Update addresses:** an update address carrying a space, a control character, a quote or a backslash is now refused instead of being read one way by Klick and another way by Windows.
- **Update notes:** setting names with underscores in the release notes keep their underscores instead of being mangled, `__bold__` text now shows as bold like `**bold**` does, and notes full of brackets or underscores no longer slow the update dialog down.
- **Prerelease version numbers:** very large numbers in a prerelease tag are compared as numbers, not as text, so a newer prerelease is no longer read as older than the one before it.
- **Failed-start count:** the count of failed starts after an update can no longer overflow and wrap around, which could have kept a broken update retrying instead of rolling back.
- **Lost tray icon:** if Windows drops Klick's tray icon, Klick now brings it back by itself instead of leaving a start-in-tray copy with no way to open it.
- **Dismissed update stays dismissed:** saving or loading a profile no longer drops your Later choice, so the same update banner does not come back unasked.
- **Main button explanation:** the hover explanation on the disabled START/STOP button now actually shows, instead of never appearing.
- **Update banner and dialog at small sizes:** the update banner and dialog no longer overflow the window when the frame is clamped to fit a small display.
- **Rows at small widths:** two rows that spilled past the edge at clamped window widths now fit inside the frame.
- **Log file link:** if a link sits where the log file belongs, Klick no longer writes log lines through it into whatever file it points at.
- **Identical-looking profile names:** a profile name ending in an invisible joiner character is no longer accepted as a second profile that looks exactly like an existing one.
- **Settings folder deleted mid-run:** if the settings folder is deleted while Klick is running, the next save recreates it instead of every later save failing.
- **F12 click target:** a hand-edited settings file that names F12 as the press target is now reset instead of loading that way, so a click can never trip the Ctrl + Shift + F12 emergency stop.
- **Auto profile switch:** a profile that auto-switch has just loaded is no longer overwritten when the window writes its settings back, so the switch actually sticks.
- **Update address escapes:** an update address whose path uses `.` or `..` segments to step outside Klick's own GitHub release path is now refused instead of passing the address check.
- **Version tags:** a release tag with a doubled leading `v`, like `vv0.5.0`, is now refused as not a version instead of being read as a plain version number.
- **Very slow speeds:** the stall check behind the click timing now stays exact at huge intervals, so a very slow schedule is no longer mistaken for a stall and re-anchored.
- **Dismissed version name:** the name of the update version you dismissed with Later now reads back exactly as it was saved, instead of changing a little on every save and load.

## [0.4.5] - 2026-12-27

### Fixed

- **Settings and profile recovery:** an empty or cut-off settings or profile file no longer defeats the backup copy or overwrites it, so Klick falls back to the last good settings instead of losing them.
- **Second copy while running as administrator:** launching Klick again while an elevated copy is already running now correctly finds that copy instead of failing open, and the log says plainly what happened.
- **Hotkey listening:** a brief tap no longer leaves dead mouse and keyboard listening unrepaired, a failed repair is now shown as a warning, and after repeated failures Klick falls back to polling so the hotkey keeps working.
- **Stuck or forgotten presses:** a press can no longer be left stuck down or forgotten by a timing race, and no press can land after the emergency stop or the corner stop has already tripped.
- **Update confirmation:** a finished update is now confirmed even while Klick sits in the tray, the confirmation is tied to the exact version that was installed, and closing Klick cleanly also confirms it, so a good update is never rolled back by mistake.
- **Verified update install:** the fallback copy path now syncs and hash-checks the new exe like the main path, and a download is capped at the exact published size instead of being allowed to run past it.
- **All-time totals:** impossibly large click or time totals from a hand-edited settings file no longer break every later save, and huge session times are banked exactly instead of wrapping or vanishing.
- **Settings backup:** a failed settings save no longer consumes the backup copy, so the last good settings stay recoverable.
- **Left Hold over the test pad:** holding the left button as the trigger over the test pad no longer confuses the trigger with the click target.
- **Auto profile switch:** it no longer reloads from disk twice a second, and saving a profile no longer stomps the profile auto-switch just loaded.
- **Route editing:** removing and moving route points together can no longer crash Klick.
- **Tray wake:** moving over the tray icon no longer wakes Klick by mistake; only a real click does.
- **Start with Windows:** the startup entry is compared correctly for long and expanded paths, the missing registry key is created when needed, and the entry is verified before it is removed.
- **Profile names:** names that look identical to an existing profile are refused up front instead of creating a confusing duplicate.
- **Graphics fallback:** the anti-aliasing retry now only happens before the first frame of logic, so it can no longer disturb a running session.
- **Diagnostics and counts:** invisible characters are stripped from diagnostic text, and the live counts can no longer panic or overflow.
- **Button contrast:** the armed danger button and the selected control in the light theme are now clearly readable in both themes, including while hovering.
- **Keyboard order:** Tab now moves through the window in the order you see it — footer icons last, Telegram before GitHub, and the Advanced rows, route buttons, update banner and update dialog all step left to right instead of jumping backwards.
- **Update dialog focus:** the dialog now starts with the safe choice focused, so Space and Enter work the moment it opens, including when a manual check finds the update while the dialog is already open.
- **Test pad:** it is no longer a fake button that takes keyboard focus but ignores Space and Enter; it now reports clicks only.
- **Keyboard explanations:** switch explanations and footer icon names now appear on keyboard focus too, not only on mouse hover.
- **Speed slider focus:** the clicks-per-second slider now shows a visible focus ring when reached by keyboard.
- **Quitting during an update install:** closing Klick, quitting from the tray or restarting as administrator can no longer kill the process in the middle of replacing the exe; whichever side wins the race, the other stops cleanly.
- **Stuck press of the other kind:** if a key release was blocked and you switch to clicking a mouse button (or the other way round), Klick now waits for the stuck input instead of pressing over it.
- **Auto profile switch freshness:** a profile waiting to load while a run finishes is now read fresh from disk when it applies, so edits or deletion during a long run are honoured instead of loading a stale copy.
- **Test pad under the update dialog:** holding the left button over the update dialog no longer starts a run through the test pad hidden underneath it.

## [0.4.4] - 2026-12-26

### Fixed

- **Settings tooltips:** Always on top, Minimize to tray and Start in tray now carry the same hover explanations as every other switch.
- **View release link:** the update dialog only opens release pages from Klick's own GitHub repository, never another address from the release data.

## [0.4.3] - 2026-12-26

### Changed

- **Settings tab rebuilt:** Window, Tray and Input check on the left, System, Safety and About on the right, as grouped lists with one row height, labels on the left and controls on the right, and section headers aligned across both panels.
- **Less text:** the helper sentences under the switches are gone (the explanations are hover tooltips now), the input check hint is one short line, and About is the name, maker, settings file path and buttons with no paragraph.
- **Emergency stop and input check:** the stop chord shows as key caps in Safety, the hotkey row has a status dot, and the mouse and keyboard rows read as plain event counts.
- **About buttons:** Telegram and GitHub sit beside the name and maker, and Check for updates, Open settings folder, Reset all and Quit form one even two-column grid.

### Fixed

- **Failed update check:** the About button now says the update failed and offers a retry instead of quietly returning to the plain Check for updates label.
- **Settings alignment:** section headers line up row for row across both panels, a clamped narrow window stacks the panels instead of overflowing the right one, and the settings file path uses its full row and keeps the file name visible on long paths.
- **Update button while checking:** clicking it during the automatic start check now opens the update dialog instead of doing nothing, and the button names the step it is on while downloading, verifying and installing.
- **Reset honesty:** if Start with Windows cannot be turned off during a reset, the message now says so instead of claiming everything is back to defaults.

## [0.4.2] - 2026-12-25

### Added

- **Auto-update:** Klick checks GitHub for a newer version on start (Settings can turn the check off, and About has a Check for updates button); a banner shows what changed, and nothing ever installs without your click in the update dialog.
- **Verified installs:** the downloaded exe is checked against the SHA-256 checksum GitHub publishes for it before anything is replaced, a mismatch or a missing checksum refuses the install, and your settings and profiles beside the exe are never touched.
- **Rollback:** if a new version fails to start three times in a row, Klick restores the previous exe by itself and tells you plainly; installing also waits until clicking has stopped, so the exe is never swapped under a run.

### Fixed

- **Cancelling a download:** cancelling no longer leaves a phantom download running forever with the dialog and checks blocked, and a failed install cannot flip back to installing on the next check.
- **Installed but could not reopen:** if the new version cannot reopen itself, Klick now says so and can still be closed normally instead of refusing to quit.
- **Rollback copy kept longer:** the previous exe is only deleted after the new version has run healthily for a few seconds and that is recorded, so a crash right after starting still rolls back.
- **Update markers:** the small files that guard an install are written atomically, so a crash or power loss cannot tear one and silently drop rollback protection; a launch count that cannot be saved rolls back instead of retrying forever.
- **Redirect safety:** if Windows cannot be told to stop following redirects itself, the update check refuses instead of letting a redirect leave the allowed GitHub addresses unchecked.
- **Unusable releases refused early:** a release with no checksum or an implausible size is refused before downloading, not after.
- **After a rollback:** the version that failed is not offered again on the same start, its notice is never silently dropped behind another warning, and if the restored copy cannot reopen, Klick closes so the next open starts it instead of running the failed build.
- **Update checks answered:** pressing Check for updates during the automatic startup check now shows that check's answer, even when it fails.
- **Restart as administrator:** restarting as administrator during the installing seconds now waits plainly instead of spawning a copy and silently losing the restart.
- **Leftovers cleaned:** the staging folder and staged file are removed on cancel and failure paths too, and a dangling link at the rollback path no longer blocks every future update.

## [0.4.1] - 2026-12-24

### Added

- **Readable names:** profile and window names with non-English letters (accents, Persian, Greek, Cyrillic) now draw with Windows' own fonts instead of missing-glyph boxes; the names themselves were already kept and matched correctly.

### Changed

- **Settings file:** hand-edited values still load in plain spellings (any case, quoted numbers, yes/no), but exotic spellings no longer silently change a value — a fractional count like `100.9` now fails visibly instead of quietly becoming 100.
- **Key names:** media, browser and menu keys show their names when captured instead of raw codes, and common key spellings (`NumPad5`, `ArrowUp`, `Spacebar`) load from a hand-edited settings file.

### Fixed

- **Extended keys:** volume, media, browser and navigation keys now press the right key; some sent the scan code of an unrelated letter key before.
- **Stuck press:** if Windows blocks a release (for example the app in front runs as administrator), the next press releases the stuck button or key first instead of forgetting it, and quitting mid-press no longer strands it.
- **Counts:** a click that lands just as a run stops is counted in the totals and the run summary instead of vanishing between them.
- **Slow rates:** the live CPS readout and tray tooltip no longer read `0/s` at slow rates, and the readout drops to zero through a pause instead of showing the old rate.
- **Start with Windows:** the checkbox now reads correctly for very long install paths and for entries stored in expanded form, and never reads on for a command that would launch a different exe.
- **Auto-switch:** long window titles match in full instead of being cut off, and a reserved name like `CON` now explains itself instead of telling you to save a profile with that name.
- **Reserved names:** profile names Windows reserves (`COM0`, `LPT0` and the superscript forms) are refused up front with a clear message instead of failing on save.
- **Settings file:** a file saved by Notepad as Unicode (UTF-16 or with a byte-order mark) still loads instead of dropping every setting to defaults.
- **Emergency stop:** while another app owns `Ctrl + Shift + F12`, Klick no longer wakes its window every two seconds; the warning still appears and clears on its own.

## [0.4.0] - 2026-12-22

### Added

- **Profiles tab:** save the current clicker setup under a name and load or delete it any time; profiles are plain files saved beside the settings file and survive restarts, and overwriting or deleting one asks for a second click first.
- **Auto profile switch (off by default):** when the app in front matches a window name you set on the Profiles tab, the profile saved under that name loads, and the setup you had before returns when it goes away, when you turn it off, or when Klick exits; a running clicker is never interrupted and a switch that has to wait is retried, not dropped.
- **All-time totals:** clicks and time from every finished run add up across runs and restarts, shown as one line under the live numbers and cleared by Reset all.

### Changed

- **Settings file:** new optional keys (all-time counters, auto-switch name and state) are written by Klick and ignored by older versions; old 0.3.x settings files still load unchanged, and press targets are still written in the exact old format.
- **Tabs:** the header now has Clicker, Advanced, Profiles and Settings, every tab fills the fixed 960 × 660 frame on the same layout grid, and the test pad keeps its full height.
- **Text and edges:** every button, tab and segmented label now sits dead centre, rounded edges and gradient fills are anti-aliased smooth instead of stair-stepped, and the Profiles list sits in its own panel area with a centred empty state instead of a blank void.

### Fixed

- **Long names:** profile and window names with non-English letters are kept as typed and bounded safely instead of being mangled into underscores or crashing Klick.
- **Reset all:** resetting while an auto-switch profile is active no longer lets the old setup come back over the defaults, and auto-switch window names with non-English letters now match case-insensitively like the rest.
- **Auto-switch start:** if the auto-switch watcher cannot start, Klick now says so instead of showing it as on while nothing watches.
- **Settings save:** a deferred settings save now retries on its own even while Klick is hidden in the tray.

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

- Press durations at the widest setting (short press, maximum variation) no longer pile onto exactly the requested length on about a third of presses; the sampler keeps resampling until a draw lands in range, as it was always meant to.
- A run that reaches its click limit on the same click that completes a burst no longer takes the full burst rest before stopping; it stops at once.
- Picked-point coordinates from a hand-edited settings file are now bounded like the area's, so an extreme value can no longer wrap the pointer to the wrong side of the screen.
- A second launch can no longer break the running copy's settings save: the folder-writability probe used the save temp's filename and could delete it mid-save. It uses its own name now.
- A failed settings-backup refresh is now written to the log instead of passing silently.
- Restarting as administrator now waits up to ~30 s for the old copy to close (it always closes — it launched the new one), so a slow shutdown can no longer leave no Klick running.
- Quitting from the tray without ever opening the window no longer resets the saved window size to the default.
- During a point-pick countdown the controls and tabs are now locked, like they are during a hotkey capture, so the landing pick cannot silently undo a change made underneath it.
- The click-rate graph no longer shows the previous run's bars when a run is stopped and a new one started while the window is hidden in the tray.

## [0.1.1] - 2026-12-09

### Fixed

- "Start in the tray" now works: with the setting on, Klick starts hidden in the tray on every launch (including the Start-with-Windows `--tray` launch) instead of opening its window. The window framework shows the window after the first frame regardless of the requested hidden start; the app now orders the hidden state again at creation so it is applied in the same turn.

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
