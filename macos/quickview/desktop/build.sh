#!/bin/sh
set -eu
cd "$(dirname "$0")"
here=$PWD
repo=$(cd ../../.. && pwd)
out=${1:-"$repo/target/macos-release"}
version=${2:-0.2.5}
build=${3:-1}
identity=${CODESIGN_IDENTITY:-}
keychain=${CODESIGN_KEYCHAIN:-}
if [ -z "$identity" ] || [ "$identity" = "-" ]; then
    if [ "${QUICKDESK_LOCAL_BUILD:-0}" != "1" ]; then
        echo "Set CODESIGN_IDENTITY for a release, or QUICKDESK_LOCAL_BUILD=1 for a local test." >&2
        exit 1
    fi
    candidate_kc="$HOME/Library/Keychains/quickdesk-codesign.keychain-db"
    if [ -z "$identity" ] && [ -f "$candidate_kc" ]; then
        security unlock-keychain -p "" "$candidate_kc" >/dev/null 2>&1 || true
        if security find-identity -v -p codesigning "$candidate_kc" 2>/dev/null | grep -q "QuickDesk Local Signer"; then
            keychain=${keychain:-"$candidate_kc"}
            identity="QuickDesk Local Signer"
        else
            identity=-
        fi
    else
        identity=-
    fi
elif [ -n "$keychain" ]; then
    security unlock-keychain -p "" "$keychain" >/dev/null 2>&1 || true
fi
mkdir -p "$out"
out=$(cd "$out" && pwd)
app="$out/QuickDesk.app"
test ! -e "$app" || { echo "Choose a fresh output directory." >&2; exit 1; }

mkdir -p "$app/Contents/MacOS" "$app/Contents/Helpers" "$app/Contents/Resources"
cp Info.plist "$app/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$build" "$app/Contents/Info.plist"
cp "$repo/src/quickview/start.sh" "$app/Contents/Resources/quickview-start.sh"

if [ "${QUICKDESK_SKIP_QUICKRDP:-0}" != "1" ]; then
    MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --locked --release --manifest-path "$repo/engines/quickrdp/Cargo.toml" \
        --target-dir "${QUICKDESK_MAC_RUST_TARGET:-"$repo/target/macos-quickrdp"}"
    rdp="${QUICKDESK_MAC_RUST_TARGET:-"$repo/target/macos-quickrdp"}/release/quickrdp"
    cp "$rdp" "$app/Contents/Helpers/quickrdp"
fi

MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --locked --release --manifest-path "$repo/crates/relay-core/Cargo.toml" \
    --bin quickdesk-mac-agent \
    --target-dir "${QUICKDESK_MAC_RELAY_TARGET:-"$repo/target/macos-relay"}"
mac_agent="${QUICKDESK_MAC_RELAY_TARGET:-"$repo/target/macos-relay"}/release/quickdesk-mac-agent"
cp "$mac_agent" "$app/Contents/Helpers/quickdesk-mac-agent"

xcrun clang -mmacosx-version-min=14.0 -fobjc-arc -O3 -Wall -DQD_UNIFIED_APP -c ../Host.m -o "$out/Host.o"
xcrun clang -mmacosx-version-min=14.0 -fobjc-arc -O3 -Wall -c ../Microphone.m -o "$out/Microphone.o"
xcrun clang -mmacosx-version-min=14.0 -fobjc-arc -O2 -Wall -framework Cocoa ../CursorFeed.m \
    -o "$app/Contents/Helpers/QuickDeskCursor"
if [ "$identity" = "-" ] || [ "${QUICKDESK_LOCAL_BUILD:-0}" = "1" ]; then
    set -- -D QUICKDESK_LOCAL_BUILD
else
    set --
fi
xcrun swiftc -O -target "$(uname -m)-apple-macosx14.0" "$@" Upgrade.swift -o "$app/Contents/Helpers/QuickDeskUpgrade"
cd ../viewer
xcrun swiftc -O -target "$(uname -m)-apple-macosx14.0" -D QUICKDESK_UNIFIED \
    -import-objc-header "$here/HostBridge.h" \
    main.swift Launcher.swift Transport.swift Video.swift Coordinates.swift SystemAudio.swift Microphone.swift \
    "$out/Host.o" "$out/Microphone.o" -framework Cocoa -framework ApplicationServices \
    -framework ScreenCaptureKit -framework CoreAudio -framework VideoToolbox -o "$app/Contents/MacOS/QuickDesk"

if [ "$identity" = "-" ] || [ "${QUICKDESK_LOCAL_BUILD:-0}" = "1" ]; then
    set -- --timestamp=none
else
    set -- --timestamp --options runtime
fi
if [ -n "$keychain" ]; then
    set -- "$@" --keychain "$keychain"
fi
if [ -x "$app/Contents/Helpers/quickrdp" ]; then
    codesign --force --sign "$identity" "$@" "$app/Contents/Helpers/quickrdp"
fi
codesign --force --sign "$identity" "$@" "$app/Contents/Helpers/quickdesk-mac-agent"
codesign --force --sign "$identity" "$@" "$app/Contents/Helpers/QuickDeskCursor"
codesign --force --sign "$identity" "$@" "$app/Contents/Helpers/QuickDeskUpgrade"
codesign --force --sign "$identity" "$@" --entitlements "$here/Entitlements.plist" "$app"
codesign --verify --deep --strict "$app"
codesign -d -r - "$app" 2>&1
ditto -c -k --keepParent "$app" "$out/quickdesk-macos-$(uname -m).zip"
printf 'Built %s\n' "$app"
