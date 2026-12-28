#!/bin/sh
set -eu
cd "$(dirname "$0")"
out=${1:-../../../target/quickview-mac-viewer}
mkdir -p "$out"
xcrun swiftc -O Coordinates.swift Video.swift SystemAudio.swift Microphone.swift Transport.swift tests/main.swift -o "$out/coordinates-test"
"$out/coordinates-test"
xcrun swiftc -O main.swift Transport.swift Video.swift Coordinates.swift SystemAudio.swift Microphone.swift -o "$out/quickview-mac"
app="$out/QuickDesk Viewer.app"
mkdir -p "$app/Contents/MacOS"
cp Info.plist "$app/Contents/Info.plist"
cp "$out/quickview-mac" "$app/Contents/MacOS/quickview-mac"
codesign --force --sign "${CODESIGN_IDENTITY:--}" "$app"
codesign --verify --strict "$app"
