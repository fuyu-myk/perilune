#!/bin/sh
# Prints the Homebrew cask for a release, given its version and the SHA-256 of its macOS
# zip. The release workflow writes it to Casks/perilune.rb in fuyu-myk/homebrew-tap.
#
#   scripts/homebrew-cask.sh 0.1.7 <sha256> > perilune.rb
set -eu

if [ $# -ne 2 ]; then
    echo "usage: $0 <version> <sha256 of the macOS zip>" >&2
    exit 2
fi
version=$1
sha256=$2
if ! printf '%s' "$version" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+'; then
    echo "$0: $version is not a version such as 0.1.7" >&2
    exit 2
fi
if ! printf '%s' "$sha256" | grep -Eqx '[0-9a-f]{64}'; then
    echo "$0: $sha256 is not a SHA-256 in lowercase hex" >&2
    exit 2
fi

cat <<EOF
cask "perilune" do
  version "$version"
  sha256 "$sha256"

  url "https://github.com/fuyu-myk/perilune/releases/download/v#{version}/Perilune-#{version}-macos-universal.zip"
  name "Perilune"
  desc "Terminal whose sessions outlive its windows"
  homepage "https://github.com/fuyu-myk/perilune"

  livecheck do
    url :url
    strategy :github_latest
  end

  depends_on macos: ">= :ventura"

  app "Perilune.app"
  binary "#{appdir}/Perilune.app/Contents/MacOS/peri"

  zap trash: [
    "~/.config/perilune",
    "~/Library/Application Support/Perilune",
    "~/Library/Caches/Perilune",
  ]
end
EOF
