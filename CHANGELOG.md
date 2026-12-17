# Changelog

What changed in Lumen, newest first. The version of the Mac app is `1.0.<number of commits>`, so each version range
below covers the commits of that day. Shown in Lumen under Settings → What's new.

## Unreleased · Rust version

### Changed
- Lumen is rewritten in Rust: one native program instead of a Java runtime. The web interface, the REST API and the
  live connection stay the same, so tablets and phones work as before.
- The Mac app has its own window with the whole interface – no browser needed – and is about 9 MB instead of 96 MB.
  Closing the window quits Lumen, after asking – the light output stops.
- The Mac app starts with a small window that asks how Lumen should run: **Open Lumen** (the whole interface in its
  window) or **Network only** (no interface on the Mac; network access is on, and the window shows the addresses to
  open on tablets and phones, with "Open window here" for later). "Remember my choice" skips the question from then
  on; Lumen → Ask at Next Start brings it back. Lumen → Switch to Network Only… goes over from the window while
  Lumen runs: it asks, then restarts in the network (the stage goes dark until the show is resumed).
- Projects of the Java version move over with export and import (`.lumen.json`); the Rust version keeps its own
  database (`lumen.sqlite`) and leaves the old one and its backups untouched.
- The installers for macOS, Windows and Linux contain the Rust version. On Windows and Linux Lumen uses the window of the
  system (WebView2, WebKitGTK); the portable Linux archive starts with `Lumen/lumen-desktop`.

## 1.0.119 · 2026-11-07

### Added
- CI: GitHub Actions build all tests on every push and pull request (`.github/workflows/ci.yml`).
- Installers for all three platforms via GitHub Actions (`.github/workflows/release.yml`), started by a version tag
  `v1.2.0` or manually: a DMG for macOS, an MSI for Windows and a deb package plus a portable archive for Linux,
  attached to a draft GitHub release. Snap deliberately left out: the deb and the portable archive run without the
  confinement rules (read-only SquashFS) that a snap would need.
- Desktop app on Windows and Linux: the data now lies with the system's application data (`%APPDATA%\Lumen` with the
  log in `%LOCALAPPDATA%\Lumen\Logs`, on Linux `~/.local/share/lumen` with the log in `~/.local/state/lumen`,
  following XDG) – on macOS as before in `~/Library`.
### Changed
- `DesktopSetup.forUser` chooses the data directories by operating system, so the Windows MSI and the Linux deb
  start correctly out of the box.

## 1.0.118 · 2026-11-07

### Changed
- Remote: blackout sits in the middle of the master bar, away from ▼ at the bottom right of the script.
- Script in the show, on the remote and in `#/view/script`: after GO the script no longer scrolls through the whole
  text to the new scene. It is in place at once, and the text read ahead below the cut glides up to the top from
  where it stood; a scene that was not read ahead (Back, chosen by hand) fades in.

## 1.0.113 · 2026-10-30

### Added
- Cue list on a phone, view only (`#/view/cues`, "🎬 Cues" in the header): the show time, the scene on stage with how
  far its script is ("3 / 12" in a bar that fills, like on the remote) and the next three, each with its name and cue
  note – no controls.

### Changed
- Remote: the script takes most of the screen and is larger (A−/A+ set its size); GO, ▼ and all other buttons are
  much smaller, in a narrow column on the left with now and next.
- Script in the show, on the remote and in `#/view/script`: below the script of the scene on stage comes a clear cut
  ("GO ▸" and the next scene in the color of GO) and then the script of the next scene, dimmed, to read ahead.
- Show: the current scene in the scene list shows how far its script is ("3 / 12" in a bar that fills), like the
  remote; the Script tab has the same bar.

## 1.0.112 · 2026-10-28

### Added
- Script: pauses. "⏸ Pause" in the script editor inserts a line `//|| Pause (info)||` – shown as ⏸ in the script,
  and a stop of its own when stepping through it in show mode and on the remote, like a speech. A light marker right
  before a pause changes the light with it. Before, a pause needed a made-up speaker such as `ALLE: pause`.
- Scenes: every light frame has its own Fade in and Fade out. The start frame holds the fade times of the GO into the
  scene (moved there from the scene settings above); a frame after a light marker sets how long its light fades in
  and the light before fades out when the script passes the marker – empty fields keep the scene's times. They travel
  with the project export.

### Changed
- Scenes: "▶ Show on stage" and "⇢ Fade in" (was "Rehearse fade") sit under each light frame – the start of the scene
  and every part after a light marker – so each light can be tried on its own. "⇢ Fade in" fades from the light that
  is on stage right now, whatever it is, with the fade times of the show; what is in both keeps running and does not
  move. Before, it jumped to the scene before (to its start, not its last part) and faded from there, so light that
  stays on in the show went out and came back.

