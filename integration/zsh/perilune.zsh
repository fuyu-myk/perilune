# Perilune shell integration for zsh. Sourced from Perilune's .zshenv inside sessions.

[[ -o interactive ]] || return
[[ -n "$PERILUNE_SESSION" ]] || return
(( ${+__perilune_loaded} )) && return
# Only the session's own shell loads this, or a zsh exec puts in its place under the same
# pid; any other zsh, one started inside included, goes on as plain zsh.
if [[ -n "${PERILUNE_SHELL_PID-}" ]]; then
    [[ "$PERILUNE_SHELL_PID" == $$ ]] || return
    typeset -g __perilune_again=1
else
    export PERILUNE_SHELL_PID=$$
    typeset -g __perilune_again=0
fi
typeset -g __perilune_loaded=1 __perilune_plugin_file="${(%):-%x}"
unset PERILUNE_ZSH_PLUGIN

if [[ -x "$PERILUNE_BIN" ]]; then
    typeset -g __perilune_peri="$PERILUNE_BIN"
elif (( $+commands[peri] )); then
    typeset -g __perilune_peri="$commands[peri]"
else
    return
fi

# The app can be moved, replaced or deleted while its shells run. Without peri the shell
# goes on as plain zsh. It says so before the next prompt, where nothing paints over
# it, and again for each command you type that needs peri.
__perilune_present() {
    [[ -x "$__perilune_peri" ]] && return 0
    [[ "$1" == --say ]] && __perilune_say_gone
    return 1
}

__perilune_say_gone() {
    print -ru2 -- "perilune: $__perilune_peri is gone, so Perilune's prompt, checks and history are off in this shell"
}

typeset -g __perilune_said_gone=0
__perilune_notice_gone() {
    if __perilune_present; then
        __perilune_said_gone=0
    elif (( ! __perilune_said_gone )); then
        __perilune_said_gone=1
        __perilune_say_gone
    fi
}

autoload -Uz add-zsh-hook add-zle-hook-widget
eval "$("$__perilune_peri" init zsh)"
typeset -g __perilune_status=0 __perilune_started=0 __perilune_duration=0 __perilune_ran=0
typeset -g __perilune_prompted=0
typeset -g __perilune_env_mtime="" __perilune_command=""
typeset -ga __perilune_env_keys=()
zmodload zsh/datetime 2>/dev/null
zmodload -F zsh/stat b:zstat 2>/dev/null

