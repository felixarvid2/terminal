# Shell integration for bash, loaded by ai-terminal with --rcfile: your own
# ~/.bashrc first, then marks that tell the terminal where each command starts
# and ends and what its exit status was (OSC 133). Turn it off with
# shell_integration = false in ~/.config/ai-terminal-blood/config.toml.

if [[ -r ~/.bashrc ]]; then
    . ~/.bashrc
fi

# PS0 needs bash 4.4.
if [[ $- == *i* && -z ${__ait_loaded-} ]] && ((BASH_VERSINFO[0] * 100 + BASH_VERSINFO[1] >= 404)); then
    __ait_loaded=1

    __ait_precmd() {
        printf '\e]133;D;%s\a' "$?"
        if [[ -n ${__ait_away-} ]]; then
            local directory=${PWD//%/%25}
            printf '\e]133;ait-dir;%s\a' "${directory//;/%3B}"
        fi
        # \! and HISTCMD count differently in different versions of bash.
        __ait_last=$(HISTTIMEFORMAT='' builtin history 1)
    }

    # Last, because programs like starship set PS1 before every prompt.
    __ait_mark_prompt() {
        if [[ $PS1 != *'133;B'* ]]; then
            PS1='\[\e]133;A\a\]'$PS1'\[\e]133;B\a\]'
        fi
    }

    # Runs in a subshell, just before each command.
    __ait_preexec() {
        local entry command unsure=0
        entry=$(HISTTIMEFORMAT='' builtin history 1)
        if [[ $entry =~ ^[[:space:]]*[0-9]+\*?[[:space:]][[:space:]](.*)$ ]]; then
            command=${BASH_REMATCH[1]}
            # No new entry: the same command again, or one typed with a
            # leading space. The terminal tells them apart.
            [[ $entry != "${__ait_last-}" ]] || unsure=1
            command=${command//%/%25}
            command=${command//;/%3B}
            command=${command//$'\n'/%0A}
            command=${command//$'\t'/%09}
            command=${command//[[:cntrl:]]/}
            printf '\e]133;C;cmdline=%s;unsure=%s\a' "$command" "$unsure"
        else
            # No history at all: not something to show the agent.
            printf '\e]133;C;cmdline=;unsure=1\a'
        fi
    }

    PS0=${PS0-}'$(__ait_preexec)'
    if [[ $(declare -p PROMPT_COMMAND 2>/dev/null) == 'declare -a'* ]]; then
        PROMPT_COMMAND=(__ait_precmd "${PROMPT_COMMAND[@]}" __ait_mark_prompt)
    else
        PROMPT_COMMAND="__ait_precmd${PROMPT_COMMAND:+
$PROMPT_COMMAND}
__ait_mark_prompt"
    fi
    # With ssh_integration = true: see src/ssh.blood. Your own ssh goes before.
    if [[ -x ${AIT_SSH-} && $(type -t ssh) == file ]]; then
        function ssh {
            if [[ -t 0 && -t 1 && -x $AIT_SSH ]]; then
                "$AIT_SSH" --ssh "$@"
                local status_=$?
                printf '\e]133;ait-home\a'
                return "$status_"
            fi
            command ssh "$@"
        }
    fi
fi
