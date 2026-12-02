#!/bin/sh
# Takes the README's screenshots: a debug Perilune in a throwaway sandbox whose HOME is a
# demo folder with a sample project, so nothing of this machine's user, paths or sessions
# shows. Each tab's session runs its commands once the app has sized it, then the app is
# driven through its sidebar, block folding, hints and palette.
#
# Usage: scripts/screenshots-macos.sh [output folder, default target/screenshots]
# The terminal running it needs Screen Recording permission. The README uses the hero,
# hero-files, blocks-folded, hints and images shots, scaled with
# `sips --resampleWidth 1440` into assets/screenshots.
set -eu

cd "$(dirname "$0")/.."
repo=$PWD
out=${1:-target/screenshots}
cargo build -q -p perilune -p perilune-cli -p perilune-host
bin=$PWD/target/debug
peri=$bin/peri
real_rustup=${RUSTUP_HOME:-$HOME/.rustup}
real_cargo=${CARGO_HOME:-$HOME/.cargo}

# Resolved, as /tmp is a link, so the prompt sees the project inside HOME and shows ~.
root=$(cd "$(mktemp -d /tmp/perilune-demo.XXXXXX)" && pwd -P)
home=$root/home
mkdir -p "$root/data" "$root/cache" "$home/.config/perilune" "$out"
chmod 700 "$root" "$root/data" "$root/cache"
rm -f "$out"/[0-9][0-9]-*.png
export HOME="$home" USER=ada LOGNAME=ada \
    PERILUNE_CONFIG="$home/.config/perilune/config.toml" PERILUNE_DATA_DIR="$root/data" \
    PERILUNE_CACHE_DIR="$root/cache" PERILUNE_RUNTIME_DIR="$root/run" \
    PERILUNE_DRIVE="$root/drive" PATH="$bin:/usr/bin:/bin:/usr/sbin:/sbin"
unset ZDOTDIR

app=
cleanup() {
    set +e
    [ -n "$app" ] && kill "$app" 2>/dev/null
    for id in $("$peri" list --ids 2>/dev/null); do
        "$peri" kill "$id" >/dev/null 2>&1 || echo "demo: could not end session $id" >&2
    done
    [ -f "$root/app.log" ] && cp "$root/app.log" "$out/app.log"
    rm -rf "$root"
}
trap cleanup EXIT
trap 'exit 1' INT TERM
mkfifo "$root/drive"

# --- The demo project: a small Rust crate with a short history.
project=$home/aurora
mkdir -p "$project/src"
cat > "$project/Cargo.toml" <<'EOF'
[package]
name = "aurora"
version = "0.3.0"
edition = "2021"
description = "Sunrise, sunset and daylight for anywhere on Earth"
license = "MIT"
EOF
cat > "$project/src/lib.rs" <<'EOF'
//! Sunrise, sunset and daylight for anywhere on Earth.

/// A place on Earth, in degrees north and east.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub latitude: f64,
    pub longitude: f64,
}

