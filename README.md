# Lumen – DMX/Art-Net lighting control for the theatre

> Working title "Lumen" – may be renamed at any time.

A lighting control for theatre plays: a Rust server provides a modern web interface – in the browser or in its own
desktop window – that controls
DMX fixtures via **Art-Net** or **sACN** (E1.31). A show is a list of **scenes** that cross-fade into each other on **GO**, with fade-out
and fade-in running in parallel.

```
 Browser (tablet / laptop) or the desktop app's window
   ├─ Setup:     project, patch, build scenes
   └─ Show:      scene list, GO, master, blackout
        │  HTTP + WebSocket
        ▼
 ┌──────────────────────────────┐       Art-Net (UDP 6454)       ┌──────────────┐
 │  Lumen server (Rust, axum)   │ ─────────────────────────────▶ │ Art-Net node │──DMX──▶ 💡💡💡
 │  hexagonal, Cargo workspace  │                                └──────────────┘
 └──────────────────────────────┘
     ▲ reads                 ▲ reads/writes
 fixture-types/*.yml      data/lumen.sqlite (SQLite)
 fixture library          projects: patch, universes, scenes, fade times
```

## Goals

- **Flexible:** new fixture types by dropping in a YAML file, without recompiling.
- **Project-based:** each play or venue is a project in SQLite with its own patch and scenes.
- **Show-ready:** separate modes for setup and show, robust playback, resume after a restart.
- **Clean:** hexagonal architecture, a domain without framework dependencies, easy to test.
- **Beautiful:** a dark, "glowing" UI, touch-friendly for tablets.
- **Iterative:** every stage of development runs on its own.
- **Extensible:** a party mode for classic live lighting control sits next to the show mode; the engine is built for it.

## Documentation

| Document | Content |
|---|---|
| [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) | Hexagonal architecture, modules, domain, DMX engine, Art-Net, sACN, API |
| [docs/FIXTURE-LIBRARY.md](docs/FIXTURE-LIBRARY.md) | YAML format of the fixture library |
| [docs/PROJECT-DATA.md](docs/PROJECT-DATA.md) | SQLite schema for projects, patch and scenes |
| [docs/PLAYBACK.md](docs/PLAYBACK.md) | Scenes, fade-in/stay/fade-out, cross-fade logic, GO |
| [docs/UI.md](docs/UI.md) | Setup and show mode, look & feel |
| [docs/LOOKS-COMPOSITIONS-SCENES.md](docs/LOOKS-COMPOSITIONS-SCENES.md) | Looks → compositions → scenes: the three levels of a show, generators for effects, mixing rules |
| [docs/MIDI.md](docs/MIDI.md) | *Optional:* USB MIDI controller with faders & buttons, MIDI learn, LED feedback |
| [docs/DMX-INPUT.md](docs/DMX-INPUT.md) | *Proposal:* DMX input from an external console via an input patch |
| [docs/PARTY-MODE.md](docs/PARTY-MODE.md) | Party mode: live control from a matrix of fields |
| [docs/MOVEMENT.md](docs/MOVEMENT.md) | Moves – drawn figures for pan/tilt fixtures, size, shift, offset |
| [docs/ROADMAP.md](docs/ROADMAP.md) | Iterative steps with a definition of done |

## Getting started

```bash
./build.sh            # web UI, server and desktop app, with all tests (needs Rust and Node)
./run.sh --test       # try it out: Art-Net and sACN off, own database → http://127.0.0.1:8080
./run.sh              # with Art-Net and sACN output
./run.sh --desktop    # the desktop app with its own window
./package-mac.sh      # Mac app as dist/Lumen-<version>.dmg
```

The desktop app first asks how Lumen should run: **Open Lumen** shows the whole interface in its window, **Network
only** keeps the Mac free of it – Lumen runs in the background with network access on and is operated from tablets,
phones or other computers; the start window lists their addresses. "Remember my choice" skips the question, Lumen →
Ask at Next Start brings it back. While Lumen runs with its window, Lumen → Switch to Network Only… restarts it in the
network (after asking: the stage goes dark until the show is resumed).

## Building a release

Every push and pull request runs all tests on GitHub Actions (`ci.yml`). The installers for the three platforms are
built by `release.yml`:

```bash
./build.sh                           # everything green locally
git tag v1.2.0 && git push --tags    # starts the release build
```

The tag (`v` + version, e.g. `v1.2.0`) starts three parallel jobs that build and attach to a **draft GitHub release**:

| Platform | Artifact |
|---|---|
| macOS | `Lumen-<version>.dmg` |
| Windows | `Lumen-<version>.msi` |
| Linux | `lumen_<version>_amd64.deb` and a portable `Lumen-<version>-linux.tar.gz` |

Without a tag, the workflow can also be started manually ("Run workflow") with an explicit version. The release
stays a draft until it is published on GitHub — check the artifacts once, add notes, then publish.

A push that changes the packaging itself builds the installers as a test, without a release.

Locally, `package-mac.sh` builds only the macOS DMG. The MSI and the deb come from the Tauri bundler
(`crates/lumen-desktop/tauri.bundle.conf.json`). Data lives in the system's application data (`~/Library/...` on macOS,
`%APPDATA%\Lumen` on Windows, `~/.local/share/lumen` on Linux).

## Tech stack

Lumen was first written in Java/Spring Boot and rewritten in Rust (see [ROADMAP.md](docs/ROADMAP.md), iteration R).
Building needs Rust ([rustup](https://rustup.rs)) and Node (for the web UI).

| Area | Choice |
|---|---|
| Language | Rust (edition 2024), Cargo workspace under `crates/` |
| HTTP + WebSocket | axum 0.8 on tokio; errors as RFC 9457 problem JSON |
| Desktop app | Tauri 2: the server runs in-process, its web UI in a native window |
| Fixture library | YAML via `serde_yaml_ng` |
| Project data | SQLite via `rusqlite` (bundled), a small document store with numbered migrations |
| Art-Net | Own lean implementation (ArtDmx, ArtPoll discovery) |
| sACN | Own lean implementation (E1.31 data packets, multicast or unicast, universe discovery) |
| Tests | `cargo test`, incl. dependency rules between the crates and an in-process API test |
| Frontend | Vite + TypeScript + Svelte 5, built into `lumen-frontend/dist`, served by the server |

## License

Copyright (C) 2026 vinzens81

Lumen is free software: you can redistribute it and/or modify it under the terms of the GNU General Public License
as published by the Free Software Foundation, either version 3 of the License, or (at your option) any later
version. It is distributed in the hope that it will be useful, but WITHOUT ANY WARRANTY; without even the implied
warranty of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See [LICENSE](LICENSE) for the full text.

The libraries Lumen uses keep their own licenses (Apache-2.0, MIT, BSD; the fonts Inter and JetBrains Mono are under
the SIL Open Font License 1.1). Fixture profiles imported from the
[Open Fixture Library](https://open-fixture-library.org) are under the MIT license.
