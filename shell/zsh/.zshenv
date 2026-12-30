# Shell integration for zsh, loaded by ai-terminal through ZDOTDIR: puts your
# own ZDOTDIR back, reads your .zshenv, and adds the OSC 133 marks when the
# first prompt is drawn (after your .zshrc). See bash.sh.

if [[ -n ${AIT_ZDOTDIR+x} ]]; then
    export ZDOTDIR=$AIT_ZDOTDIR
    unset AIT_ZDOTDIR
else
    unset ZDOTDIR
fi
if [[ -r ${ZDOTDIR-$HOME}/.zshenv ]]; then
    source "${ZDOTDIR-$HOME}/.zshenv"
fi

if [[ -o interactive && -z ${__ait_loaded-} ]]; then
    __ait_loaded=1

    __ait_precmd() {
        local code=$?
        print -rn -- $'\e]133;D;'$code$'\a'
        if [[ -n ${__ait_away-} ]]; then
            local directory=${PWD//\%/%25}
            print -rn -- $'\e]133;ait-dir;'${directory//;/%3B}$'\a'
        fi
        if [[ $PS1 != *'133;B'* ]]; then
            PS1=$'%{\e]133;A\a%}'$PS1$'%{\e]133;B\a%}'
        fi
    }

    __ait_preexec() {
        local command=$1
        command=${command//\%/%25}
        command=${command//;/%3B}
        command=${command//$'\n'/%0A}
        command=${command//$'\t'/%09}
        command=${command//[[:cntrl:]]/}
        print -rn -- $'\e]133;C;cmdline='$command$'\a'
    }

    typeset -ga precmd_functions preexec_functions
    precmd_functions=(__ait_precmd $precmd_functions)
    preexec_functions+=(__ait_preexec)

    # With ssh_integration = true: see src/ssh.blood. A function in your .zshrc
    # takes its place.
    if [[ -x ${AIT_SSH-} ]]; then
        function ssh {
            if [[ -t 0 && -t 1 && -x $AIT_SSH ]]; then
                "$AIT_SSH" --ssh "$@"
                local code=$?
                print -rn -- $'\e]133;ait-home\a'
                return $code
            fi
            command ssh "$@"
        }
    fi
fi
