#!/bin/sh
# Runs real programs in a debug Perilune in a throwaway sandbox, as scripts/smoke-macos.sh
# does for the app itself: vim scrolling a split window inside a scroll region, the app's
# answers to terminal queries, the mode 47 alternate screen, reverse video with a flash,
# and, when installed, tmux and Neovim, driven through their own sockets; Neovim must follow
# the theme from light to dark while it runs, and back to light when the app reopens on it,
# and its paste must not wait on a clipboard read the config refuses; side by side, it
# scrolls one window between left and right margins. Then come overlined text, emoji
# written without and with mode 2027, the prompt a clipboard read raises, and margins and a
# saved cursor in split panes the app reopens on. Each pane's session runs one prepared
# script, then becomes a shell; a screenshot is taken while each runs, to compare with what
# the step says it should show. What tmux and Neovim learned of the terminal is written
# beside the screenshots.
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
rm -f "$out"/[0-9][0-9]-*.png "$out/tmux-terminal.txt" "$out/nvim-terminal.txt"
export PERILUNE_CONFIG="$root/config.toml" PERILUNE_DATA_DIR="$root/data" \
    PERILUNE_CACHE_DIR="$root/cache" PERILUNE_RUNTIME_DIR="$root/run" \
    PERILUNE_DRIVE="$root/drive"

app=
cleanup() {
    set +e
    [ -S "$root/tmux.sock" ] && tmux -S "$root/tmux.sock" kill-server 2>/dev/null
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
# Light, so the step that turns it dark sees Neovim follow. $2 is what programs reading the
# clipboard get, asked by default.
config() {
    printf '[session]\nshell = "%s"\n[theme]\nmode = "%s"\n[clipboard]\nosc52_read = "%s"\n' \
        "$root/bin/zsh" "$1" "${2:-ask}" > "$root/config.toml"
}
config light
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
    file="$out/$(printf '%02d' "$shots")-$1.png"
    screencapture -x -o -l "$id" "$file"
    # Stage Manager keeps a window that did not come forward small in its strip.
    width=$(sips -g pixelWidth "$file" | awk '/pixelWidth/ { print $2 }')
    [ "$width" -ge 400 ] ||
        echo "smoke: $1 shows the window in Stage Manager's strip; bring it forward" >&2
}

# Queues a script for the next tab's session.
queue() {
    cat > "$root/run-scripts/$1.sh"
}

tm() { tmux -S "$root/tmux.sock" "$@"; }
nv() { nvim --server "$root/nvim.sock" "$@"; }

# Waits up to 10 s for a command to succeed: $1 names what is awaited.
await() {
    what=$1
    shift
    waited=0
    until "$@" >/dev/null 2>&1; do
        waited=$((waited + 1))
        [ "$waited" -le 40 ] || fail "$what did not start"
        sleep 0.25
    done
}

launch() {
    target/debug/perilune >> "$root/app.log" 2>&1 &
    app=$!
    waited=0
    until [ -n "$("$root/window-id" "$app" Perilune)" ]; do
        waited=$((waited + 1))
        [ "$waited" -le 60 ] || fail "no window appeared"
        sleep 0.25
    done
}

# Waits up to 10 s for Neovim's background to become $1.
background_turns() {
    waited=0
    until [ "$(nv --remote-expr '&background')" = "$1" ]; do
        waited=$((waited + 1))
        [ "$waited" -le 40 ] || fail "nvim's background stayed $(nv --remote-expr '&background') $2"
        sleep 0.25
    done
}

launch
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

cat > "$root/work/colours.sh" <<'SH'
i=0
while [ $i -lt 32 ]; do
    printf '\033[48;2;%d;%d;128m ' $((i * 8)) $((250 - i * 8))
    i=$((i + 1))
done
printf '\033[0m true colour\n'
i=16
while [ $i -lt 48 ]; do
    printf '\033[48;5;%dm ' $i
    i=$((i + 1))
