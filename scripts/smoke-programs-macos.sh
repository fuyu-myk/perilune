#!/bin/sh
# Runs real programs in a debug Perilune in a throwaway sandbox, as scripts/smoke-macos.sh
# does for the app itself: vim scrolling a split window inside a scroll region, the app's
# answers to terminal queries, the mode 47 alternate screen, and reverse video with a
# flash. Each tab's session runs one prepared script, then becomes a shell; a screenshot
# is taken while each runs, to compare with what the step says it should show.
#
# Usage: scripts/smoke-programs-macos.sh [output folder, default target/smoke-programs]
# The terminal running it needs Screen Recording permission for the screenshots.
set -eu

cd "$(dirname "$0")/.."
out=${1:-target/smoke-programs}
cargo build -q -p perilune -p perilune-cli -p perilune-host
peri=$PWD/target/debug/peri

root=$(mktemp -d /tmp/perilune-progs.XXXXXX)
mkdir -p "$root/data" "$root/cache" "$root/work" "$root/bin" "$root/run-scripts" "$out"
chmod 700 "$root" "$root/data" "$root/cache"
rm -f "$out"/[0-9][0-9]-*.png
export PERILUNE_CONFIG="$root/config.toml" PERILUNE_DATA_DIR="$root/data" \
    PERILUNE_CACHE_DIR="$root/cache" PERILUNE_RUNTIME_DIR="$root/run" \
    PERILUNE_DRIVE="$root/drive"

app=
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

# The shell each session starts: it first runs the script queued next, if any.
cat > "$root/bin/zsh" <<SH
#!/bin/sh
next=\$(ls "$root/run-scripts" 2>/dev/null | head -n 1)
if [ -n "\$next" ]; then
    script="$root/run-scripts/\$next"
    mv "\$script" "$root/running.sh"
    /bin/sh "$root/running.sh"
fi
exec /bin/zsh -f "\$@"
SH
chmod +x "$root/bin/zsh"
printf '[session]\nshell = "%s"\n' "$root/bin/zsh" > "$root/config.toml"
printf '{"version":1,"windows":[{"tabs":[{"kind":"pane","session":null,"cwd":"%s"}],"active":0}]}' \
    "$root/work" > "$root/data/layout.json"

seq 1 300 | sed 's/^/numbered line /' > "$root/work/lines.txt"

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

step() {
    printf '%s\n' "$1" > "$root/drive" &
    writer=$!
    waited=0
    while kill -0 "$writer" 2>/dev/null; do
        waited=$((waited + 1))
        [ "$waited" -le 50 ] || { kill "$writer"; fail "the app stopped taking steps at: $1"; }
        sleep 0.1
    done
    sleep "${2:-1.5}"
    alive "$1"
}

shots=0
shot() {
    id=$("$root/window-id" "$app" "${2:-Perilune}")
    [ -n "$id" ] || fail "no window to capture for $1"
    shots=$((shots + 1))
    screencapture -x -o -l "$id" "$out/$(printf '%02d' "$shots")-$1.png"
}

# Queues a script for the next tab's session.
queue() {
    cat > "$root/run-scripts/$1.sh"
}

target/debug/perilune > "$root/app.log" 2>&1 &
app=$!
waited=0
until [ -n "$("$root/window-id" "$app" Perilune)" ]; do
    waited=$((waited + 1))
    [ "$waited" -le 60 ] || fail "no window appeared"
    sleep 0.25
done
sleep 3
alive "launch"

# 1. vim, split, scrolling the top window inside a region with Ctrl-E and Ctrl-Y.
cat > "$root/work/scroll.vim" <<'VIM'
set number laststatus=2
split
redraw
sleep 4
exe "normal 30\<C-E>"
redraw
sleep 4
exe "normal 12\<C-Y>"
redraw
sleep 4
qa!
VIM
queue 1-vim <<SH
vim -u NONE -N -i NONE -S "$root/work/scroll.vim" "$root/work/lines.txt"
SH
step new-tab 2.5
shot vim-split-top
sleep 4
shot vim-after-30-ctrl-e
sleep 4
shot vim-after-12-ctrl-y
sleep 4
alive "vim quit"
shot vim-gone

# 2. What the app answers when asked.
queue 2-queries <<'SH'
ask() {
    old=$(stty -g)
    stty -echo -icanon min 0 time 10
    printf '%b' "$2"
    reply=$(dd bs=128 count=1 2>/dev/null | cat -v)
    stty "$old"
    printf '%s: %s\n' "$1" "$reply"
}
printf '\033[1;4;31m'
ask "DECRQSS m (after bold, underline, red)" '\033P$qm\033\\'
printf '\033[0m'
ask "XTVERSION" '\033[>q'
printf '\033[5;20r\033[7;3H'
ask "DECRQSS r (region 5-20)" '\033P$qr\033\\'
ask "DECXCPR (row 7, col 3)" '\033[?6n'
printf '\033[r\033[12;1H'
ask "DECRQSS x (unknown)" '\033P$qx\033\\'
sleep 6
SH
step new-tab 4
shot query-answers

# 3. The alternate screen 47, then reverse video held, then a real flash.
queue 3-screens <<'SH'
printf 'on the primary screen\n'
printf '\033[?47h\033[Hon the 47 alternate screen\n'
sleep 3
printf '\033[?47l'
printf 'back on the primary screen\n'
printf '\033[?5hreverse video is on\n'
sleep 3
printf '\033[?5l'
tput flash
printf 'after tput flash\n'
sleep 3
SH
step new-tab 1.5
shot mode-47
sleep 3
shot reverse-video
sleep 3
shot after-flash

kill "$app"
wait "$app" 2>/dev/null || true
app=
echo "smoke: passed, $shots screenshots in $out"
