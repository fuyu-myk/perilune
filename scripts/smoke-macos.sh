#!/bin/sh
# Runs a debug Perilune in a throwaway sandbox and drives it through splits, tabs, both
# sidebars, a full-screen program and the settings window. Checks that the app stays
# up, that sessions start and end with their panes and outlive the app, and saves a
# screenshot after each step.
#
# Usage: scripts/smoke-macos.sh [output folder, default target/smoke]
# The terminal running it needs Screen Recording permission for the screenshots.
set -eu

cd "$(dirname "$0")/.."
out=${1:-target/smoke}
cargo build -q -p perilune -p perilune-cli -p perilune-host
peri=$PWD/target/debug/peri

# Short, since session sockets live under it.
root=$(mktemp -d /tmp/perilune-smoke.XXXXXX)
mkdir -p "$root/data" "$root/cache" "$root/work" "$root/bin" "$out"
chmod 700 "$root" "$root/data" "$root/cache"
rm -f "$out"/[0-9][0-9]-*.png
# Every peri call below, cleanup's included, sees only the sandbox's sessions.
export PERILUNE_CONFIG="$root/config.toml" PERILUNE_DATA_DIR="$root/data" \
    PERILUNE_CACHE_DIR="$root/cache" PERILUNE_RUNTIME_DIR="$root/run" \
    PERILUNE_DRIVE="$root/drive"

app=
# Runs to the end whatever already failed, so no session outlives the script.
cleanup() {
    set +e
    [ -n "$app" ] && kill "$app" 2>/dev/null
    for id in $("$peri" list --ids 2>/dev/null); do
        "$peri" kill "$id" >/dev/null 2>&1 || echo "smoke: could not end session $id" >&2
    done
    [ -f "$root/app.log" ] && cp "$root/app.log" "$out/app.log"
    rm -rf "$root"
}
trap cleanup EXIT
trap 'exit 1' INT TERM
mkfifo "$root/drive"

# Named zsh so sessions load Perilune's zsh plugin. When asked, it first shows a
# full-screen program for a few seconds, as vim or htop would.
cat > "$root/bin/zsh" <<SH
#!/bin/sh
if [ -e "$root/full-screen-next" ]; then
    rm -f "$root/full-screen-next"
    printf '\033[?1049h\033[2J\033[Ha full-screen program'
    sleep 4
    printf '\033[?1049l'
fi
exec /bin/zsh "\$@"
SH
chmod +x "$root/bin/zsh"
printf '[session]\nshell = "%s"\n' "$root/bin/zsh" > "$root/config.toml"
printf '{"version":1,"windows":[{"tabs":[{"kind":"pane","session":null,"cwd":"%s"}],"active":0}]}' \
    "$root/work" > "$root/data/layout.json"

# Prints the id of the app's on-screen window whose title contains the given text.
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
    echo "smoke: FAILED: $1" >&2
    exit 1
}

alive() {
    kill -0 "$app" 2>/dev/null || fail "the app quit after: $1"
    if grep -q "panicked" "$root/app.log"; then
        fail "the app panicked after: $1"
    fi
}

# Runs one step, gives it time to land, then checks the app is still up.
step() {
    printf '%s\n' "$1" > "$root/drive" &
    writer=$!
    waited=0
    while kill -0 "$writer" 2>/dev/null; do
        waited=$((waited + 1))
        if [ "$waited" -gt 50 ]; then
            kill "$writer"
            fail "the app stopped taking steps at: $1"
        fi
        sleep 0.1
    done
    sleep "${2:-1.5}"
    alive "$1"
}

sessions() {
    count=$("$peri" list --ids | wc -l | tr -d ' ')
    [ "$count" = "$1" ] || fail "expected $1 sessions $2, found $count"
}

shots=0
shot() {
    id=$("$root/window-id" "$app" "${2:-Perilune}")
    [ -n "$id" ] || fail "no window to capture for $1"
    shots=$((shots + 1))
    screencapture -x -o -l "$id" "$out/$(printf '%02d' "$shots")-$1.png"
}

target/debug/perilune > "$root/app.log" 2>&1 &
app=$!
waited=0
until [ -n "$("$root/window-id" "$app" Perilune)" ]; do
    waited=$((waited + 1))
    [ "$waited" -le 60 ] || fail "no window appeared"
    sleep 0.25
done
# Long enough for the first shell to draw its prompt.
sleep 4
alive "launch"
sessions 1 "at launch"
shot launch

step split-right
sessions 2 "after splitting right"
shot split-right
step split-down
sessions 3 "after splitting down"
shot split-down

step files-sidebar
shot files-sidebar
step agents-sidebar
shot agents-sidebar

touch "$root/full-screen-next"
step new-tab
sessions 4 "after a new tab"
shot full-screen-hides-sidebars
sleep 4
alive "the full-screen program quit"
shot sidebars-return

step previous-tab
step end-session 2
sessions 3 "after ending a session"
shot session-ended

step settings
step "page prompt"
shot settings-prompt Settings
step "scroll 1"
shot settings-prompt-end Settings
step "page appearance"
shot settings-appearance Settings

kill "$app"
wait "$app" 2>/dev/null || true
app=
sleep 1
sessions 3 "after the app quit"
echo "smoke: passed, $shots screenshots in $out"