done
printf '\033[0m 256 colours\n'
printf '\033[1mbold\033[0m \033[3mitalic\033[0m \033[9mstrike\033[0m \033[53moverline\033[0m\n'
printf '\033[4munderline\033[0m \033[4:3;58:2::255:0:0mred undercurl\033[0m\n'
SH

# 4. Colours, attributes and wide characters, then tmux over them: three panes showing the
# same, the first in copy mode at the top of its history, then detached, which leaves the
# shell as it was.
if command -v tmux >/dev/null; then
    cat > "$root/tmux.conf" <<CONF
set -g default-shell /bin/zsh
set -g default-command "/bin/zsh -f"
set -g mouse on
# As the README suggests, since tmux takes Perilune for a plain xterm-256color.
set -as terminal-features ',xterm-256color:usstyle'
CONF
    queue 4-tmux <<SH
sh '$root/work/colours.sh'
printf 'wide: 日本語 テスト 😀 end\n'
tmux -S "$root/tmux.sock" -f "$root/tmux.conf" new-session -s smoke "cat '$root/work/lines.txt'; exec /bin/zsh -f"
SH
    step new-tab 1
    await tmux tm has-session -t smoke
    tm split-window -h -t smoke "sh '$root/work/colours.sh'; exec /bin/zsh -f"
    tm split-window -v -t smoke "printf 'wide: 日本語 テスト 😀 end\n'; exec /bin/zsh -f"
    sleep 2
    alive "tmux panes"
    shot tmux-three-panes
    tm display -p -t smoke \
        'type=#{client_termtype} name=#{client_termname} features=#{client_termfeatures}' \
        > "$out/tmux-terminal.txt"
    tm copy-mode -t smoke:0.0
    tm send-keys -t smoke:0.0 -X history-top
    sleep 1.5
    shot tmux-copy-mode-top
    tm send-keys -t smoke:0.0 -X cancel
    tm detach-client -s smoke
    sleep 1.5
    alive "tmux detach"
    shot tmux-detached
    tm kill-server
else
    echo "smoke: tmux is not installed, so its step was skipped" >&2
fi

# 5. Neovim: a split scrolled inside its region, Lua with colours and an undercurl, a float
# with a rounded border, the insert cursor, then quitting back to the shell.
if command -v nvim >/dev/null; then
    cat > "$root/work/sample.lua" <<'LUA'
-- A comment
local greeting = "hello"
for i = 1, 3 do
  print(greeting, i * 2)
end
return { ok = true }
LUA
    queue 5-nvim <<SH
