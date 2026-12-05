# Perilune shell integration for fish. Loaded from vendor_conf.d inside Perilune sessions.

# What the host hands the session's shell, its mark once and the key the plugin marks
# commands with, goes from the environment at once, before anything below can return, so
# nothing this fish starts sees either. The session's shell keeps its pid in their place.
# Tracing stays off wherever the key is, as it would show it.
set -l __perilune_first (set -q PERILUNE_FISH_SHELL; and echo 1)
set -e PERILUNE_FISH_SHELL
begin
    set -l fish_trace
    if set -q PERILUNE_MARK_KEY
        set -g __perilune_mark_key $PERILUNE_MARK_KEY
        set -e PERILUNE_MARK_KEY
    end
end
test -n "$__perilune_first"; and set -gx PERILUNE_SHELL_PID $fish_pid

# Only the session's own shell loads this, or a fish exec puts in its place under the
# same pid; any other fish, one started inside included, goes on as plain fish.
status is-interactive; or return
set -q PERILUNE_SESSION; or return
set -q __perilune_loaded; and return
if test -z "$__perilune_first"
    test "$PERILUNE_SHELL_PID" = "$fish_pid"; or return
    set -g __perilune_again 1
end
set -g __perilune_loaded 1

if set -q PERILUNE_BIN; and test -x "$PERILUNE_BIN"
    set -g __perilune_peri $PERILUNE_BIN
else if command -sq peri
    set -g __perilune_peri (command -s peri)
else
    return
end

# A fish exec put in place of the session's shell starts without the key, so asks the
# session for it, quietly going on without when it cannot.
if not set -q __perilune_mark_key
    begin
        set -l fish_trace
        set -l key (command $__perilune_peri mark-key 2>/dev/null)
        and test -n "$key"
        and set -g __perilune_mark_key $key
    end
end

# The exec line that started this fish ran, and is over.
if set -q __perilune_again; and set -q __perilune_mark_key
    begin
        set -l fish_trace
        printf '\e]133;D;0;perilune_key=%s\a' $__perilune_mark_key
    end
end

# The app can be moved, replaced or deleted while its shells run. Without peri the shell
# goes on as plain fish. It says so before the next prompt, where nothing paints over
# it, and again for each command you type that needs peri.
function __perilune_present
    test -x "$__perilune_peri"; and return 0
    contains -- --say $argv; and __perilune_say_gone
    return 1
end

function __perilune_say_gone
    printf "perilune: %s is gone, so Perilune's prompt, checks and history are off in this shell\n" $__perilune_peri >&2
end

function __perilune_notice_gone --on-event fish_prompt
    if __perilune_present
        set -e __perilune_said_gone
    else if not set -q __perilune_said_gone
        set -g __perilune_said_gone 1
        __perilune_say_gone
    end
end

# Settings derived from config.toml: fixed variable names and validated key chords only.
command $__perilune_peri init fish | source

test "$__perilune_transient" = 1; and set -g fish_transient_prompt 1

function __perilune_appearance
    if test "$fish_terminal_color_theme" = light
        echo light
    else
        echo dark
    end
end

# The summary opens the session, ahead of any warnings; a fish exec puts in its place
# says neither again. fish's own welcome is left out unless you set a greeting of your own.
if test "$__perilune_fetch" = 1; and not set -q __perilune_again
    command $__perilune_peri fetch --appearance (__perilune_appearance)
end
set -q fish_greeting; or set -g fish_greeting ''

set -q __perilune_again; or command $__perilune_peri doctor --brief

# A PATH entry that is a file can never hold a command, yet it makes fish report every
# unknown command as a PATH error and skip its typo suggestions.
set -l __perilune_path
for dir in $PATH
    test -e $dir; and not test -d $dir; and continue
    set -a __perilune_path $dir
end
set -gx PATH $__perilune_path

function fish_prompt
    set -l last_status $status
    set -l last_pipestatus $pipestatus
    set -l duration 0
    set -q CMD_DURATION; and set duration $CMD_DURATION
    set -l final
    contains -- --final-rendering $argv; and set final --final
    if not __perilune_present
        printf '%s ❯ ' (prompt_pwd)
        return
    end
    command $__perilune_peri prompt --status $last_status --pipestatus "$last_pipestatus" \
        --duration $duration --jobs (count (jobs -p)) --columns $COLUMNS \
        --appearance (__perilune_appearance) $final
end

# Prints nothing unless the layout keeps the right segments off the first line.
function fish_right_prompt
    set -l last_status $status
    set -l last_pipestatus $pipestatus
    contains -- --final-rendering $argv; and return
    __perilune_present; or return
    set -l duration 0
    set -q CMD_DURATION; and set duration $CMD_DURATION
    command $__perilune_peri prompt --right --status $last_status --pipestatus "$last_pipestatus" \
        --duration $duration --jobs (count (jobs -p)) --columns $COLUMNS \
        --appearance (__perilune_appearance)
end

function fish_mode_prompt
end

