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

if status is-interactive; and set -q __ait_away
    function __ait_directory --on-event fish_prompt
        printf '\e]133;ait-dir;%s\a' (string replace -a '%' '%25' -- $PWD | string replace -a ';' '%3B')
    end
end

# With ssh_integration = true: see src/ssh.blood. Your own ssh goes before.
if status is-interactive; and set -q AIT_SSH; and test -x "$AIT_SSH"; and not functions -q ssh
    function ssh --wraps ssh
        if isatty stdin; and isatty stdout; and test -x "$AIT_SSH"
            "$AIT_SSH" --ssh $argv
            set -l code $status
            printf '\e]133;ait-home\a'
            return $code
        end
        command ssh $argv
    end
end
