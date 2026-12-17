# Lumen – Hinweise für Claude

DMX/Art-Net-Lichtsteuerung fürs Theater. Konzept und Planung stehen in `README.md` und `docs/`;
der aktuelle Stand steht in `docs/ROADMAP.md`.

**Sprache:** Alles auf **Englisch** – auch `README.md`, `docs/` und `CHANGELOG.md`, dazu Code, Kommentare, Doku-Kommentare,
Log- und Fehlermeldungen, API-Antworten, Testdaten, Beispielprofile in `fixture-types/` und die Web-Oberfläche. Nur
diese Datei (`CLAUDE.md`) bleibt auf Deutsch.

## Build & Run

Lumen ist in Rust geschrieben (Cargo-Workspace unter `crates/`); die frühere Java-Version ist entfernt. Bauen braucht
Rust (rustup, `~/.cargo/bin`) und Node – fehlt ein globales Node, nimmt `build.sh` das in `lumen-frontend/node/`.

Für den Alltag gibt es zwei Skripte im Projekt-Root (`--help` zeigt alle Optionen):

```bash
./build.sh              # Web-UI, Server und Desktop-App mit allen Tests; --fast ohne Tests, --clean vorher aufräumen
./run.sh                # startet den Server target/release/lumen (baut vorher, falls nötig); --build baut immer neu
./run.sh --test         # Art-Net/sACN aus, eigene DB data/test.sqlite – zum Ausprobieren ohne echte Geräte
./run.sh --desktop      # Desktop-App (eigenes Fenster, Tauri) statt nur Server
./run.sh -- --server.port=8099   # alles nach -- geht an Lumen
./package-mac.sh        # Mac-App: dist/Lumen-<Version>.dmg ohne Tests (--test mit Tests; Version 1.0.<Anzahl Commits>, --version 1.2.0 setzt sie)
```

CI: `.github/workflows/ci.yml` baut bei jedem Push und Pull Request alles mit allen Tests (`./build.sh`).
`.github/workflows/release.yml` baut auf einen Versionstag (`v1.2.0`) oder manuell die Installer für alle drei
Plattformen und hängt sie an einen Draft-Release: DMG (`package-mac.sh`), MSI und deb (Tauri-Bundler mit
`crates/lumen-desktop/tauri.bundle.conf.json`) und ein portables Archiv für Linux. Pushes, die das Packen ändern, bauen
die Installer zur Probe, ohne Release.

Cargo direkt (falls `cargo` nicht im PATH ist: `~/.cargo/bin/cargo`):

```bash
cargo test --workspace                         # alle Tests inkl. Architekturregeln (crates/lumen-app/tests/architecture.rs)
cargo run -p lumen-app -- --lumen.artnet.enabled=false --lumen.sacn.enabled=false   # Server → http://127.0.0.1:8080/actuator/health
cargo run -p lumen-desktop                     # Desktop-App
cargo test -p lumen-domain                     # nur ein Crate testen
```

Einstellungen: Defaults in `crates/lumen-app/src/config.rs`, optional `config/lumen.yml` (oder `--config=<Datei>`),
dann `--name=value`-Argumente mit denselben Namen wie früher in `application.yml` (z. B. `--server.port=8099`,
`--lumen.artnet.enabled=false`).

Die Desktop-App (`crates/lumen-desktop`, Tauri 2) startet den Server im selben Prozess und zeigt die Web-UI von
`http://127.0.0.1:<port>/` in einem nativen Fenster; Daten unter `~/Library/Application Support/Lumen`
(`lumen.sqlite`), Log unter `~/Library/Logs/Lumen`. Fenster schließen beendet Lumen wie ⌘Q, beides fragt vorher nach.
Beim Start fragt ein kleines Startfenster (`crates/lumen-desktop/ui/index.html`, spricht per Tauri-Commands mit der
App): „Open Lumen“ (ganze Oberfläche im Fenster) oder „Network only“ (keine Oberfläche, Netzwerkzugriff für diesen
Lauf erzwungen, Fenster zeigt die Adressen). „Remember my choice“ speichert `start-mode` im Datenordner, Menü
Lumen → Ask at Next Start löscht ihn. Der Server startet erst nach der Wahl. Lumen → Switch to Network Only… startet
den Server im selben Prozess neu mit Netzwerkzugriff (`restart_server`, Test `crates/lumen-app/tests/restart.rs`).

