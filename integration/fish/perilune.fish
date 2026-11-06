# Perilune shell integration for fish. Loaded from vendor_conf.d inside Perilune sessions.

status is-interactive; or return
set -q PERILUNE_SESSION; or return
set -q __perilune_loaded; and return
set -g __perilune_loaded 1

if set -q PERILUNE_XDG_DATA_DIRS
    if test -n "$PERILUNE_XDG_DATA_DIRS"
        set -gx XDG_DATA_DIRS $PERILUNE_XDG_DATA_DIRS
    else
        set -e XDG_DATA_DIRS
    end
    set -e PERILUNE_XDG_DATA_DIRS
end