# Slow prompt segments are computed in the background, then the prompt repaints.
function __perilune_refresh_prompt --on-event fish_prompt
    __perilune_present; or return
    command $__perilune_peri prompt --refresh --notify $fish_pid &>/dev/null &
    disown 2>/dev/null
end

function __perilune_repaint --on-signal SIGUSR1
    commandline -f repaint
end

# Variables such as SSH_AUTH_SOCK are refreshed whenever a new client attaches.
set -g __perilune_env_mtime 0
function __perilune_refresh_env --on-event fish_prompt
    set -q PERILUNE_ENV_FILE; or return
    test -f "$PERILUNE_ENV_FILE"; or return
    set -l mtime (path mtime -- $PERILUNE_ENV_FILE)
    test "$mtime" = "$__perilune_env_mtime"; and return
    set -g __perilune_env_mtime $mtime
    for pair in (string split0 <$PERILUNE_ENV_FILE)
        set -l parts (string split -m 1 = -- $pair)
        test (count $parts) -eq 2; or continue
        contains -- $parts[1] SSH_AUTH_SOCK SSH_CONNECTION SSH_CLIENT SSH_TTY DISPLAY \
            WAYLAND_DISPLAY COLORTERM TERM_PROGRAM TERM_PROGRAM_VERSION; or continue
        set -gx $parts[1] $parts[2]
    end
end

# A setting changed in config.toml, such as from Settings, reaches this shell at its next
# prompt. Only the settings are reloaded, so no key you have bound is taken back.
function __perilune_refresh_settings
    set -q __perilune_config; or return
    test "$(path mtime -- $__perilune_config 2>/dev/null)" = "$__perilune_config_mtime"; and return
    __perilune_present; or return
    command $__perilune_peri init fish --settings | source
    __perilune_bind_tab
end

function __perilune_refresh_settings_on_prompt --on-event fish_prompt
    __perilune_refresh_settings
end

# Frecent directories for `z` and Alt-C.
function __perilune_track_directory --on-variable PWD
    __perilune_present; or return
    command $__perilune_peri dir add -- $PWD &>/dev/null &
    disown 2>/dev/null
end

function z --description 'Jump to a frecent directory'
    __perilune_present --say; or return 1
    set -l target (command $__perilune_peri z $argv)
    and cd -- $target
end

function __perilune_files_widget
    __perilune_present; or return
    set -l token (commandline -t)
    set -l choice (command $__perilune_peri pick files --query "$token")
    and commandline -t -- (string escape -- $choice)
    commandline -f repaint
end

function __perilune_dirs_widget
    __perilune_present; or return
    set -l choice (command $__perilune_peri pick dirs)
    and cd -- $choice
    commandline -f repaint
end

function __perilune_history_widget
    __perilune_present; or return
    set -l choice (command $__perilune_peri pick history --query (commandline | string collect))
    and commandline -r -- $choice
    commandline -f repaint
end

# Destructive commands are previewed before they run. The pattern is deliberately loose,
# matching the names anywhere (so \rm, /bin/rm and "rm" all qualify); it only decides
# whether to ask Perilune, which checks the parsed, expanded command. Lines travel on
# stdin so they never show up in `ps`.
set -g __perilune_risky '(rm|mv|cp|chmod|chown|dd|mkfs|newfs|diskutil|find|truncate|unlink|shred|rsync|git|curl|wget|fetch|http|xh|aria2c|source|eval|sh|sudo|doas|>)'

function __perilune_execute
    set -l line (commandline | string collect)
    if test "$__perilune_safety" != 1
        or not __perilune_present
        or not commandline --is-valid >/dev/null 2>&1
        or not string match -rq -- $__perilune_risky (string replace -ra -- '[\\\\"\']' '' $line)
        commandline -f execute
        return
    end
    set -l counts
    set -l words
    for segment in (printf '%s' $line | command $__perilune_peri check --segments --stdin | string split0)
        set -l expanded (commandline --input=$segment -x)
        set -a counts (count $expanded)
        set -a words $expanded
    end
    set -l targets (printf '%s\0' $line (count $counts) $counts $words | command $__perilune_peri check --stdin | string split0)
    switch $pipestatus[2]
        case 0
            commandline -f execute
        case 3
            commandline -r -- (string join ' ' -- trash -- (string escape -- $targets))
            commandline -f execute
        case '*'
            commandline -f repaint
    end
end

function trash --description 'Move files to the system trash'
    __perilune_present --say; or return 1
    command $__perilune_peri trash $argv
end

for mode in default insert
    bind -M $mode enter __perilune_execute
    bind -M $mode ctrl-j __perilune_execute
end

# The files sidebar asks for a cd with Ctrl-Alt-Shift-F12, which no keyboard sends by
# accident. The folder waits in a private file; the typed line is left as it was.
function __perilune_cd
    if __perilune_present
        set -l dir (command $__perilune_peri files take-cd $fish_pid 2>/dev/null)
        and test -n "$dir"
        and cd -- $dir
    end
    commandline -f repaint
end

for mode in default insert
    bind -M $mode ctrl-alt-shift-f12 __perilune_cd