Frontend (`lumen-frontend`, Svelte 5 + Vite + TypeScript): `npm run build` (inkl. `svelte-check`) landet in
`lumen-frontend/dist` und wird vom Server ausgeliefert. Für schnelles UI-Arbeiten mit Hot Reload (Backend muss auf :8080 laufen, `/api` und `/ws`
werden durchgereicht):

```bash
cd lumen-frontend && PATH="$PWD/node:$PATH" npm run dev     # → http://localhost:5173
PATH="$PWD/node:$PATH" npm test                              # Vitest
```

Die App lauscht auf UDP 6454 (Art-Net-Discovery). Der eigene ESP8266-Dimmer (Firmware in
`~/Documents/PlatformIO/Projects/Artnet`) ist die Test-Hardware. Beim Testen mit laufender App keine DMX-Werte an
echte Geräte schicken, ohne zu fragen – zum Ausprobieren `./run.sh --test` bzw. `--lumen.artnet.enabled=false
--lumen.sacn.enabled=false`.

Daten der früheren Java-Version (`lumen.db`, Backups `*.db`) bleiben unangetastet: die Rust-Version nutzt
`lumen.sqlite` und Backups `*.sqlite`, eine fremde Datenbank wird nicht geöffnet. Projekte kommen per Export/Import
(`.lumen.json`, Version 2–5) herüber.

Hinweis: Das Projekt liegt in `~/Documents`. Synchronisiert iCloud diesen Ordner, können Duplikate in `target/`
entstehen. Dann hilft `./build.sh --clean`.

Rust (Edition 2024), axum 0.8 + tokio, rusqlite, Tauri 2. Relative Pfade wie `fixture-types/`,
`data/lumen.sqlite` (wird beim Start angelegt, nicht eingecheckt) und `lumen-frontend/dist` beziehen sich auf das
Arbeitsverzeichnis (Projekt-Root).

## Architekturregeln (hexagonal)

- `lumen-domain` – reines Rust ohne Lumen- oder Framework-Abhängigkeiten (serde für die gespeicherten Dokumente ist erlaubt).
- `lumen-application` – Use Cases + Ports (Traits wie `Store`, `DmxOutput`, `NodeDirectory`), hängt nur von
  `lumen-domain` ab, kein axum/tokio/rusqlite.
- `lumen-adapter-*` – Adapter (sqlite, library-yaml, artnet, sacn, web), hängen nur von Domain/Application ab, nicht
  voneinander.
- `lumen-app` – Konfiguration, Verdrahtung, `lumen`-Binary; `lumen-desktop` – Tauri-App. Nur diese beiden kennen
  die Adapter.
- `crates/lumen-app/tests/architecture.rs` prüft die Regeln anhand der `Cargo.toml`-Abhängigkeiten.
- REST-Antworten sind DTOs im Web-Adapter (camelCase, Fehler als RFC-9457-Problem-JSON), Domain-Objekte werden nicht
  direkt serialisiert.
- Frontend: Design-Tokens in `src/app.css` (CSS-Variablen), API-Typen in `src/lib/types.ts` passend zu den DTOs halten,
  reine Logik in `src/lib/*.ts` mit Vitest testen. `svelte-check` läuft mit `--fail-on-warnings` (inkl. a11y).
- Persistenz: Dokument-Store (`records(kind, id, owner, data)` als JSON). Schema-Änderungen nur als neuer Eintrag in
  `MIGRATIONS` (`crates/lumen-adapter-sqlite`), bestehende nie ändern; Felder in Dokumenten mit Default ergänzen.
- Zeitabhängige Logik (Fades, Auto-Follow) bekommt eine `Clock` injiziert und wird ohne Server getestet.
- Events (`StateEvents`) erst nach dem Freigeben von Locks veröffentlichen; Services, die Events abonnieren, halten
  sich selbst nur per `Weak`.