### Removed
- Scenes: "Load into programmer", "Update from programmer" and the look history that belonged to it. A scene is
  changed through its compositions; their looks are updated in the composition or under Looks.

## 1.0.109 – 1.0.111 · 2026-10-26

### Added
- Show mode and the tablet remote: at the last speech of a scene, ▼ (or ↓) leads on to the next scene – the first
  press asks ("GO 4 Sunrise?"), a second one within 3 s is the GO. It works the same in a scene without text.
- Tablet remote: a bar behind the speech count ("3 / 5") shows how far the scene is.
- Script: a light marker followed only by stage directions (or nothing) is a stop of its own – ▲/▼ stop there, its
  light fades in and waits, the next ▼ goes on. No more placeholder speeches like "All: pause" to hold the light. A
  marker followed by speech still changes the light together with that speech.
- Fade times per composition in a scene (Scenes → a composition → Fade in / Fade out, optional): a composition with
  its own fade-in fades in that long at GO (after the delay of the scene), one with its own fade-out takes that long
  to fade out when it leaves the stage (next GO, a light marker, the end of the show). Empty fields keep the fade
  times of the scene. Where compositions share a fixture, the one with its own time wins, the longest of several.

### Changed
- In the scene settings the remove button of a look sits on the right, like the one of a composition.
- The light of a scene always sits in a yellow frame, like the parts after its light markers – also without markers.

### Fixed
- Tablet remote: the stage directions and the light marker right before the current speech stay in view – the speech
  no longer pushes them out at the top.
- Script preview in the scene editor counts the stops (speeches and light markers) instead of "0 sentences".

## 1.0.106 – 1.0.107 · 2026-10-14

### Added
- sACN (E1.31) output: each universe goes out by Art-Net, by sACN or both (Setup → Universes → Protocol). For sACN set
  the universe (sACN counts from 1; new universes suggest their number), the priority (100 by default) and whether it
  goes by multicast (recommended – every receiver set to that universe picks it up) or to fixed IP addresses. The
  network choice of a universe applies to sACN as well. Lumen announces its universes (universe discovery) and tells
  the receivers when it stops. Existing universes stay on Art-Net.
- Party mode: double-tap a pan/tilt pad (or use ⤢ on it) to open it large in a window and point the heads more
  precisely; the values are shown to a tenth of a percent. Arrow buttons beside the pad move it in steps of 0.5, 2 or
  5 % – for tablets, which have no arrow keys (on a keyboard the arrow keys do the same). On touch screens the small
  switches in a pad's corner are larger.

### Changed
- The output display in the header reads "DMX 40/s" (Art-Net and sACN together) instead of "Art-Net 40/s".
- `./run.sh --test` switches sACN off as well.

## 1.0.102 – 1.0.103 · 2026-10-12

### Added
- Quick setup in the patch: tick "Quick setup" while adding fixtures (or use "Quick setup…" for fixtures already
  patched) and Lumen makes intensity looks (0 / 50 / 100 %), color looks (red, orange, green, blue, violet), moves
  (line, circle, eight) for moving heads, a composition for each look, and a party row with a button for each – one
  button switches all the fixtures together. Optional, everything can be changed afterwards.
- Quick setup also works for moving heads with a color wheel or CMY: each color uses the closest wheel slot (from the
  slot colors in the fixture profile) or cyan/magenta/yellow. The colors become a palette of presets the looks refer
  to – change "Red" for the spot once and every look follows; the other wheel slots (e.g. yellow, white) are added to
  the palette as well.
- Party gradients: a party field can span several columns and show an intensity or color gradient; touch or drag along
  it to pick the brightness or color at once. Quick setup adds a row of them under the buttons.
- Several fixtures at once in the patch: shift-click (or cmd-click) fixtures in the channel grid, or tick them in the
  new list view (shift-click ticks a range; the choice of view is remembered on the device). For fixtures of one type
  the side panel offers quick setup for all of them together, plus "Locate all".
- Party pages: the party matrix can have up to 12 pages, shown as tabs in party mode (with the number of fields that
  are on). Add, rename, move and remove them in the setup tab "Party". Groups reach over all pages.
- Party fields can be several rows high, not only several columns wide.
- Folders for compositions and shared looks: the lists are grouped by folder (open and close them; the device
  remembers). Quick setup puts what it makes into "Auto generated", everything else starts in "Manual"; set the
  folder next to the name. What quick setup made earlier is moved to "Auto generated" on the update.
- Pan/tilt pads: a party field that points moving heads where you touch it – left to right is pan, bottom to top is
  tilt, within the limits set in the patch. Quick setup adds one for fixtures with pan and tilt, next to the gradients
  and in the group of the moves.

