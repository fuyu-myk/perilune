# Perilune shell integration for bash. Sourced from Perilune's bashrc inside sessions.

# A bash exec puts in the session shell's place reads nothing of Perilune's but its
# environment, so it gets this as PROMPT_COMMAND, which loads the plugin at its first
# prompt. Should the exec fail, the shell it was to replace puts itself back. Kept as is
# across versions, as the plugin that hands it over and the one it loads may differ.
__perilune_exec_loader='__perilune_exec_status=$?; if [[ -n ${__perilune_exec_ready-} ]]; then __perilune_unready_exec; eval "$__perilune_exec_run"; elif [[ -z ${__perilune_loaded-} && -r ${PERILUNE_BASH_PLUGIN-} ]]; then . "$PERILUNE_BASH_PLUGIN"; fi'
__perilune_plugin_file=${BASH_SOURCE[0]}
unset PERILUNE_BASH_PLUGIN

# The loader runs once: it leaves a command that does nothing, so what was before or after
# it still parses, and goes no further than this shell.
if [[ "${PROMPT_COMMAND[*]-}" == *"$__perilune_exec_loader"* ]]; then
    if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
        PROMPT_COMMAND=("${PROMPT_COMMAND[@]//"$__perilune_exec_loader"/:}")
    else
        PROMPT_COMMAND=${PROMPT_COMMAND//"$__perilune_exec_loader"/:}
    fi
    export -n PROMPT_COMMAND
fi

[[ $- == *i* ]] || return
[[ -n "${PERILUNE_SESSION-}" ]] || return
[[ -z "${__perilune_loaded-}" ]] || return
# Only the session's own shell loads this, or a bash exec puts in its place under the same
# pid; any other bash, one started inside included, goes on as plain bash.
if [[ -n "${PERILUNE_SHELL_PID-}" ]]; then
    [[ "$PERILUNE_SHELL_PID" == "$$" ]] || return
    __perilune_again=1
else
    export PERILUNE_SHELL_PID=$$
    __perilune_again=0
fi
__perilune_loaded=1

if [[ -x "${PERILUNE_BIN-}" ]]; then
    __perilune_peri=$PERILUNE_BIN
else
    __perilune_peri=$(type -P peri) || return
fi

# Bash 4.4 and newer run a key binding in place, which the preview on Enter, the
# collapsing prompt and the pickers need. Older ones, such as macOS's /bin/bash, check
# a command just after Enter instead. Bash 5 also numbers history in HISTCMD.
__perilune_version=$(( BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] ))
__perilune_readline=0 __perilune_histcmd=0
(( __perilune_version >= 404 )) && __perilune_readline=1
(( __perilune_version >= 500 )) && __perilune_histcmd=1

