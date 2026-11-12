# Perilune loads its zsh integration through this file, then hands control back to yours.

# The key the plugin marks commands with stays in this shell; nothing it starts sees it.
# Tracing stays off wherever the key is, as it would show it.
if [[ -n "${PERILUNE_MARK_KEY+set}" ]]; then
    () {
        setopt localoptions noxtrace
        typeset -g __perilune_mark_key="$PERILUNE_MARK_KEY"
        unset PERILUNE_MARK_KEY
    }
fi

if [[ -n "${PERILUNE_ZDOTDIR+set}" ]]; then
    if [[ -n "$PERILUNE_ZDOTDIR" ]]; then
        export ZDOTDIR="$PERILUNE_ZDOTDIR"
    else
        unset ZDOTDIR
    fi
    unset PERILUNE_ZDOTDIR
fi
[[ -f "${ZDOTDIR:-$HOME}/.zshenv" ]] && source "${ZDOTDIR:-$HOME}/.zshenv"
if [[ -o interactive && -n "$PERILUNE_ZSH_PLUGIN" ]]; then
    source "$PERILUNE_ZSH_PLUGIN"
fi