/// The day of the year a date falls on, from 1 to 366.
pub fn day_of_year(month: u32, day: u32, leap: bool) -> u32 {
    const STARTS: [u32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    let shift = u32::from(leap && month > 2);
    STARTS[(month - 1) as usize] + day + shift
}

/// The sun's declination on a day of the year, in degrees.
pub fn declination(day: u32) -> f64 {
    -23.44 * ((360.0 / 365.0) * (f64::from(day) + 10.0)).to_radians().cos()
}

/// Hours of daylight at `place` on a day of the year; 0 in polar night, 24 in polar day.
pub fn daylight_hours(place: Place, day: u32) -> f64 {
    let latitude = place.latitude.to_radians();
    let tilt = declination(day).to_radians();
    let cos_hour = -latitude.tan() * tilt.tan();
    match cos_hour {
        c if c >= 1.0 => 0.0,
        c if c <= -1.0 => 24.0,
        c => 2.0 * c.acos().to_degrees() / 15.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OSLO: Place = Place { latitude: 59.91, longitude: 10.75 };
    const QUITO: Place = Place { latitude: -0.18, longitude: -78.47 };

    #[test]
    fn days_count_from_the_first_of_january() {
        assert_eq!(day_of_year(1, 1, false), 1);
        assert_eq!(day_of_year(3, 1, true), 61);
    }

    #[test]
    fn the_sun_is_furthest_north_in_june() {
        assert!(declination(172) > 23.0);
    }

    #[test]
    fn the_equator_has_twelve_hours_all_year() {
        assert!((daylight_hours(QUITO, 80) - 12.0).abs() < 0.2);
    }

    #[test]
    fn oslo_has_long_summer_days() {
        assert!(daylight_hours(OSLO, 172) > 18.0);
    }

    #[test]
    fn the_pole_has_polar_night_in_december() {
        let pole = Place { latitude: 89.0, longitude: 0.0 };
        assert_eq!(daylight_hours(pole, 355), 0.0);
    }
}
EOF
cat > "$project/src/main.rs" <<'EOF'
use aurora::{daylight_hours, day_of_year, Place};

fn main() {
    let tromso = Place { latitude: 69.65, longitude: 18.96 };
    let day = day_of_year(6, 21, false);
    println!("Tromsø, 21 June: {:.1} hours of daylight", daylight_hours(tromso, day));
}
EOF
cat > "$project/README.md" <<'EOF'
# aurora

Sunrise, sunset and daylight for anywhere on Earth, from the sunrise equation:
https://en.wikipedia.org/wiki/Sunrise_equation

Polar day and night follow NOAA's notes: https://gml.noaa.gov/grad/solcalc/
EOF
printf 'target\n' > "$project/.gitignore"
cp "$repo/assets/icons/png/perilune-256.png" "$project/moon.png"

commit() {
    GIT_AUTHOR_DATE="$1" GIT_COMMITTER_DATE="$1" git -C "$project" commit -q -m "$2"
}
git -C "$project" init -q -b main
git -C "$project" config user.name "Ada Demo"
git -C "$project" config user.email "ada@example.com"
RUSTUP_HOME=$real_rustup CARGO_HOME=$real_cargo PATH="$real_cargo/bin:$PATH" \
    cargo generate-lockfile --offline --manifest-path "$project/Cargo.toml" 2>/dev/null
git -C "$project" add Cargo.toml Cargo.lock .gitignore src/lib.rs
commit "2026-11-02T10:00:00" "Start aurora: the day of the year"
commit_file() { git -C "$project" add "$1"; commit "$2" "$3"; }
printf '\n' >> "$project/src/lib.rs"; commit_file src/lib.rs "2026-11-05T14:20:00" "Add the sun's declination"
git -C "$project" checkout -q -b polar
printf '\n' >> "$project/src/lib.rs"; commit_file src/lib.rs "2026-11-09T09:10:00" "Handle polar day and polar night"
printf '\n' >> "$project/src/lib.rs"; commit_file src/lib.rs "2026-11-10T16:45:00" "Test the pole in December"
git -C "$project" checkout -q main
commit_file README.md "2026-11-11T11:30:00" "README with the equation's source"
GIT_AUTHOR_DATE="2026-11-12T10:00:00" GIT_COMMITTER_DATE="2026-11-12T10:00:00" \
    git -C "$project" merge -q --no-ff polar -m "Merge polar day and night"
commit_file src/main.rs "2026-11-20T18:05:00" "Print daylight for Tromsø"
commit_file moon.png "2026-11-28T08:15:00" "Add the project's moon"
git -C "$project" tag v0.3.0
# A change in progress, for git status.
printf '\n// TODO: sunrise and sunset times, not just daylight.\n' >> "$project/src/main.rs"
printf 'Ideas for 0.4\n' > "$project/NOTES.md"

RUSTUP_HOME=$real_rustup CARGO_HOME=$real_cargo PATH="$real_cargo/bin:$PATH" \
    cargo test -q --manifest-path "$project/Cargo.toml" --no-run 2>/dev/null
RUSTUP_HOME=$real_rustup CARGO_HOME=$real_cargo PATH="$real_cargo/bin:$PATH" \
    cargo build -q --manifest-path "$project/Cargo.toml" 2>/dev/null

# --- The shell: waits until the screenshots start, then types its scene's commands.
cat > "$home/.zshrc" <<EOF
export RUSTUP_HOME='$real_rustup' CARGO_HOME='$real_cargo'
export PATH="\$CARGO_HOME/bin:\$PATH"
export EDITOR=vim
# No prompt until the app has sized the pane, so the first one is drawn at its width.
[[ -n \$DEMO_SCENE ]] && while [[ ! -e ~/.go ]]; do sleep 0.2; done
imgcat() {
    printf '\033]1337;File=inline=1;width=%s:%s\a\n' "\${2:-16}" "\$(base64 < "\$1" | tr -d '\n')"
}
typeset -a _demo_queue
case \$DEMO_SCENE in
    editor) _demo_queue=('vim -n -c "syntax on" -c "set number nowrap" src/lib.rs') ;;
    log) _demo_queue=('peri log') ;;
    tests) _demo_queue=('cargo test --quiet --lib' 'git status --short --branch') ;;
    blocks) _demo_queue=('git status --short --branch' 'cargo test' 'cat Cargo.toml' 'ls src') ;;
    hints) _demo_queue=('git log --oneline --decorate -8' 'grep -n https README.md') ;;
    images) _demo_queue=('imgcat moon.png 20' 'cargo run --quiet') ;;
