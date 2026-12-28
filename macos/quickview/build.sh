#!/bin/sh
# macOS 14+，构建不覆盖用户已授权的应用。
set -eu
cd "$(dirname "$0")"
out=${1:-../../target/quickview-mac}
app="$out/QuickDesk Host.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers"
cp Info.plist "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"
xcrun clang -O2 -Wall tests/lifetime.c -o "$out/lifetime-test"
"$out/lifetime-test"
xcrun clang -O2 -Wall -fobjc-arc -framework Foundation -framework CoreAudio -framework CoreMedia tests/system-audio.m -o "$out/system-audio-test"
"$out/system-audio-test"
xcrun clang -O2 -Wall -fobjc-arc -framework Foundation tests/microphone-frame.m -o "$out/microphone-frame-test"
"$out/microphone-frame-test"
xcrun clang -mmacosx-version-min=14.0 -fobjc-arc -O2 -Wall -framework Cocoa CursorFeed.m -o "$app/Contents/Helpers/QuickDeskCursor"
xcrun clang -mmacosx-version-min=14.0 -fobjc-arc -O3 -Wall -framework Cocoa -framework CoreAudio -framework CoreGraphics -framework ApplicationServices -framework CoreMedia -framework CoreVideo -framework VideoToolbox -framework ScreenCaptureKit Host.m Microphone.m -o "$app/Contents/MacOS/QuickDeskHost"
codesign --force --sign "${CODESIGN_IDENTITY:--}" "$app/Contents/Helpers/QuickDeskCursor"
codesign --force --sign "${CODESIGN_IDENTITY:--}" "$app"
codesign --verify --deep --strict "$app"
printf 'Built %s\n' "$app"
