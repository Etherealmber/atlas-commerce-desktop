#!/bin/bash
# Build Atlas Commerce Desktop.app from a GUI binary, on a macOS machine.
#
#   packaging/macos/bundle.sh <binary> <output.app> <version>
#
# Set CODESIGN_IDENTITY to sign with a Developer ID; the default is an ad-hoc
# signature, which arm64 requires before the app will launch at all.
#
# The .icns is generated here from the committed 1024px PNG, because iconutil
# only exists on macOS. The Info.plist template lives next to this script.
set -euo pipefail

binary="$1"
app="$2"
version="$3"
here="$(cd "$(dirname "$0")" && pwd)"

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

executable=atlas-commerce-desktop
identifier=com.etherealmber.AtlasCommerceDesktop
cp "$binary" "$app/Contents/MacOS/$executable"
chmod 755 "$app/Contents/MacOS/$executable"
# The default macOS entry point is the Wry WebView shell. Its local bundle is
# resolved beside the executable (Contents/MacOS/web-dist) before signing.
web_dist="${ATLAS_WEB_DIST_SOURCE:-$here/../../crates/webview-host/web-dist}"
if [ ! -f "$web_dist/index.html" ]; then
    echo "missing pinned web-dist index.html at $web_dist" >&2
    exit 1
fi
mkdir -p "$app/Contents/MacOS/web-dist"
cp -R "$web_dist/." "$app/Contents/MacOS/web-dist/"
# The build number has to be numbers: a release candidate's -rc1 comes off.
build="${version%%-*}"
sed -e "s/__VERSION__/$version/g" -e "s/__BUILD__/$build/g" \
    -e "s/__EXECUTABLE__/$executable/g" -e "s/__IDENTIFIER__/$identifier/g" "$here/Info.plist" \
    > "$app/Contents/Info.plist"
# Starting in the tray at login: a login item cannot pass --start-hidden, so
# SMAppService registers this agent from the bundle instead.
mkdir -p "$app/Contents/Library/LaunchAgents"
cp "$here/autostart.plist" \
    "$app/Contents/Library/LaunchAgents/$identifier.autostart.plist"

iconset="$(mktemp -d)/atlas-commerce-desktop.iconset"
mkdir -p "$iconset"
# iconutil reads only these base sizes, each with an optional @2x.
for size in 16 32 128 256 512; do
    sips -z $size $size "$here/icon-1024.png" --out "$iconset/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z $double $double "$here/icon-1024.png" --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/atlas-commerce-desktop.icns"

# arm64 refuses to launch an unsigned bundle, so sign one way or another.
if [ -n "${CODESIGN_IDENTITY:-}" ]; then
    codesign --force --timestamp --options runtime \
        --sign "$CODESIGN_IDENTITY" "$app"
else
    codesign --force --sign - "$app"
fi
codesign --verify --strict "$app"

echo "$app"
