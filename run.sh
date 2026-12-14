#!/usr/bin/env bash
# Starts Lumen; the UI is then at http://127.0.0.1:8080
#
#   ./run.sh                  normal start: project data in data/lumen.sqlite, Art-Net and sACN output on
#   ./run.sh --test           safe try-out: Art-Net and sACN off (no DMX to real devices), own database
#                             data/test.sqlite, backups in data/test-backups/
#   ./run.sh --desktop        the desktop app (own window) instead of the server alone
#   ./run.sh --build          build first (without tests), then start
#   ./run.sh -- <options>     everything after -- goes to Lumen, e.g. -- --server.port=8099
#
# If nothing is built yet, it is built first. Stop Lumen with Ctrl+C.
# On macOS the Mac does not go to sleep while Lumen runs (caffeinate).
set -euo pipefail
cd "$(dirname "$0")"

usage() {
	sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//'
}

test_mode=false
build=false
desktop=false
lumen_args=()
while [ $# -gt 0 ]; do
	case "$1" in
		--test) test_mode=true ;;
		--build) build=true ;;
		--desktop) desktop=true ;;
		-h | --help) usage; exit 0 ;;
		--) shift; lumen_args+=("$@"); break ;;
		*) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
	esac
	shift
done

binary=target/release/lumen
if $desktop; then
	binary=target/release/lumen-desktop
fi
# builds when asked, when something is missing, or when the code changed since the last build
outdated() {
	[ ! -x "$binary" ] || [ ! -f lumen-frontend/dist/index.html ] && return 0
	[ -n "$(find crates Cargo.toml Cargo.lock -newer "$binary" -type f \
		-not -path '*/gen/*' -not -name '.DS_Store' -print -quit 2>/dev/null)" ] && return 0
	[ -n "$(find lumen-frontend/src lumen-frontend/index.html lumen-frontend/package.json \
		-newer lumen-frontend/dist/index.html -type f -print -quit 2>/dev/null)" ]
}
if $build || outdated; then
	echo "▶ Building (the code is newer than the last build) …"
	./build.sh --fast
fi

# the port Lumen will use (default 8080, or --server.port=… after --)
port=8080
for arg in ${lumen_args[@]+"${lumen_args[@]}"}; do
	case "$arg" in --server.port=*) port="${arg#--server.port=}" ;; esac
done
if lsof -nP -iTCP:"$port" -sTCP:LISTEN >/dev/null 2>&1; then
	echo "Port $port is already in use – is Lumen already running?" >&2
	lsof -nP -iTCP:"$port" -sTCP:LISTEN 2>/dev/null >&2 || true
	exit 1
fi

args=()
if $test_mode; then
	echo "▶ Starting Lumen in test mode: Art-Net and sACN off, database data/test.sqlite"
	args+=(--lumen.artnet.enabled=false --lumen.sacn.enabled=false --lumen.database-file=data/test.sqlite --lumen.backup.dir=data/test-backups)
elif $desktop; then
	echo "▶ Starting the Lumen desktop app: data in ~/Library/Application Support/Lumen, Art-Net and sACN output on"
else
	echo "▶ Starting Lumen: database data/lumen.sqlite, Art-Net and sACN output on"
fi
echo "  UI: http://127.0.0.1:$port   (stop with Ctrl+C)"

# a sleeping Mac sends no Art-Net and the light freezes; caffeinate ends by itself when Lumen (this PID after exec)
# exits. The screen may still turn off – the browser keeps it on in the show view.
if command -v caffeinate >/dev/null 2>&1; then
	caffeinate -i -w $$ &
	echo "  The Mac will not go to sleep while Lumen runs"
fi

# fixture-types/, data/ and lumen-frontend/dist are resolved relative to the project folder
exec "$binary" ${args[@]+"${args[@]}"} ${lumen_args[@]+"${lumen_args[@]}"}
