# Shell integration for fish, loaded by ai-terminal with --init-command after
# your own config.fish. fish 4 writes the OSC 133 marks itself. See bash.sh.

if status is-interactive; and not set -q __ait_loaded; and string match -qr '^3\.' -- $version
    set -g __ait_loaded 1

    function __ait_preexec --on-event fish_preexec
        set -l command (string replace -a '%' '%25' -- $argv[1] | string replace -a ';' '%3B' | string replace -a \t '%09' | string join '%0A')
        printf '\e]133;C;cmdline=%s\a' "$command"
    end

    function __ait_postexec --on-event fish_postexec
        printf '\e]133;D;%s\a' $status
    end

    function __ait_prompt --on-event fish_prompt
        printf '\e]133;A\a'
    end
end
