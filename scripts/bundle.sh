#!/bin/bash
# Builds dist/my-capture.app. macOS ties the screen recording and accessibility
# permissions to the signature, so a stable identity keeps them across builds:
# a Developer ID, else the self-signed "my-capture Dev". Without either the app
# is signed ad hoc and the permissions have to be given again after every build.
set -euo pipefail
cd "$(dirname "$0")/.."

cargo build --release

app=dist/my-capture.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp Resources/Info.plist "$app/Contents/Info.plist"
cp Resources/AppIcon.icns "$app/Contents/Resources/AppIcon.icns"
cp target/release/my-capture "$app/Contents/MacOS/my-capture"

identity=$(security find-identity -v -p codesigning |
    sed -n 's/.*"\(Developer ID Application:[^"]*\)".*/\1/p' | head -1)
# Without -v: codesign takes a self-signed identity that is not trusted, too.
if [ -z "$identity" ] && security find-identity -p codesigning | grep -q '"my-capture Dev"'; then
    identity="my-capture Dev"
fi
if [ -z "$identity" ]; then
    echo "warning: no \"my-capture Dev\" identity; signed ad hoc, permissions are asked again after every build" >&2
    identity=-
fi
codesign --force --sign "$identity" "$app"
echo "$app"