printf 'before nvim\n'
nvim --clean -n --listen "$root/nvim.sock" "$root/work/lines.txt"
SH
    step new-tab 1
    await nvim nv --remote-expr 1
    sleep 1
    learned='printf("termguicolors=%s background=%s termresponse=%s termfeatures=%s", '
    learned=$learned'&termguicolors, &background, v:termresponse, '
    learned=$learned'luaeval("vim.inspect(vim.g.termfeatures)"))'
    nv --remote-expr "$learned" > "$out/nvim-terminal.txt"
    nv --remote-send ':set number cursorline | split<CR>'
    sleep 1
    shot nvim-split
    nv --remote-send '30<C-E>'
    sleep 1
    shot nvim-after-30-ctrl-e
    # Side by side, only the left window's columns move, between margins (mode 69).
    nv --remote-send ':only | vsplit | wincmd h<CR>'
    nv --remote-send '30<C-E>'
    sleep 1
    shot nvim-vsplit-after-30-ctrl-e
    nv --remote-send ':only | split<CR>'
    nv --remote-send '<C-W>j:edit '"$root"'/work/sample.lua<CR>'
    nv --remote-send ':hi Error gui=undercurl guisp=Red | match Error /greeting/<CR>'
    nv --remote-send ":lua local b = vim.api.nvim_create_buf(false, true) \
vim.api.nvim_buf_set_lines(b, 0, -1, false, {'a float', 'with a rounded border'}) \
vim.api.nvim_open_win(b, false, {relative = 'editor', row = 3, col = 30, width = 24, \
height = 2, border = 'rounded'})<CR>"
    nv --remote-send 'Go'
    sleep 1.5
    shot nvim-lua-float-insert
    nv --remote-send '<Esc>'
    [ "$(nv --remote-expr '&background')" = light ] || fail "nvim did not start light"
    # Neovim set mode 2031, so it hears the theme turn and asks for the background again.
    config dark
    background_turns dark "after the theme turned dark"
    sleep 1
    shot nvim-dark-theme
    # It turns light while no window is attached; the window that reattaches says so.
    kill "$app"
    wait "$app" 2>/dev/null || true
    config light
    launch
    background_turns light "after reopening on a light theme"
    sleep 1
    shot nvim-reattached-light
    # A refused read is answered at once, where Neovim would wait 10 s for no answer.
    config light deny
    sleep 1
    nv --remote-send ":lua vim.g.clipboard = 'osc52'<CR>"
    nv --remote-send ":let g:t0 = reltime() | let g:pasted = getreg('+') | let g:took = reltimefloat(reltime(g:t0))<CR>"
    waited=0
    until [ "$(nv --remote-expr 'get(g:, "took", -1)')" != -1 ]; do
        waited=$((waited + 1))
        [ "$waited" -le 60 ] || fail "nvim's paste never finished"
        sleep 0.25
    done
    took=$(nv --remote-expr 'float2nr(g:took * 1000)')
    [ "$took" -lt 2000 ] || fail "nvim's refused paste waited $took ms"
    nv --remote-expr 'provider#clipboard#Executable()' >> "$out/nvim-terminal.txt"
    config light
    nv --remote-send ':qa!<CR>'
    sleep 1.5
    alive "nvim quit"
    shot nvim-gone
else
    echo "smoke: nvim is not installed, so its step was skipped" >&2
fi

# 6. Overline, emoji without and with mode 2027, then a clipboard read, which asks.
queue 6-text <<'SH'
printf 'plain \033[53moverlined\033[55m plain\n'
printf 'off |👨‍👩‍👧|🇺🇸|❤️|end\n'
printf '\033[?2027hon  |👨‍👩‍👧|🇺🇸|❤️|end\033[?2027l\n'
sleep 2.5
printf '\033]52;c;?\033\\'
sleep 30
SH
step new-tab 1.5
shot overline-and-clusters
sleep 2
shot clipboard-read-asks

# 7. In each of two panes side by side, once both are split: rows of digits, margins around
# columns 10 to 30 of rows 3 to 10, and a cursor saved after row 2. Three line feeds move
# those columns up before the app reopens and three after, then ESC 8 writes X where the
# cursor was saved. Reopening must resize neither session, as a resize clears its margins.
cat > "$root/work/margins.sh" <<'SH'
while [ ! -e "$2" ]; do sleep 0.2; done
i=1
while [ $i -le 12 ]; do
    r=$(printf %02d $i)
    printf '%s\n' "$r$r$r$r$r$r$r$r$r$r$r$r$r$r$r$r$r$r$r$r"
    i=$((i + 1))
done
printf '\033[2;41H\0337\033[?69h\033[3;10r\033[10;30s\033[10;10H\n\n\n'
trap 'touch "$1.resized"' WINCH
while [ ! -e "$1" ]; do sleep 0.2; done
printf '\n\n\n\0338X\033[?69l\033[r\033[14;1H'
sleep 30
SH
queue 7-left <<SH
sh '$root/work/margins.sh' '$root/reopened' '$root/split'
SH
step new-tab 1.5
queue 7-right <<SH
sh '$root/work/margins.sh' '$root/reopened' '$root/split'
SH
step split-right 1.5
touch "$root/split"
sleep 1.5
shot margins-before-reopening
kill "$app"
wait "$app" 2>/dev/null || true
launch
sleep 2
touch "$root/reopened"
sleep 1.5
alive "reopening on margins"
shot margins-after-reopening
[ ! -e "$root/reopened.resized" ] || fail "reopening the app resized a session"

kill "$app"
wait "$app" 2>/dev/null || true
app=
echo "smoke: passed, $shots screenshots in $out"