### Changed
- Party mode fills the window: the rows share the height, nothing scrolls.
- Project files are version 5 (party pages); files of version 3 and 4 still import, their matrix becomes the first
  page.
- Quick setup asks which party page its rows go on: a page of your choice, a new page named after the setup, or the
  first page with room.
- Setup → Party: "Reset field" empties a field (all places it covers).
- The explanations at the top of the setup pages moved below their content.
- Compositions: the list scrolls on its own, next to the composition being edited.

### Fixed
- Password managers such as 1Password no longer put their icon into Lumen's fields (e.g. a fixture's name) or open
  their menu while typing – Lumen has nothing for them to fill in.
- Party fields in a wide matrix keep words whole and shorten long group names instead of wrapping them.
- The header fits again: since the Remote link it ran off the right edge in setup mode on every screen below
  about 2000 px (mode switch cut off). The setup tabs now get a row of their own on screens narrower than 1900 px.

## 1.0.98 – 1.0.99 · 2026-10-11

### Added
- Show remote for a tablet (link "🎛 Remote" in the header, or `#/remote`): now and next, a big GO, Back, Pause,
  Finish fade, Stop, the keys of the scene, faders, master and blackout – nothing else. Choose the next scene with
  ▲/▼; the whole script of the scene with a big ▼ to the next speech (highlighted and kept in the middle). Works in
  show mode only, needs no PIN, the screen stays on; landscape and portrait.
- Show time: ⏱ how long the show has been running since the GO into the first scene, in the show view and on the
  remote. It stands still at the end of the show, ■ Stop resets it.

### Changed
- The Mac app turns off App Nap, so macOS cannot slow down the light output while Lumen is in the background.
- A server that restarts in show mode continues the show at once at the scene that was on stage, without waiting for
  "Resume". Lumen no longer sends a dark frame first, so Art-Net nodes that hold their last values stay lit through
  the restart. In setup mode the scene is still only offered.

## 1.0.95 – 1.0.96 · 2026-10-10

### Added
- View-only script (link "📜 Script" in the header, or `#/view/script`): follow the text of the scene on stage on a
  tablet or phone. The speech the operator is at is highlighted and kept in the middle; text size A− / A+, scrolling
  by hand pauses following until "Follow the show" or the next scene. No controls, no PIN, the screen stays on.

### Changed
- The view-only stage and the view-only script link to each other.

## 1.0.81 – 1.0.94 · 2026-10-08

### Added
- Moves for moving heads (new Setup tab "Moves"): draw figures in the pan/tilt grid (templates: circle, eight, lines,
  triangle, rectangle, random), lay them onto heads with size, shift, rotation, tempo, loop / once / ping-pong and an
  offset between the heads; each head can be shifted, mirrored and reversed. Preview in the browser and "Show on
  stage". A figure with one point is a fixed position.
- Scenes, light markers, keys and party fields play moves next to looks and compositions. A head without a move in
  the next scene stays where it is.
- Programmer: "Record position" turns where the selected heads point into a move; "Record scene" can put the position
  into the new scene as well.
- Move in dark per scene: heads that point somewhere else dim out, move while dark and dim in at their new place.
  Dim-out and travel times per project and scene.
- Pan/tilt limits per fixture in the patch: the show never leaves them, the programmer can still reach every point.
  The XY pad and the move editor show them as a frame.
- Project files version 4 with figures and moves.
- Fixture profile: DELIBANG LED moving head wash 7 × 10 W RGBW (9 / 14 channels).
- View-only stage for phones (`#/view`, "👁 View" in the top bar): the stage glowing live with the scene on
  stage, nothing to control.
- Show mode: "Stop" ends the show at once – scene, keys and faders to 0 without a fade, the next GO starts from the
  beginning. A second click confirms it.
- Show mode: a "Stage" tab next to Scenes, Script and DMX shows the stage view read-only, glowing like the output.
- Formatted script editor in the scene editor: speakers in their show colors, stage directions and light markers
  marked. A toolbar sets the speaker of a line, turns a selection into a stage direction and inserts a light marker.
- Version and changelog in Settings ("What's new").

### Changed
- Looks and presets no longer hold pan and tilt – positions come only from moves. Older project files lose them on
  import (with a warning in the log); position presets are gone.
- Scene editor: with light markers, the settings of each part (start and every marker) are framed.
- Show mode: a light marker changes the light within the scene box. The box lists the parts of the scene, a small bar
  under the marker shows the fade; the stack on the right and the big bar only move for scene changes.

### Fixed
- A fixture lit before and after a scene change or light marker dimmed down first (with a delay or a short fade-out
  almost to dark) and then up again. It now fades straight to its new level.