esac
_demo_next() {
    (( \${#_demo_queue} )) || return
    BUFFER=\${_demo_queue[1]}
    shift _demo_queue
    zle .accept-line
}
autoload -Uz add-zle-hook-widget
add-zle-hook-widget line-init _demo_next
EOF
cat > "$home/.config/perilune/config.toml" <<EOF
[session]
shell = "/bin/zsh"

[theme]
mode = "dark"
dark = "perilune-dark"
EOF

# The history database is made now, as six shells making it at once can clash.
"$peri" history list >/dev/null

# --- Sessions, started before the app and attached by its saved window.
start() {
    before=$("$peri" list --ids | sort)
    DEMO_SCENE=$1 "$peri" new --detached --cwd "$project" >/dev/null
    after=$("$peri" list --ids | sort)
    comm -13 "$(printf '%s\n' "$before" > "$root/a"; echo "$root/a")" \
        "$(printf '%s\n' "$after" > "$root/b"; echo "$root/b")"
}
editor=$(start editor)
log=$(start log)
tests=$(start tests)
blocks=$(start blocks)
hints=$(start hints)
images=$(start images)
pane() { printf '{"kind":"pane","session":"%s","cwd":"%s"}' "$1" "$project"; }
cat > "$root/data/layout.json" <<EOF
{"version":1,"windows":[{"tabs":[
{"kind":"split","vertical":true,"ratio":0.55,"first":$(pane "$editor"),
 "second":{"kind":"split","vertical":false,"ratio":0.55,"first":$(pane "$log"),"second":$(pane "$tests")}},
$(pane "$blocks"),
$(pane "$hints"),
$(pane "$images")
],"active":0,
"tab_names":{"0":"code","1":"blocks","2":"hints","3":"images"},
"groups":[{"name":"aurora","color":"blue","tabs":[0,1,2,3]}]}]}
EOF

cat > "$root/window-id.swift" <<'SWIFT'
import CoreGraphics
let pid = Int32(CommandLine.arguments[1]) ?? 0
let title = CommandLine.arguments[2]
let windows = CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]] ?? []
for window in windows where (window[kCGWindowOwnerPID as String] as? Int32) == pid {
    let name = window[kCGWindowName as String] as? String ?? ""
    if (window[kCGWindowLayer as String] as? Int) == 0 && name.contains(title) {
        print(window[kCGWindowNumber as String] as? Int ?? 0)
        break
    }
}
SWIFT
swiftc -O -o "$root/window-id" "$root/window-id.swift"

fail() {
    echo "demo: FAILED: $1" >&2
    exit 1
}
alive() {
    kill -0 "$app" 2>/dev/null || fail "the app quit after: $1"
    if grep -q "panicked" "$root/app.log"; then
        fail "the app panicked after: $1"
    fi
}
step() {
    printf '%s\n' "$1" > "$root/drive" &
    writer=$!
    waited=0
    while kill -0 "$writer" 2>/dev/null; do
        waited=$((waited + 1))
        [ "$waited" -le 50 ] || { kill "$writer"; fail "the app stopped taking steps at: $1"; }
        sleep 0.1
    done
    sleep "${2:-1}"
    alive "$1"
}
shots=0
shot() {
    id=$("$root/window-id" "$app" "${2:-Perilune}")
    [ -n "$id" ] || fail "no window to capture for $1"
    shots=$((shots + 1))
    screencapture -x -o -l "$id" "$out/$(printf '%02d' "$shots")-$1.png"
}

"$bin/perilune" > "$root/app.log" 2>&1 &
app=$!
waited=0
until [ -n "$("$root/window-id" "$app" Perilune)" ]; do
    waited=$((waited + 1))
    [ "$waited" -le 60 ] || fail "no window appeared"
    sleep 0.25
done
sleep 3
alive "launch"
touch "$home/.go"
sleep 8
alive "the scenes ran"

shot hero
step files-sidebar 2
shot hero-files
step files-sidebar

step next-tab 1.5
shot blocks
step select-previous-block 0.5
step select-previous-block 0.5
step select-previous-block 0.5
step fold-block 1.5
shot blocks-folded

step next-tab 1.5
step hints 1.5
shot hints
step hints 1

step next-tab 2
shot images
step palette 1.5
shot palette

kill "$app"
wait "$app" 2>/dev/null || true
app=
echo "demo: $shots screenshots in $out"
