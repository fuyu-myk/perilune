#!/bin/sh
# Builds Perilune.app in target/release with the app, CLI and session host side by side.
# With PERILUNE_BINARIES set to a folder holding the three, bundles those instead of
# building, as the release workflow does with universal binaries.
set -eu

cd "$(dirname "$0")/.."
binaries=${PERILUNE_BINARIES:-target/release}
if [ -z "${PERILUNE_BINARIES:-}" ]; then
    cargo build --release -p perilune -p perilune-cli -p perilune-host
fi

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
app=target/release/Perilune.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binaries/perilune" "$binaries/peri" "$binaries/perilune-host" "$app/Contents/MacOS/"
cp assets/icons/macos/Perilune.icns LICENSE "$app/Contents/Resources/"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Perilune</string>
    <key>CFBundleDisplayName</key><string>Perilune</string>
    <key>CFBundleIdentifier</key><string>io.github.fuyu-myk.perilune</string>
    <key>CFBundleExecutable</key><string>perilune</string>
    <key>CFBundleIconFile</key><string>Perilune</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>${version}</string>
    <key>CFBundleVersion</key><string>${version}</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSMicrophoneUsageDescription</key><string>A program running in Perilune wants to use the microphone.</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
</dict>
</plist>
PLIST

echo "Built $app"
echo "Link the CLI onto your PATH with: ln -s \"$(pwd)/$app/Contents/MacOS/peri\" /usr/local/bin/peri"