- Light markers waited for the delay of the scene; the delay is for the GO into the scene only.
- Scenes view: with many scenes the whole page scrolled, heading and editor too. Now only the list scrolls.

## 1.0.68 – 1.0.80 · 2026-10-06

### Added
- Three levels: looks (fixed values), compositions (steps playing looks) and scenes (compositions plus keys).
  Existing shows and project files are converted.
- Generators turn chase, color cycle, rainbow, wave and flicker into ordinary steps you can edit.
- Parallel steps: steps of a composition can start together and are shown side by side in a row.
- Light markers in the script (`//## Name (info)##`): every part of a scene gets light of its own, faded in when the
  script passes the marker. What is in both parts does not move.
- Looks can be used directly in scenes and their parts, next to compositions.
- Script: speakers ("Name: text") are marked and their speech indented; stage directions stand on lines of their own.
- Script preview in the scene editor, laid out as in show mode.
- Party mode as a matrix of fields: each switches a scene or composition on and off or shows a text, with label,
  fill and border color, toggle or flash, and groups in which only one field is on. Lines can separate the rows.
- Stage view: the programmer controls of the selected fixture as an overlay.
- Stage view: fixtures drawn as spot, LED bar or LED strip, with rotation and length.
- "Clear all" in the Programmer and Stage tabs resets every programmer value.
- The composition list marks the composition playing via "Show on stage".
- Show mode: the scene before, now, next and the one after as a stack; the eight key slots keep their place; the DMX
  tab shows only patched channels of all universes.

### Changed
- Faders play a composition instead of a scene; scenes outside the cue list are gone (faders take the first
  composition of their scene).
- Programmer: fixtures as a list instead of tiles; the controls take most of the width and use columns.
- Scenes view: the editor takes 70 % of the width, Save stays at the bottom.
- Show mode: up and down step from speech to speech instead of sentence by sentence.
- Dimmer packs without a master: the programmer shows "All channels" and each channel; no hidden master value is
  stored.
- lightmaXX LED Blinder 2: the two lamps are heads with a dimmer each.
- Project files are now version 3; versions 1 and 2 can still be imported.

### Fixed
- A look that sets only one head (e.g. channel 1 of a dimmer pack) played on the whole fixture.
- Deleting a fixture or a composition showed an error although it worked.
- The head chosen in the programmer stuck when another fixture was selected.

### Removed
- The first party mode: tap tempo, color palettes, group intensity and party buttons.

## 1.0.44 – 1.0.67 · 2026-10-05

### Added
- Fade times per scene: fade-in, fade-out and delay.
- Fade curves: linear, S-curve or square law, per project and scene.
- Rehearse the fade into a scene in setup mode.
- Printable cue list for the operator.
- Script in show mode: step through the text of each scene, all browsers follow.
- Duplicate a scene with its look, compositions and keys.
- Merge parts of the programmer into a scene; history with undo for scene looks.
- Presets for color, position and beam; scenes refer to them and change with them.
- Faders in show mode, e.g. house lights.
- Multi-pixel fixtures: heads in profiles, per-head values in programmer, output and compositions.
- Import fixture profiles from the Open Fixture Library.
- Network interface per universe; missing Art-Net nodes show up during the show.
- Mac app: Lumen.app in a DMG; shipped fixture profiles are updated unless you changed them.
- Party mode, first experimental step.

### Changed
- Sturdier show: reloads off the render lock, live connection watchdog, the screen stays on.
- Show view: only the script and cue list scroll, tabs and scene heading stay.
- Show and party mode only start from setup.

## 1.0.1 – 1.0.43 · 2026-10-02

### Added
- Fixture library in YAML with example profiles; projects and patch stored in SQLite.
- DMX engine with Art-Net output, discovery of nodes and unicast.
- Web UI: setup mode with projects, universes and patch; programmer with groups and live sync between browsers.
- Scenes, playback with GO, show mode, resume after a restart.
- Watchdog and health status of the light output.
- Project export and import, automatic database backups.
- Configuration PIN and network access for tablets and phones.
- Stage view with floor plan and live output; DMX monitor.
- Compositions: chases, color cycles, rainbows, waves and flicker running in scenes, with editor and preview.
- Extra keys in show mode; reorder scenes by drag & drop.
- `build.sh` and `run.sh`.
- Fixture profiles: LED moving head wash, Eurolite EDX-4 and ERX-4, Eurolite LED BAR-6 QCL, Stairville LED Flood
  Panel 150, lightmaXX LED Blinder 2, Rtktoup LED par, Robe Robin MiniMe.

### Fixed
- Gaps when patching several fixtures at once.