# The app can be moved, replaced or deleted while its shells run. Without peri the shell
# goes on as plain bash. It says so before the next prompt, where nothing paints over
# it, and again for each command you type that needs peri.
# Prints a command's start or end with the key, never traced, as tracing would show it.
# Bash before 4.4 cannot keep options to a function, so it puts tracing back itself.
__perilune_keyed() {
    if (( __perilune_version >= 404 )); then
        { local -; set +x; } 2>/dev/null
        printf '\e]133;%s%s\e\\' "$1" "${__perilune_mark_key:+;perilune_key=$__perilune_mark_key}"
    else
        local __perilune_xtrace=${-//[^x]/}
        { set +x; } 2>/dev/null
        printf '\e]133;%s%s\e\\' "$1" "${__perilune_mark_key:+;perilune_key=$__perilune_mark_key}"
        [[ -z $__perilune_xtrace ]] || set -x
    fi
}

__perilune_present() {
    [[ -x "$__perilune_peri" ]] && return 0
    [[ "${1-}" == --say ]] && __perilune_say_gone
    return 1
}

__perilune_say_gone() {
    printf '%s\n' "perilune: $__perilune_peri is gone, so Perilune's prompt, checks and history are off in this shell" >&2
}

__perilune_said_gone=0
__perilune_notice_gone() {
    if __perilune_present; then
        __perilune_said_gone=0
    elif (( ! __perilune_said_gone )); then
        __perilune_said_gone=1
        __perilune_say_gone
    fi
}

eval "$("$__perilune_peri" init bash)"
__perilune_status=0 __perilune_started=0 __perilune_duration=0 __perilune_ran=0
__perilune_prompted=0 __perilune_armed=0 __perilune_cancelled=0
__perilune_fresh=0 __perilune_intact=0 __perilune_typed="" __perilune_command=""
__perilune_hist_next=0 __perilune_hist_num=0 __perilune_hist_text=""
__perilune_ps1="" __perilune_above=0 __perilune_columns="" __perilune_jobs=0
__perilune_pwd=$PWD __perilune_env_seen="" __perilune_now=0 __perilune_encoded=""
__perilune_targets=""
__perilune_env_keys=()
shopt -s checkwinsize

# Sets __perilune_encoded rather than printing, which would take a subshell. Slashes
# stay, as a file URL's path needs them.
__perilune_urlencode() {
    local LC_ALL=C text=$1 out="" char code i
    for (( i = 0; i < ${#text}; i++ )); do
        char=${text:i:1}
        case $char in
            [a-zA-Z0-9./~_-]) out+=$char ;;
            *)
                printf -v code '%d' "'$char"
                printf -v char '%%%02X' $(( code & 255 ))
                out+=$char
                ;;
        esac
    done
    __perilune_encoded=$out
}

__perilune_clock() {
    if [[ -n "${EPOCHREALTIME-}" ]]; then
        __perilune_now=$(( ${EPOCHREALTIME//[!0-9]/} / 1000 ))
    else
        __perilune_now=$(( SECONDS * 1000 ))
    fi
}

__perilune_count_jobs() {
    if (( __perilune_readline )); then
        local count='\j'
        __perilune_jobs=${count@P}
    else
        local IFS=$'\n' pids
        pids=($(jobs -p))
        __perilune_jobs=${#pids[@]}
    fi
}

__perilune_report_cwd() {
    __perilune_urlencode "$PWD"
    printf '\e]7;file://%s%s\e\\' "${HOSTNAME-}" "$__perilune_encoded"
}

# PS1 shows the prompt through a variable, so bash expands nothing hidden in a directory
# or branch name. Readline skips what lies between \001 and \002 when measuring it.
__perilune_mark_start=$'\001\e]133;A\e\\\002'
__perilune_mark_end=$'\001\e]133;B\e\\\002'

__perilune_render() {
    local left right=""
    __perilune_count_jobs
    if __perilune_present; then
        local args=(--shell bash --status "$__perilune_status" --duration "$__perilune_duration"
            --jobs "$__perilune_jobs" --columns "${COLUMNS:-0}")
        left=$("$__perilune_peri" prompt "${args[@]}")
        right=$("$__perilune_peri" prompt --right "${args[@]}")
    else
        left=$PWD
        if [[ -n "${HOME-}" && ( $left == "$HOME" || $left == "$HOME"/* ) ]]; then
            left="~${left#"$HOME"}"
        fi
        left="$left ❯ "
    fi
    __perilune_ps1=$__perilune_mark_start$left$right$__perilune_mark_end
    local breaks=${left//[!$'\n']/}
    __perilune_above=${#breaks}
    __perilune_columns=${COLUMNS-}
    shopt -s promptvars
    PS1='${__perilune_ps1}'
}

__perilune_precmd() {
    local ret=$?
    # A command stopped by the preview did not run, so the last status stands.
    if (( __perilune_cancelled )); then
        __perilune_cancelled=0
    else
        __perilune_status=$ret
    fi
    # Before the first prompt, the status is how the startup files ended, not a command of
    # yours: a .bashrc often ends in a test that failed.
    if (( ! __perilune_prompted )); then
        __perilune_prompted=1
        __perilune_status=0
    fi
    if (( __perilune_ran )); then
        __perilune_keyed "D;$__perilune_status"
        __perilune_clock
        __perilune_duration=$(( __perilune_now - __perilune_started ))
        __perilune_ran=0
        if (( __perilune_history )) && __perilune_present && [[ "$__perilune_command" != " "* && -n "${__perilune_command// /}" ]]; then
            printf '%s' "$__perilune_command" | "$__perilune_peri" history record \
                --status "$__perilune_status" --duration "$__perilune_duration" --cwd "$PWD"
        fi
        if __perilune_wants_hook postexec; then
            ( printf '%s' "$__perilune_command" | "$__perilune_peri" hook postexec --cwd "$PWD" \
                --status "$__perilune_status" --duration "$__perilune_duration" &>/dev/null & )
        fi
    else
        __perilune_duration=0
    fi
    # Bash has no hook for a change of directory, so the prompt looks for one.
    if [[ "$PWD" != "$__perilune_pwd" ]]; then
        __perilune_pwd=$PWD
        __perilune_chpwd
    fi
    __perilune_report_cwd
    __perilune_notice_gone
    __perilune_refresh_env
    __perilune_render
    # Slow segments refresh in the background for the next prompt, as bash cannot redraw
    # this one.
    __perilune_present && ( "$__perilune_peri" prompt --refresh &>/dev/null & )
    if __perilune_wants_hook prompt; then
        ( "$__perilune_peri" hook prompt --cwd "$PWD" --status "$__perilune_status" </dev/null &>/dev/null & )
    fi
    return "$ret"
}

# Last in PROMPT_COMMAND, so the next command to run is one you typed.
__perilune_arm() {
    __perilune_new_line
    __perilune_armed=1
}

__perilune_new_line() {
    __perilune_fresh=1
    __perilune_intact=1
    __perilune_typed=""
    __perilune_mark_history
}

# The number the next history entry gets, to tell whether bash saved the line you run.
__perilune_mark_history() {
    if (( __perilune_histcmd )); then
        __perilune_hist_next=$HISTCMD
    else
        __perilune_last_history
        __perilune_hist_next=$(( __perilune_hist_num + 1 ))
    fi
}

__perilune_last_history() {
    local entry
    entry=$(HISTTIMEFORMAT='' builtin history 1)
    entry=${entry#"${entry%%[![:space:]]*}"}
    __perilune_hist_num=${entry%%[!0-9]*}
    entry=${entry#"$__perilune_hist_num"}
    __perilune_hist_text=${entry:2}
    [[ -n "$__perilune_hist_num" ]] || __perilune_hist_num=0
}

# Runs before each command; only the first after a prompt counts. Completion and key
# bindings run commands while you type, and a line with nothing to run goes straight
# back to PROMPT_COMMAND. $1 is $_, handed back to the command about to run.
__perilune_debug() {
    __perilune_seen=1
    if (( __perilune_armed )) && [[ -z "${COMP_LINE-}" && -z "${READLINE_LINE+set}" ]]; then
        __perilune_armed=0
        [[ "$BASH_COMMAND" == __perilune_precmd ]] || __perilune_preexec
    fi
    if [[ "$BASH_COMMAND" == *exec* ]] && (( ! __perilune_stopping )) \
        && __perilune_execs_bash "$BASH_COMMAND"; then
        __perilune_ready_exec
    fi
    # Abandoning the line as Ctrl-C would, as the last thing the trap does: bash 3.2 never
    # runs a DEBUG trap again after an interrupt lands inside one.
    if (( __perilune_stopping )); then
        __perilune_stopping=0
        kill -INT $$
    elif [[ -n "$__perilune_prior_trap" ]]; then
        : "$1"
        eval "$__perilune_prior_trap"
    else
        : "$1"
    fi
}

# Bash runs a single DEBUG trap, so one set before Perilune's, such as bash-preexec's,
# runs from it. Subshells cannot see that trap and bash 3.2 drops one a function sets,
# so PROMPT_COMMAND reads and sets it at its top level, and again should another trap
# take this one's place or bash drop it, as 3.2 does when an exec fails. A line that ran
# without it went unseen, so it comes back disarmed rather than taking what runs next
# for that line.
__perilune_seen=0 __perilune_trap_string="" __perilune_prior_trap=""
__perilune_take_prior() {
    local prior=""
    eval "__perilune_trap_command $__perilune_trap_string"
    # One that runs this trap in turn, as a chain of traps would, must not run it again.
    prior=${prior//__perilune_debug \"\$_\"/:}
    [[ "$prior" == ":" ]] && prior=""
    __perilune_prior_trap=$prior
    __perilune_trap_string=""
}

# Takes the command out of `trap -- 'command' DEBUG`, as `trap -p` prints it.
__perilune_trap_command() { prior=${3-}; }

# Whether $1, a command about to run as the trap sees it, execs an interactive bash in
# this shell's place. Words are taken as written: `exec bash -l`, `exec "$BASH"`.
__perilune_execs_bash() {
    local IFS=$' \t\n' noglob=${-//[^f]/} word name="" i=0
    local -a words
    set -f
    words=($1)
    [[ -n $noglob ]] || set +f
    while [[ ${words[i]-} == [A-Za-z_]*=* || ${words[i]-} == builtin || ${words[i]-} == command ]]; do
        i=$(( i + 1 ))
    done
    [[ ${words[i]-} == exec ]] || return 1
    # exec's options and redirections, then the program.
    while (( ++i < ${#words[@]} )); do
        word=${words[i]//[\"\']/}
        case $word in
            -*a) i=$(( i + 1 )) ;;
            -*) ;;
            *[\<\>]|*[\<\>]\&) i=$(( i + 1 )) ;;
            *[\<\>]*) ;;
            *) name=$word; break ;;
        esac
    done
    if [[ $name == \$* ]]; then
        name=${name#\$}
        name=${name#\{}
        name=${name%\}}
        case $name in ''|[!A-Za-z_]*|*[!A-Za-z0-9_]*) return 1 ;; esac
        name=${!name-}
    fi
    [[ ${name##*/} == bash ]] || return 1
    # Then options only: a script or -c runs without a prompt, and --norc or -r asks for
    # a bare shell.
    while (( ++i < ${#words[@]} )); do
        word=${words[i]//[\"\']/}
        case $word in
            --norc|--restricted|-[cr]*|-[!-]*[cr]*) return 1 ;;
            --rcfile|--init-file|[-+]o|[-+]O) i=$(( i + 1 )) ;;
            [-+]*) ;;
            *[\<\>]|*[\<\>]\&) i=$(( i + 1 )) ;;
            *[\<\>]*) ;;
            *) return 1 ;;
        esac
    done
}

# Hands the exec'd bash the loader, keeping PROMPT_COMMAND as it was for the loader to put
# back should the exec fail.
__perilune_exec_ready=""
__perilune_ready_exec() {
    local declared
    declared=$(declare -p PROMPT_COMMAND 2>/dev/null)
    declared=${declared#declare -}
    __perilune_exec_flags=${declared%% *}
    __perilune_exec_kept=(${PROMPT_COMMAND[@]+"${PROMPT_COMMAND[@]}"})
    __perilune_exec_ready=1
    unset PROMPT_COMMAND
    export PROMPT_COMMAND=$__perilune_exec_loader PERILUNE_BASH_PLUGIN=$__perilune_plugin_file
}

# Puts PROMPT_COMMAND back for the loader, which then runs it for this prompt with the
# exec's status.
__perilune_unready_exec() {
    unset PROMPT_COMMAND PERILUNE_BASH_PLUGIN
    __perilune_exec_ready=""
    if [[ $__perilune_exec_flags == *a* ]]; then
        PROMPT_COMMAND=(${__perilune_exec_kept[@]+"${__perilune_exec_kept[@]}"})
    elif [[ -n $__perilune_exec_flags ]]; then
        PROMPT_COMMAND=${__perilune_exec_kept[0]-}
    fi
    [[ $__perilune_exec_flags != *x* ]] || export PROMPT_COMMAND
    if (( __perilune_version >= 501 )); then
        local IFS=$'\n'
        __perilune_exec_run="${__perilune_exec_kept[*]-}"
    else
        __perilune_exec_run=${__perilune_exec_kept[0]-}
    fi
    return "$__perilune_exec_status"
}

__perilune_preexec() {
    local command saved=0 checked=0
    if (( ! __perilune_histcmd )); then
        __perilune_last_history
    fi
    if (( __perilune_histcmd ? HISTCMD >= __perilune_hist_next : __perilune_hist_num >= __perilune_hist_next )); then
        saved=1
    fi
    # Enter hands over the line in bash 4.4 and newer, already checked. Otherwise the
    # line is in history, or bash left it out and only the first command is known.
    if [[ -n "$__perilune_typed" ]]; then
        command=$__perilune_typed
        checked=1
    elif (( saved )); then
        (( __perilune_histcmd )) && __perilune_last_history
        command=$__perilune_hist_text
    else
        command=$BASH_COMMAND
    fi
    __perilune_typed=""
    (( saved )) && __perilune_keep_out "$command"
    if (( ! checked )) && __perilune_looks_risky "$command"; then
        __perilune_check "$command"
        case $? in
            0) ;;
            3) __perilune_trash_instead; return ;;
            *) __perilune_stop; return ;;
        esac
    fi
    __perilune_clock
    __perilune_started=$__perilune_now
    __perilune_ran=1
    __perilune_command=$command
    __perilune_urlencode "$command"
    __perilune_keyed "C;cmdline_url=$__perilune_encoded"
    if __perilune_wants_hook preexec; then
        : "$(printf '%s' "$command" | "$__perilune_peri" hook preexec --cwd "$PWD" &>/dev/null &)"
    fi
}

# History: lines starting with a space and secret-looking ones are taken back out of
# bash's history before they run, so without peri to tell them apart nothing is kept.
__perilune_keep_out() {
    (( __perilune_history )) || return 0
    local verdict
    # Commands run from the trap go through command substitutions, as bash 3.2 lists
    # pipelines and subshells started there among your jobs.
    if [[ "$1" == " "* ]] || ! __perilune_present \
        || ! verdict=$(printf '%s' "$1" | "$__perilune_peri" history check); then
        if (( __perilune_histcmd )); then
            builtin history -d "$HISTCMD"
        else
            builtin history -d "$__perilune_hist_num"
        fi
    fi
}

# Older bash sees a line only through its history, so lines starting with a space are
# saved too, then taken out as above.
if (( ! __perilune_readline && __perilune_history )); then
    HISTCONTROL=${HISTCONTROL-}
    HISTCONTROL=${HISTCONTROL//ignoreboth/ignoredups}
    HISTCONTROL=${HISTCONTROL//ignorespace/}
fi

# Plugins hear about the shell only for events one of them asked for: a marker file per
# event, tested without starting a process. Hooks run in the background, so a slow
# plugin never holds up the prompt.
__perilune_wants_hook() {
    __perilune_present && [[ -n "${__perilune_hooks-}" && -e "$__perilune_hooks/$1" ]]
}

# Variables such as SSH_AUTH_SOCK are refreshed whenever a new client attaches.
__perilune_refresh_env() {
    [[ -n "${PERILUNE_ENV_FILE-}" && -f "$PERILUNE_ENV_FILE" ]] || return 0
    local pairs=() pair seen
    while IFS= read -r -d '' pair || [[ -n "$pair" ]]; do
        pairs+=("$pair")
    done < "$PERILUNE_ENV_FILE"
    (( ${#pairs[@]} )) || return 0
    printf -v seen '%s\n' "${pairs[@]}"
    [[ "$seen" == "$__perilune_env_seen" ]] && return 0
    __perilune_env_seen=$seen
    for pair in "${pairs[@]}"; do
        case ${pair%%=*} in
            SSH_AUTH_SOCK|SSH_CONNECTION|SSH_CLIENT|SSH_TTY|DISPLAY|WAYLAND_DISPLAY|COLORTERM|TERM_PROGRAM|TERM_PROGRAM_VERSION)
                export "$pair" ;;
        esac
    done
}

__perilune_apply_env() {
    __perilune_present || return 0
    eval "$("$__perilune_peri" env --shell bash --applied ${__perilune_env_keys[@]+"${__perilune_env_keys[@]}"})"
}

__perilune_chpwd() {
    __perilune_present || return 0
    ( "$__perilune_peri" dir add -- "$PWD" &>/dev/null & )
    if __perilune_wants_hook chdir; then
        ( "$__perilune_peri" hook chdir --cwd "$PWD" </dev/null &>/dev/null & )
    fi
    __perilune_apply_env
}

# Defined with `function`, so an alias of the same name causes no syntax error.
function trust { __perilune_present --say || return 1; "$__perilune_peri" trust "$@" && __perilune_apply_env; }
function forget-last { __perilune_present --say || return 1; "$__perilune_peri" history forget-last; }

function z {
    __perilune_present --say || return 1
    local target
    target=$("$__perilune_peri" z "$@") && cd -- "$target"
}

# Deliberately loose: the names may appear anywhere, after quotes and backslashes are
# removed, so only harmless lines skip the check. Perilune parses the real command.
__perilune_risky='(rm|mv|cp|chmod|chown|dd|mkfs|newfs|diskutil|find|truncate|unlink|shred|rsync|git|curl|wget|fetch|http|xh|aria2c|source|eval|sh|sudo|doas|>)'

__perilune_looks_risky() {
    local probe=${1//[\\\"\']/}
    (( __perilune_safety )) && __perilune_present && [[ $probe =~ $__perilune_risky ]]
}

# bash has no expanded-token view of the line, so words are checked as written. The
# status is peri's: 0 runs the line, 3 moves __perilune_targets to the trash instead.
__perilune_check() {
    local line=$1
    shift
    __perilune_targets=$(printf '%s' "$line" | "$__perilune_peri" check --stdin --unexpanded "$@" \
        | __perilune_quote_nul; exit "${PIPESTATUS[1]}")
}

# Bash cannot keep NUL bytes, so the paths come back quoted instead.
__perilune_quote_nul() {
    local target
    while IFS= read -r -d '' target; do
        printf '%q ' "$target"
    done
}

# A line checked as it runs has been accepted already, so stopping it abandons the rest
# of the line once the trap is done. Up brings it back.
__perilune_stopping=0
__perilune_stop() {
    __perilune_cancelled=1
    __perilune_stopping=1
}

__perilune_trash_instead() {
    eval "trash -- $__perilune_targets"
    __perilune_status=$?
    __perilune_stop
}

function trash { __perilune_present --say || return 1; "$__perilune_peri" trash "$@"; }

# Bash 4.4 and newer: Enter runs __perilune_enter, then whatever it bound to the second
# key, which accepts the line or, after a cancelled preview, does nothing.
__perilune_key_enter='\e[9601~'
__perilune_key_accept='\e[9602~'

__perilune_enter() {
    local line=$READLINE_LINE
    # Asking first whether there is anything to show keeps the screen as it was when not.
    if __perilune_looks_risky "$line" && ! __perilune_check "$line" --dry-run; then
        __perilune_show_line
        __perilune_intact=0
        __perilune_check "$line"
        case $? in
            0) ;;
            3)
                line="trash -- ${__perilune_targets% }"
                READLINE_LINE=$line
                ;;
            *)
                bind "\"$__perilune_key_accept\": \"\""
                return 0
                ;;
        esac
    else
        __perilune_collapse
    fi
    bind "\"$__perilune_key_accept\": accept-line"
    __perilune_typed+=${__perilune_typed:+$'\n'}$line
    __perilune_fresh=0
}

# Bash clears the line before a key binding runs; the preview shows below it again.
__perilune_show_line() {
    local prompt
    if (( __perilune_fresh )); then
        prompt=${PS1@P}
        prompt=${prompt##*$'\n'}
    else
        prompt=${PS2@P}
    fi
    printf '%s%s' "${prompt//[$'\001\002']/}" "$READLINE_LINE"
}

__perilune_ours() {
    (( __perilune_fresh && __perilune_intact )) && [[ "$PS1" == '${__perilune_ps1}' ]]
}

# After a key binding bash redraws only the prompt's last line, so the finished prompt
# keeps that line and the ones above it are cleared.
__perilune_collapse() {
    (( __perilune_transient && __perilune_above > 0 )) && __perilune_ours || return 0
    [[ "${COLUMNS-}" == "$__perilune_columns" ]] && __perilune_present || return 0
    printf '\e[%dA\r\e[J\e]133;A\e\\' "$__perilune_above"
}

# After a cd from a key, the lines above the prompt's last are drawn again from a fresh
# render, and bash redraws the last.
__perilune_moved() {
    local above=$__perilune_above
    __perilune_pwd=$PWD
    __perilune_chpwd
    __perilune_report_cwd
    __perilune_render
    __perilune_ours || return 0
    (( above > 0 )) && printf '\e[%dA' "$above"
    printf '\r\e[J'
    if (( __perilune_above > 0 )); then
        local lines=${__perilune_ps1%$'\n'*}
        lines=${lines//[$'\001\002']/}
        printf '%s\r\n' "${lines//$'\n'/$'\r\n'}"
    fi
}

__perilune_files_widget() {
    __perilune_present || return 0
    local left=${READLINE_LINE:0:READLINE_POINT} right=${READLINE_LINE:READLINE_POINT} choice
    choice=$("$__perilune_peri" pick files --query "${left##* }") || return 0
    printf -v choice '%q' "$choice"
    left="${left% *} $choice"
    READLINE_LINE=$left$right
    READLINE_POINT=${#left}
}

__perilune_dirs_widget() {
    __perilune_present || return 0
    local choice
    choice=$("$__perilune_peri" pick dirs) && builtin cd -- "$choice" && __perilune_moved
}

__perilune_history_widget() {
    __perilune_present || return 0
    local choice
    choice=$("$__perilune_peri" pick history --query "$READLINE_LINE") || return 0
    READLINE_LINE=$choice
    READLINE_POINT=${#choice}
}

# The files sidebar asks for a cd with Ctrl-Alt-Shift-F12, which no keyboard sends by
# accident. The folder waits in a private file; the typed line is left as it was.
__perilune_cd_widget() {
    __perilune_present || return 0
    local dir
    dir="$("$__perilune_peri" files take-cd $$ 2>/dev/null)" || return 0
    [[ -n "$dir" ]] || return 0
    builtin cd -- "$dir" || return 0
    __perilune_moved
}

for __perilune_keymap in emacs vi-insert vi-command; do
    if (( __perilune_readline )); then
        bind -m "$__perilune_keymap" -x "\"$__perilune_key_enter\": __perilune_enter"
        bind -m "$__perilune_keymap" "\"$__perilune_key_accept\": accept-line"
        bind -m "$__perilune_keymap" "\"\\C-m\": \"$__perilune_key_enter$__perilune_key_accept\""
        bind -m "$__perilune_keymap" "\"\\C-j\": \"$__perilune_key_enter$__perilune_key_accept\""
        bind -m "$__perilune_keymap" -x '"\e[24;8~": __perilune_cd_widget'
    else
        # Swallowed, so the sidebar's request shows as untaken rather than as typing.
        bind -m "$__perilune_keymap" '"\e[24;8~": ""'
    fi
done
if (( __perilune_readline )); then
    for __perilune_keymap in emacs vi-insert; do
        bind -m "$__perilune_keymap" -x '"\C-r": __perilune_history_widget'
        bind -m "$__perilune_keymap" -x '"\C-t": __perilune_files_widget'
        bind -m "$__perilune_keymap" -x '"\ec": __perilune_dirs_widget'
    done
fi
unset __perilune_keymap

eval "$("$__perilune_peri" completions bash)"

# The prompt hook runs first, to see the command's status, and hands it on to the rest.
__perilune_read_trap='__perilune_seen=0; (( __perilune_seen )) || { __perilune_armed=0; __perilune_trap_string=$(trap -p DEBUG); __perilune_take_prior; trap '\''__perilune_debug "$_"'\'' DEBUG; }'
if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]] && (( __perilune_version >= 501 )); then
    PROMPT_COMMAND=(__perilune_precmd "${PROMPT_COMMAND[@]}" "$__perilune_read_trap" __perilune_arm)
else
    PROMPT_COMMAND=$'__perilune_precmd\n'"${PROMPT_COMMAND-}"$'\n'"$__perilune_read_trap"$'\n__perilune_arm'
fi

__perilune_apply_env
function session { __perilune_present --say || return 1; "$__perilune_peri" "$@"; }
function with-secret { __perilune_present --say || return 1; "$__perilune_peri" with-secret "$@"; }

# The exec line that started this bash ran, and is over. The key comes from the session,
# never traced.
__perilune_take_key() {
    local xtrace=${-//[^x]/} key
    { set +x; } 2>/dev/null
    if [[ -z "${__perilune_mark_key-}" ]] && key=$("$__perilune_peri" mark-key 2>/dev/null) \
        && [[ -n "$key" ]]; then
        __perilune_mark_key=$key
        __perilune_keyed "D;0"
    fi
    [[ -z $xtrace ]] || set -x
}

if (( __perilune_again )); then
    __perilune_take_key
    # This prompt's commands ran without the plugin, so it does their part now. Commands
    # of yours may still follow the loader, so the prompt arms the trap as bash shows it.
    __perilune_precmd
    __perilune_new_line
    PS1='${__perilune_ps1}${__perilune_arming[__perilune_armed=1]-}'
    eval "$__perilune_read_trap"
else
    if (( __perilune_fetch )); then
        "$__perilune_peri" fetch
    fi
    "$__perilune_peri" doctor --brief
fi
unset __perilune_read_trap
