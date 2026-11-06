# Perilune loads its zsh integration through this file, then hands control back to yours.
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
