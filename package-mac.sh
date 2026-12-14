#!/usr/bin/env bash
# Builds the Mac app: dist/Lumen-<version>.dmg with Lumen.app (the desktop app, web UI and fixture profiles inside).
#
#   ./package-mac.sh                    build without tests and package, version 1.0.<number of commits>
#   ./package-mac.sh --version 1.2.0    with an explicit version (macOS wants 1–3 numbers, the first at least 1)
#   ./package-mac.sh --test             build with all tests first
#   ./package-mac.sh --no-build         package what is already built
#
# Install: open the DMG and drag Lumen into "Applications". An installed Lumen is replaced by the new one; the
# data stays in ~/Library/Application Support/Lumen. The app is not signed with an Apple developer ID: if macOS
# refuses to open a copied DMG, right-click Lumen.app → Open (only the first time).
set -euo pipefail
cd "$(dirname "$0")"

usage() {
	sed -n '2,11p' "$0" | sed 's/^# \{0,1\}//'
}

build=(./build.sh --fast)
version=""
while [ $# -gt 0 ]; do
	case "$1" in
		--version) version="${2:-}"; shift ;;
		--test) build=(./build.sh) ;;
		--fast) build=(./build.sh --fast) ;; # the default; kept so older calls still work
		--no-build) build=() ;;
		-h | --help) usage; exit 0 ;;
		*) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
	esac
	shift
done

if [ "$(uname -s)" != "Darwin" ]; then
	echo "The Mac app can only be built on macOS." >&2
	exit 1
fi
if [ -z "$version" ]; then
	version="1.0.$(git rev-list --count HEAD 2>/dev/null || echo 0)"
fi
if ! [[ "$version" =~ ^[1-9][0-9]*(\.[0-9]+){0,2}$ ]]; then
	echo "Invalid version '$version' – macOS wants 1–3 numbers, the first at least 1, e.g. 1.2.0" >&2
	exit 2
fi
if [ -n "$(git status --porcelain 2>/dev/null)" ]; then
	echo "⚠ There are uncommitted changes – they are part of this build."
fi

if [ ${#build[@]} -gt 0 ]; then
	"${build[@]}"
fi
binary=target/release/lumen-desktop
if [ ! -x "$binary" ] || [ ! -f lumen-frontend/dist/index.html ]; then
	echo "Nothing built yet – build first (without --no-build)." >&2
	exit 1
fi

echo "▶ Packaging Lumen $version …"
work=target/macos
rm -rf "$work"
app="$work/Lumen.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" dist
cp "$binary" "$app/Contents/MacOS/lumen-desktop"
cp -R lumen-frontend/dist "$app/Contents/Resources/web"
cp -R fixture-types "$app/Contents/Resources/fixture-types"

iconset="$work/Lumen.iconset"
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
	sips -z $size $size crates/lumen-desktop/icons/icon.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
	sips -z $((size * 2)) $((size * 2)) crates/lumen-desktop/icons/icon.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/Lumen.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleName</key><string>Lumen</string>
	<key>CFBundleDisplayName</key><string>Lumen</string>
	<key>CFBundleIdentifier</key><string>de.vinzens.lumen</string>
	<key>CFBundleExecutable</key><string>lumen-desktop</string>
	<key>CFBundleIconFile</key><string>Lumen</string>
	<key>CFBundlePackageType</key><string>APPL</string>
	<key>CFBundleShortVersionString</key><string>$version</string>
	<key>CFBundleVersion</key><string>$version</string>
	<key>LSMinimumSystemVersion</key><string>11.0</string>
	<key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
	<key>NSHighResolutionCapable</key><true/>
	<key>NSAppSleepDisabled</key><true/>
	<key>NSLocalNetworkUsageDescription</key><string>Lumen sends DMX to Art-Net and sACN devices and finds them in the local network.</string>
</dict>
</plist>
PLIST
codesign --force --deep --sign - "$app"

dmg="dist/Lumen-$version.dmg"
rm -f "$dmg"
stage="$work/dmg"
mkdir -p "$stage"
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
hdiutil create -quiet -volname "Lumen $version" -srcfolder "$stage" -ov -format UDZO "$dmg"
echo "✔ $dmg ($(du -h "$dmg" | cut -f1))"
echo "  Open it and drag Lumen into Applications."