end

# Tab takes the grey suggestion when one is showing and completes otherwise; Shift-Tab
# still lists completions. It checks the setting each time, so turning it off applies at
# once, and is bound only where nothing else, such as your own config, holds Tab.
function __perilune_tab
    __perilune_refresh_settings
    if test "$__perilune_tab_accepts" != 0
        and not commandline --paging-mode
        and commandline --showing-suggestion 2>/dev/null
        commandline -f accept-autosuggestion
    else
        commandline -f complete
    end
end

# On unless turned off, as in config.toml, should an older peri leave the setting out.
function __perilune_bind_tab
    test "$__perilune_tab_accepts" = 0; and return
    for mode in default insert
        bind --user -M $mode tab &>/dev/null; or bind -M $mode tab __perilune_tab
    end
end
__perilune_bind_tab

# History: secret-looking commands never reach fish's history or Perilune's store, so
# without peri to tell them apart nothing is kept.
function fish_should_add_to_history
    string match -q -- ' *' $argv[1]; and return 1
    test "$__perilune_history" = 1; or return 0
    __perilune_present; or return 1
    printf '%s' $argv[1] | command $__perilune_peri history check
end

function __perilune_record_history --on-event fish_postexec
    set -l last_status $status
    test "$__perilune_history" = 1; or return
    __perilune_present; or return
    string match -q -- ' *' $argv[1]; and return
    test -n (string trim -- $argv[1]); or return
    set -l duration 0
    set -q CMD_DURATION; and set duration $CMD_DURATION
    printf '%s' $argv[1] | command $__perilune_peri history record --status $last_status --duration $duration --cwd $PWD
end

# Plugins hear about the shell only for events one of them asked for: a marker file per
# event, tested without starting a process. Hooks run in the background, so a slow
# plugin never holds up the prompt.
function __perilune_wants_hook
    __perilune_present; and set -q __perilune_hooks; and test -e $__perilune_hooks/$argv[1]
end

function __perilune_hook_preexec --on-event fish_preexec
    __perilune_wants_hook preexec; or return
    printf '%s' $argv[1] | command $__perilune_peri hook preexec --cwd $PWD &>/dev/null &
    disown 2>/dev/null
end

# fish reports each command itself; repeated with the key, Perilune can trust it enough to
# copy it or run it again.
function __perilune_mark_command --on-event fish_preexec
    set -q __perilune_mark_key; or return
    set -l command (string escape --style=url -- $argv[1])
    begin
        set -l fish_trace
        printf '\e]133;C;cmdline_url=%s;perilune_key=%s\a' $command $__perilune_mark_key
    end
end

# The command's end, with the key, as output printing an end of its own cannot know it.
function __perilune_mark_end --on-event fish_postexec
    set -l last_status $status
    set -q __perilune_mark_key; or return
    begin
        set -l fish_trace
        printf '\e]133;D;%s;perilune_key=%s\a' $last_status $__perilune_mark_key
    end
end

function __perilune_hook_postexec --on-event fish_postexec
    set -l last_status $status
    __perilune_wants_hook postexec; or return
    set -l duration 0
    set -q CMD_DURATION; and set duration $CMD_DURATION
    printf '%s' $argv[1] | command $__perilune_peri hook postexec --cwd $PWD --status $last_status --duration $duration &>/dev/null &
    disown 2>/dev/null
end

function __perilune_hook_prompt --on-event fish_prompt
    set -l last_status $status
    __perilune_wants_hook prompt; or return
    command $__perilune_peri hook prompt --cwd $PWD --status $last_status </dev/null &>/dev/null &
    disown 2>/dev/null
end

function __perilune_hook_chdir --on-variable PWD
    __perilune_wants_hook chdir; or return
    command $__perilune_peri hook chdir --cwd $PWD </dev/null &>/dev/null &
    disown 2>/dev/null
end

function forget-last --description 'Remove the previous command from history'
    __perilune_present --say; or return 1
    command $__perilune_peri history forget-last
end

# Project settings from a trusted .perilune.toml, undone when you leave the directory.
set -g __perilune_env_keys
function __perilune_apply_env --on-variable PWD
    __perilune_present; or return
    command $__perilune_peri env --shell fish --applied $__perilune_env_keys | source
end
__perilune_apply_env

function trust --description 'Trust project settings and repositories'
    __perilune_present --say; or return 1
    command $__perilune_peri trust $argv
    and __perilune_apply_env
end

function fish_command_not_found
    __fish_default_command_not_found_handler $argv
    __perilune_present; or return
    command $__perilune_peri suggest -- $argv[1] (functions --all --names) 2>/dev/null
end

function session --description 'Manage Perilune sessions' --wraps peri
    __perilune_present --say; or return 1
    command $__perilune_peri $argv
end

function last-output --description 'Print the output of the last command'
    __perilune_present --say; or return 1
    command $__perilune_peri last-output
end

function with-secret --description 'Run a command with a keychain secret in its environment'
    __perilune_present --say; or return 1
    command $__perilune_peri with-secret $argv
end
