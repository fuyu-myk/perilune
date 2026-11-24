#!/bin/sh
# Has Apple notarize a signed Perilune.app, then staples the ticket to it so it opens
# offline too. Apple is reached with an App Store Connect API key, from APPLE_API_KEY_PATH,
# APPLE_API_KEY_ID and APPLE_API_ISSUER, or with credentials saved by
# `xcrun notarytool store-credentials`, named by NOTARY_PROFILE.
#
#   scripts/notarize-macos.sh [target/release/Perilune.app]
set -eu

cd "$(dirname "$0")/.."
app=${1:-target/release/Perilune.app}

if [ -n "${NOTARY_PROFILE:-}" ]; then
    set -- --keychain-profile "$NOTARY_PROFILE"
else
    set -- --key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY_ID" --issuer "$APPLE_API_ISSUER"
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
ditto -c -k --norsrc --keepParent "$app" "$work/notarize.zip"

if ! xcrun notarytool submit "$work/notarize.zip" "$@" --wait --timeout 30m \
    --output-format json > "$work/result.json"; then
    cat "$work/result.json"
    exit 1
fi
cat "$work/result.json"
status=$(plutil -extract status raw "$work/result.json")
if [ "$status" != Accepted ]; then
    id=$(plutil -extract id raw "$work/result.json")
    xcrun notarytool log "$id" "$@"
    echo "Apple did not accept the app: $status" >&2
    exit 1
fi

xcrun stapler staple "$app"
xcrun stapler validate "$app"
spctl --assess --type execute --verbose=2 "$app"