# Slashes stay, as a file URL's path needs them.
__perilune_urlencode() {
    local LC_ALL=C char out=""
    for (( i = 1; i <= ${#1}; i++ )); do
        char="${1[i]}"
        case "$char" in
            [a-zA-Z0-9./~_-]) out+="$char" ;;
            *) out+=$(printf '%%%02X' "'$char") ;;
        esac
    done
    print -rn -- "$out"
}

# The prompt text sits in parameters that PROMPT refers to, because with prompt_subst
# zsh would run a `$(...)` hidden in a directory or branch name if it were inlined.
typeset -g __perilune_ps1="" __perilune_rps1=""
typeset -g __perilune_mark_start="%{$(print -n '\e]133;A\e\\')%}" __perilune_mark_end="%{$(print -n '\e]133;B\e\\')%}"

__perilune_use_prompt() {
    setopt prompt_subst
    PROMPT='${__perilune_ps1}'
    RPROMPT='${__perilune_rps1}'
}

__perilune_render() {
    if ! __perilune_present; then
        __perilune_ps1="${__perilune_mark_start}%~ ❯ ${__perilune_mark_end}"
        __perilune_rps1=""
        __perilune_use_prompt
        return
    fi
    __perilune_ps1="${__perilune_mark_start}$("$__perilune_peri" prompt --shell zsh --status $__perilune_status \
        --duration $__perilune_duration --jobs ${#jobstates} --columns $COLUMNS)${__perilune_mark_end}"
    __perilune_rps1="$("$__perilune_peri" prompt --shell zsh --right --status $__perilune_status \
        --duration $__perilune_duration --jobs ${#jobstates} --columns $COLUMNS)"
    __perilune_use_prompt
}

# Prints a command's start or end with the key, never traced, as tracing would show it.
__perilune_keyed() {
    setopt localoptions noxtrace
    print -n "\e]133;$1${__perilune_mark_key:+;perilune_key=$__perilune_mark_key}\e\\"
}

# A zsh exec put in place of the session's shell starts without the key, so asks the
# session for it, quietly going on without when it cannot, and ends the exec line, which
# ran. Untraced throughout, as a zsh started with -x traces this file.
(( __perilune_again )) && () {
    setopt localoptions noxtrace
    [[ -z "${__perilune_mark_key-}" ]] || return 0
    local key
    key=$("$__perilune_peri" mark-key 2>/dev/null) && [[ -n "$key" ]] || return 0
    typeset -g __perilune_mark_key="$key"
    __perilune_keyed "D;0"
}

# Whether a command line replaces the shell with a zsh that reads its startup files: exec
# given one, as typed or as an alias expands, or oh-my-zsh's reload.
__perilune_execs_zsh() {
    setopt localoptions extendedglob
    local -a words=(${(z)1})
    [[ ${words[1]} == omz && ${words[2]} == reload ]] && return 0
    local i=1 previous=";"
    while (( i <= $#words )); do
        if [[ ${words[i]} == exec && $previous == (\;|\&\&|\|\||\||\&|\(|\{|then|else|do|builtin) ]]; then
            (( i++ ))
            # Options, the name -a gives, and redirections with their targets.
            while [[ ${words[i]} == (-*|[0-9]#[\<\>]*|\{*\}[\<\>]*|[\<\>\&]*) ]]; do
                [[ ${words[i]} == (-[[:alpha:]]#a[[:alpha:]]#|[0-9]#[\<\>]*|\{*\}[\<\>]*|[\<\>\&]*) ]] && (( i++ ))
                (( i++ ))
            done
            if [[ ${(Q)words[i]} == (*/|)-#zsh || ${words[i]} == *SHELL* ]]; then
                (( ${words[(I)(-[[:alpha:]]#f[[:alpha:]]#|--no-rcs|--norcs)]} > i )) && return 1
                return 0
            fi
        fi
        previous=${words[i]}
        (( i++ ))
    done
    return 1
}

# For the line about to run, ZDOTDIR leads a zsh exec starts to Perilune's .zshenv, which
# puts it back and loads this plugin; the next prompt puts it back should none start.
typeset -g __perilune_exec_ready=0 __perilune_exec_zdotdir="" __perilune_exec_zdotdir_type=""
__perilune_ready_exec() {
    __perilune_exec_ready=1
    __perilune_exec_zdotdir="${ZDOTDIR-}" __perilune_exec_zdotdir_type="${(t)ZDOTDIR}"
    export PERILUNE_ZDOTDIR="${ZDOTDIR-}" PERILUNE_ZSH_PLUGIN="$__perilune_plugin_file"
    export ZDOTDIR="${__perilune_plugin_file:h}"
}

__perilune_unready_exec() {
    (( __perilune_exec_ready )) || return 0
    __perilune_exec_ready=0
    unset PERILUNE_ZDOTDIR PERILUNE_ZSH_PLUGIN
    if [[ -z "$__perilune_exec_zdotdir_type" ]]; then
        unset ZDOTDIR
    else
        ZDOTDIR="$__perilune_exec_zdotdir"
        [[ "$__perilune_exec_zdotdir_type" == *export* ]] || typeset +x ZDOTDIR
    fi
}

__perilune_precmd() {
    __perilune_status=$?
    __perilune_unready_exec
    # Before the first prompt, the status is how the startup files ended, not a command of
    # yours: macOS's /etc/zshrc, for one, ends in a test that fails outside Terminal.app.
    if (( ! __perilune_prompted )); then
        __perilune_prompted=1
        __perilune_status=0
    fi
    if (( __perilune_ran )); then
        __perilune_keyed "D;${__perilune_status}"
        __perilune_duration=$(( (EPOCHREALTIME - __perilune_started) * 1000 ))
        __perilune_duration=${__perilune_duration%.*}
        __perilune_ran=0
        if (( __perilune_history )) && __perilune_present && [[ "$__perilune_command" != " "* && -n "${__perilune_command// }" ]]; then
            print -rn -- "$__perilune_command" | "$__perilune_peri" history record \
                --status $__perilune_status --duration $__perilune_duration --cwd "$PWD"
        fi
        if __perilune_wants_hook postexec; then
            ( print -rn -- "$__perilune_command" | "$__perilune_peri" hook postexec --cwd "$PWD" \
                --status $__perilune_status --duration $__perilune_duration &>/dev/null & )
        fi
    else
        __perilune_duration=0
    fi
    print -n "\e]7;file://${HOST}$(__perilune_urlencode "$PWD")\e\\"
    __perilune_notice_gone
    __perilune_refresh_env
    __perilune_render
    __perilune_present && ( "$__perilune_peri" prompt --refresh --notify $$ &>/dev/null & )
    if __perilune_wants_hook prompt; then
        ( "$__perilune_peri" hook prompt --cwd "$PWD" --status $__perilune_status </dev/null &>/dev/null & )
    fi
}

# Plugins hear about the shell only for events one of them asked for: a marker file per
# event, tested without starting a process. Hooks run in the background, so a slow
# plugin never holds up the prompt.
__perilune_wants_hook() {
    __perilune_present && [[ -n "$__perilune_hooks" && -e "$__perilune_hooks/$1" ]]
}

__perilune_preexec() {
    __perilune_started=$EPOCHREALTIME
    __perilune_ran=1
    __perilune_command="$1"
    __perilune_keyed "C;cmdline_url=$(__perilune_urlencode "$1")"
    __perilune_execs_zsh "$3" && __perilune_ready_exec
    if __perilune_wants_hook preexec; then
        ( print -rn -- "$1" | "$__perilune_peri" hook preexec --cwd "$PWD" &>/dev/null & )
    fi
}

TRAPUSR1() {
    __perilune_render
    zle && zle reset-prompt
}

__perilune_refresh_env() {
    [[ -n "$PERILUNE_ENV_FILE" && -f "$PERILUNE_ENV_FILE" ]] || return
    local mtime
    mtime=$(zstat +mtime -- "$PERILUNE_ENV_FILE" 2>/dev/null) || return
    [[ "$mtime" == "$__perilune_env_mtime" ]] && return
    __perilune_env_mtime=$mtime
    local pair key
    for pair in ${(0)"$(<$PERILUNE_ENV_FILE)"}; do
        key=${pair%%=*}
        case "$key" in
            SSH_AUTH_SOCK|SSH_CONNECTION|SSH_CLIENT|SSH_TTY|DISPLAY|WAYLAND_DISPLAY|COLORTERM|TERM_PROGRAM|TERM_PROGRAM_VERSION)
                export "$key=${pair#*=}" ;;
        esac
    done
}

__perilune_apply_env() {
    __perilune_present || return
    eval "$("$__perilune_peri" env --shell zsh --applied "${__perilune_env_keys[@]}")"
}

__perilune_chpwd() {
    __perilune_present || return
    ( "$__perilune_peri" dir add -- "$PWD" &>/dev/null & )
    if __perilune_wants_hook chdir; then
        ( "$__perilune_peri" hook chdir --cwd "$PWD" </dev/null &>/dev/null & )
    fi
    __perilune_apply_env
}

# History: secret-looking commands never reach zsh's history or Perilune's store, so
# without peri to tell them apart nothing is kept.
zshaddhistory() {
    (( __perilune_history )) || return 0
    [[ "$1" == " "* ]] && return 1
    __perilune_present || return 1
    print -rn -- "${1%$'\n'}" | "$__perilune_peri" history check
}

trust() { __perilune_present --say || return 1; "$__perilune_peri" trust "$@" && __perilune_apply_env }
forget-last() { __perilune_present --say || return 1; "$__perilune_peri" history forget-last }

z() {
    __perilune_present --say || return 1
    local target
    target=$("$__perilune_peri" z "$@") && cd -- "$target"
}

__perilune_files_widget() {
    __perilune_present || return 0
    local choice
    choice=$("$__perilune_peri" pick files --query "${LBUFFER##* }") && LBUFFER="${LBUFFER% *} ${(q)choice}"
    zle reset-prompt
}

__perilune_dirs_widget() {
    __perilune_present || return 0
    local choice
    choice=$("$__perilune_peri" pick dirs) && cd -- "$choice" && __perilune_render
    zle reset-prompt
}

__perilune_history_widget() {
    __perilune_present || return 0
    local choice
    choice=$("$__perilune_peri" pick history --query "$BUFFER") && BUFFER="$choice" && CURSOR=${#BUFFER}
    zle reset-prompt
}

__perilune_line_finish() {
    # zsh skips the zle-line-finish hooks after one that fails, such as other plugins'.
    (( __perilune_transient )) && __perilune_present || return 0
    __perilune_ps1="${__perilune_mark_start}$("$__perilune_peri" prompt --shell zsh --final --status $__perilune_status)${__perilune_mark_end}"
    __perilune_rps1=""
    zle reset-prompt
}
add-zle-hook-widget zle-line-finish __perilune_line_finish

# Deliberately loose: the names may appear anywhere, after quotes and backslashes are
# removed, so only harmless lines skip the check. Perilune parses the real command.
typeset -g __perilune_risky='(rm|mv|cp|chmod|chown|dd|mkfs|newfs|diskutil|find|truncate|unlink|shred|rsync|git|curl|wget|fetch|http|xh|aria2c|source|eval|sh|sudo|doas|>)'

# zsh has no expanded-token view of the line, so words are checked as written.
__perilune_accept_line() {
    local probe="${BUFFER//[\\\"\']/}"
    if (( __perilune_safety )) && __perilune_present && [[ "$probe" =~ $__perilune_risky ]]; then
        local output
        output=$(print -rn -- "$BUFFER" | "$__perilune_peri" check --stdin --unexpanded)
        case $? in
            0) ;;
            3) BUFFER="trash -- ${(j: :)${(q)${(0)output}}}" ;;
            *) zle reset-prompt; return ;;
        esac
    fi
    zle .accept-line
}
zle -N accept-line __perilune_accept_line
trash() { __perilune_present --say || return 1; "$__perilune_peri" trash "$@" }

zle -N __perilune_files_widget
zle -N __perilune_dirs_widget
zle -N __perilune_history_widget
bindkey '^R' __perilune_history_widget
bindkey '^T' __perilune_files_widget
bindkey '\ec' __perilune_dirs_widget

# The files sidebar asks for a cd with Ctrl-Alt-Shift-F12, which no keyboard sends by
# accident. The folder waits in a private file; the typed line is left as it was.
__perilune_cd_widget() {
    __perilune_present || return 0
    local dir
    dir="$("$__perilune_peri" files take-cd $$ 2>/dev/null)" || return 0
    [[ -n "$dir" ]] || return 0
    builtin cd -- "$dir" || return 0
    print -n "\e]7;file://${HOST}$(__perilune_urlencode "$PWD")\e\\"
    __perilune_render
    zle reset-prompt
}
zle -N __perilune_cd_widget
for __perilune_keymap in emacs viins vicmd; do
    bindkey -M $__perilune_keymap '\e[24;8~' __perilune_cd_widget
done
unset __perilune_keymap

# Completions need compdef, which exists only once .zshrc has run compinit.
__perilune_completions() {
    add-zsh-hook -d precmd __perilune_completions
    (( $+functions[compdef] )) && eval "$("$__perilune_peri" completions zsh)"
}

add-zsh-hook precmd __perilune_completions
add-zsh-hook precmd __perilune_precmd
add-zsh-hook preexec __perilune_preexec
add-zsh-hook chpwd __perilune_chpwd

__perilune_apply_env
session() { __perilune_present --say || return 1; "$__perilune_peri" "$@" }
with-secret() { __perilune_present --say || return 1; "$__perilune_peri" with-secret "$@" }
if (( __perilune_fetch && ! __perilune_again )); then
    "$__perilune_peri" fetch
fi
(( __perilune_again )) || "$__perilune_peri" doctor --brief
