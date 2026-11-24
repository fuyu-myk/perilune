#!/bin/sh
# Signs Perilune.app for distribution, inside out: the session host, then peri with the
# entitlement its plugins need, then the bundle and the app in it, each with the hardened
# runtime and a secure timestamp. An identity of "-" signs ad hoc, without a timestamp, to
# try it locally.
#
#   scripts/sign-macos.sh "Developer ID Application: Name (TEAMID)" [target/release/Perilune.app]
set -eu

cd "$(dirname "$0")/.."
identity=$1
app=${2:-target/release/Perilune.app}
bundle_id=io.github.fuyu-myk.perilune

stamp=--timestamp
if [ "$identity" = - ]; then
    stamp=--timestamp=none
fi

sign() {
    codesign --force --options runtime "$stamp" --sign "$identity" "$@"
}

sign --identifier "$bundle_id.host" "$app/Contents/MacOS/perilune-host"
sign --identifier "$bundle_id.peri" --entitlements assets/macos/peri.entitlements \
    "$app/Contents/MacOS/peri"
sign "$app"

codesign --verify --strict --deep --verbose=2 "$app"
