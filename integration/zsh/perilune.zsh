# Perilune shell integration for zsh. Sourced from Perilune's .zshenv inside sessions.

[[ -o interactive ]] || return
[[ -n "$PERILUNE_SESSION" ]] || return
(( ${+__perilune_loaded} )) && return
typeset -g __perilune_loaded=1
unset PERILUNE_ZSH_PLUGIN

if [[ -x "$PERILUNE_BIN" ]]; then
    typeset -g __perilune_peri="$PERILUNE_BIN"
elif (( $+commands[peri] )); then
    typeset -g __perilune_peri="$commands[peri]"
else
    return
fi

autoload -Uz add-zsh-hook add-zle-hook-widget
eval "$("$__perilune_peri" init zsh)"
typeset -g __perilune_status=0 __perilune_started=0 __perilune_duration=0 __perilune_ran=0
typeset -g __perilune_env_mtime="" __perilune_command=""
typeset -ga __perilune_env_keys=()
zmodload zsh/datetime 2>/dev/null
zmodload -F zsh/stat b:zstat 2>/dev/null

__perilune_urlencode() {
    local LC_ALL=C char out=""
    for (( i = 1; i <= ${#1}; i++ )); do
        char="${1[i]}"
        case "$char" in
            [a-zA-Z0-9.~_-]) out+="$char" ;;
            *) out+=$(printf '%%%02X' "'$char") ;;
        esac
    done
    print -rn -- "$out"
}

__perilune_render() {
    PROMPT="$("$__perilune_peri" prompt --shell zsh --status $__perilune_status \
        --duration $__perilune_duration --jobs ${#jobstates} --columns $COLUMNS)"
    RPROMPT="$("$__perilune_peri" prompt --shell zsh --right --status $__perilune_status \
        --duration $__perilune_duration --columns $COLUMNS)"
    PROMPT="%{$(print -n '\e]133;A\e\\')%}${PROMPT}%{$(print -n '\e]133;B\e\\')%}"
}

__perilune_precmd() {
    __perilune_status=$?
    if (( __perilune_ran )); then
        print -n "\e]133;D;${__perilune_status}\e\\"
        __perilune_duration=$(( (EPOCHREALTIME - __perilune_started) * 1000 ))
        __perilune_duration=${__perilune_duration%.*}
        __perilune_ran=0
        if (( __perilune_history )) && [[ "$__perilune_command" != " "* && -n "${__perilune_command// }" ]]; then
            "$__perilune_peri" history record --status $__perilune_status --duration $__perilune_duration \
                --cwd "$PWD" -- "$__perilune_command"
        fi
    else
        __perilune_duration=0
    fi
    print -n "\e]7;file://${HOST}$(__perilune_urlencode "$PWD")\e\\"
    __perilune_refresh_env
    __perilune_render
    ( "$__perilune_peri" prompt --refresh --notify $$ &>/dev/null & )
}

__perilune_preexec() {
    __perilune_started=$EPOCHREALTIME
    __perilune_ran=1
    __perilune_command="$1"
    print -n "\e]133;C;cmdline_url=$(__perilune_urlencode "$1")\e\\"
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
    eval "$("$__perilune_peri" env --shell zsh --applied "${__perilune_env_keys[@]}")"
}

__perilune_chpwd() {
    ( "$__perilune_peri" dir add -- "$PWD" &>/dev/null & )
    __perilune_apply_env
}

zshaddhistory() {
    (( __perilune_history )) || return 0
    [[ "$1" == " "* ]] && return 1
    "$__perilune_peri" history check -- "${1%$'\n'}"
}

trust() { "$__perilune_peri" trust "$@" && __perilune_apply_env }
forget-last() { "$__perilune_peri" history forget-last }

z() {
    local target
    target=$("$__perilune_peri" z "$@") && cd -- "$target"
}

__perilune_files_widget() {
    local choice
    choice=$("$__perilune_peri" pick files --query "${LBUFFER##* }") && LBUFFER="${LBUFFER% *} ${(q)choice}"
    zle reset-prompt
}

__perilune_dirs_widget() {
    local choice
    choice=$("$__perilune_peri" pick dirs) && cd -- "$choice" && __perilune_render
    zle reset-prompt
}

__perilune_history_widget() {
    local choice
    choice=$("$__perilune_peri" pick history --query "$BUFFER") && BUFFER="$choice" && CURSOR=${#BUFFER}
    zle reset-prompt
}

__perilune_line_finish() {
    (( __perilune_transient )) || return
    PROMPT="%{$(print -n '\e]133;A\e\\')%}$("$__perilune_peri" prompt --shell zsh --final --status $__perilune_status)%{$(print -n '\e]133;B\e\\')%}"
    RPROMPT=""
    zle reset-prompt
}
add-zle-hook-widget zle-line-finish __perilune_line_finish

typeset -g __perilune_risky='(^|[[:space:];|&(])(sudo|doas|rm|mv|cp|chmod|chown|dd|mkfs[^[:space:]]*|newfs[^[:space:]]*|diskutil|find|truncate|git|curl|wget|fetch|https?|xhs?|aria2c|source|eval|sh|bash|zsh)([[:space:]]|$)|>'

# zsh has no expanded-token view of the line, so words are checked as written.
__perilune_accept_line() {
    if (( __perilune_safety )) && [[ "$BUFFER" =~ $__perilune_risky ]]; then
        local output
        output=$("$__perilune_peri" check --unexpanded --line "$BUFFER")
        case $? in
            0) ;;
            3) BUFFER="trash -- ${(j: :)${(q)${(0)output}}}" ;;
            *) zle reset-prompt; return ;;
        esac
    fi
    zle .accept-line
}
zle -N accept-line __perilune_accept_line
trash() { "$__perilune_peri" trash "$@" }

zle -N __perilune_files_widget
zle -N __perilune_dirs_widget
zle -N __perilune_history_widget
bindkey '^R' __perilune_history_widget
bindkey '^T' __perilune_files_widget
bindkey '\ec' __perilune_dirs_widget

add-zsh-hook precmd __perilune_precmd
add-zsh-hook preexec __perilune_preexec
add-zsh-hook chpwd __perilune_chpwd

__perilune_apply_env
session() { "$__perilune_peri" "$@" }
with-secret() { "$__perilune_peri" with-secret "$@" }
"$__perilune_peri" doctor --brief
