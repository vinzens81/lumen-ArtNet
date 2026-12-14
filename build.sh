#!/usr/bin/env bash
# Builds Lumen: the web UI (lumen-frontend/dist), the server (target/release/lumen) and the desktop app
# (target/release/lumen-desktop).
#
#   ./build.sh          build with all tests (Rust incl. architecture rules, Vitest, svelte-check)
#   ./build.sh --fast   build without tests – e.g. before trying something out
#   ./build.sh --clean  remove earlier build output first (e.g. after iCloud made copies in target/)
#
# Needs Rust (rustup) and Node; the Node that Maven downloaded to lumen-frontend/node is used if there is no other.
set -euo pipefail
cd "$(dirname "$0")"

usage() {
	sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'
}

tests=true
clean=false
for arg in "$@"; do
	case "$arg" in
		--fast) tests=false ;;
		--clean) clean=true ;;
		-h | --help) usage; exit 0 ;;
		*) echo "Unknown option: $arg" >&2; usage >&2; exit 2 ;;
	esac
done

cargo=cargo
if ! command -v cargo >/dev/null 2>&1; then
	cargo="$HOME/.cargo/bin/cargo"
	if [ ! -x "$cargo" ]; then
		echo "Rust is not installed – install it with rustup (https://rustup.rs)." >&2
		exit 1
	fi
fi
if ! command -v npm >/dev/null 2>&1; then
	if [ -x lumen-frontend/node/npm ]; then
		export PATH="$PWD/lumen-frontend/node:$PATH"
	else
		echo "Node is not installed (it builds the web UI)." >&2
		exit 1
	fi
fi

# runs a step quietly; its output is shown only when it fails
step() {
	local name="$1"
	shift
	local log
	log=$(mktemp)
	if ! "$@" >"$log" 2>&1; then
		cat "$log" >&2
		rm -f "$log"
		echo "✘ $name failed" >&2
		exit 1
	fi
	rm -f "$log"
}

start=$(date +%s)
if $clean; then
	rm -rf target lumen-frontend/dist
fi

if $tests; then
	echo "▶ Building Lumen with all tests …"
else
	echo "▶ Building Lumen without tests …"
fi

if [ ! -d lumen-frontend/node_modules ]; then
	step "npm install" npm --prefix lumen-frontend install --no-audit --no-fund
fi
step "Web UI build (svelte-check + Vite)" npm --prefix lumen-frontend run build
if $tests; then
	step "Web UI tests (Vitest)" npm --prefix lumen-frontend test
	step "Rust tests" "$cargo" test --workspace
fi
step "Rust build" "$cargo" build --release -p lumen-app -p lumen-desktop

echo "✔ Done in $(($(date +%s) - start)) s: target/release/lumen, target/release/lumen-desktop"
echo "  Start with ./run.sh (or ./run.sh --desktop)"
