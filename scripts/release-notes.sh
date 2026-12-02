#!/bin/sh
# Prints a version's section of CHANGELOG.md, without its heading, as that release's notes.
# Fails when the version has no section or the section is empty.
#
#   scripts/release-notes.sh 0.1.7 > notes.md
set -eu

cd "$(dirname "$0")/.."
if [ $# -ne 1 ]; then
    echo "usage: $0 <version>" >&2
    exit 2
fi
version=$1

notes=$(awk -v heading="## $version" '
    found && /^## / { exit }
    found { print; next }
    $0 == heading || index($0, heading " ") == 1 { found = 1 }
' CHANGELOG.md | sed '/./,$!d')

if [ -z "$notes" ]; then
    echo "$0: CHANGELOG.md has no notes under \"## $version\"" >&2
    exit 1
fi
printf '%s\n' "$notes"
