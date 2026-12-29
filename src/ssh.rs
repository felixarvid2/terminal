//! Shells on other computers. With `ssh_integration` the shell's `ssh` goes
//! through `ai-terminal --ssh`, which becomes ssh itself with a command for
//! the server: it starts the user's shell there with the same marks as here
//! (shell/). The scripts are in that command, and no files are left behind.
//!
//! What the server is called is read from ssh's own arguments, so that is
//! known without all this too.

use std::{
    io::IsTerminal,
    os::unix::process::CommandExt,
    process::{Command, exit},
};

use crate::shell::{BASH, FISH, ZSH};

/// Before the scripts, that ssh's arguments can be told from the user's own.
const OURS: &str = "exec sh -c 'AIT=1;";
/// ssh's options that take a value, as in its manual.
const WITH_VALUE: &str = "BbcDEeFIiJLlmOoPpQRSWw";
/// Where a tab is to start: the directory on the server.
pub const DIRECTORY: &str = "AIT_SSH_DIRECTORY";

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub options: Vec<String>,
    /// As it was typed: user@host, or a name from ~/.ssh/config.
    pub server: String,
    /// Empty: a shell.
    command: Vec<String>,
}

impl Call {
    /// What follows "ssh".
    pub fn parse(args: &[String]) -> Option<Self> {
        let (mut options, mut server, mut i) = (Vec::new(), None, 0);
        while let Some(arg) = args.get(i) {
            i += 1;
            if arg == "--" {
                server = server.or_else(|| args.get(i).cloned().inspect(|_| i += 1));
                break;
            }
            let Some(letters) = arg.strip_prefix('-').filter(|l| !l.is_empty()) else {
                // Options may follow the server too, but nothing follows a command.
                if server.is_some() {
                    i -= 1;
                    break;
                }
                server = Some(arg.clone());
                continue;
            };
            options.push(arg.clone());
            // -vp 22 or -vp22
            if let Some(at) = letters.find(|c| WITH_VALUE.contains(c)) && at + 1 == letters.len() {
                options.push(args.get(i)?.clone());
                i += 1;
            }
        }
        let command = args.get(i..).unwrap_or_default().to_vec();
        let ours = command.len() == 1 && command[0].starts_with(OURS);
        if ours && options.first().is_some_and(|o| o == "-t") {
            options.remove(0);
        }
        Some(Self { options, server: server.filter(|s| !s.is_empty())?, command: if ours { Vec::new() } else { command } })
    }

    /// Of the process, if it is ssh with a shell on the other side.
    pub fn of(pid: i32) -> Option<Self> {
        let line = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
        let args: Vec<String> = line.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
        let args = &args[..args.len().saturating_sub(1)];
        (args.first()?.rsplit('/').next() == Some("ssh")).then(|| Self::parse(&args[1..])).flatten().filter(Self::is_a_shell)
    }

    /// Letters of options without a value.
    fn has(&self, letters: &str) -> bool {
        let mut value = false;
        self.options.iter().any(|o| {
            if std::mem::take(&mut value) {
                return false;
            }
            let o = &o[1..];
            let end = o.find(|c| WITH_VALUE.contains(c)).unwrap_or(o.len());
            value = end + 1 == o.len();
            o[..end].contains(|c| letters.contains(c))
        })
    }

    fn is_a_shell(&self) -> bool {
        let other = |o: &String| matches!(o.as_bytes(), [b'-', b'O' | b'Q' | b'W', ..]);
        self.command.is_empty() && !self.has("NfGnTsV") && !self.options.iter().any(other)
    }

    /// Where it says what the user would call it: without ssh:// and the port.
    pub fn name(&self) -> &str {
        match self.server.strip_prefix("ssh://") {
            Some(s) => s.trim_end_matches('/').rsplit_once(':').map_or(s.trim_end_matches('/'), |(s, _)| s),
            None => &self.server,
        }
    }

    /// The same server once more.
    pub fn again(&self) -> Vec<String> {
        self.options.iter().cloned().chain(["--".into(), self.server.clone()]).collect()
    }
}

/// `ai-terminal --ssh ...`: ssh, with our command for the server if there is
/// to be a shell and nothing says that it is something else than a computer
/// with one.
pub fn run(args: &[String]) -> ! {
    let mut ssh = Command::new("ssh");
    let call = Call::parse(args).filter(|c| c.is_a_shell() && !c.name().starts_with("git@"));
    let on_a_terminal = std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    match call.filter(|c| on_a_terminal && has_a_shell(c)) {
        Some(call) => {
            let directory = std::env::var(DIRECTORY).ok();
            ssh.env_remove(DIRECTORY).arg("-t").args(call.again()).arg(command(call.name(), directory.as_deref()));
        }
        None => drop(ssh.args(args)),
    }
    let problem = ssh.exec();
    eprintln!("ssh: {problem}");
    exit(127)
}

/// The user's settings for the server may have a command of their own.
fn has_a_shell(call: &Call) -> bool {
    let Ok(said) = Command::new("ssh").arg("-G").args(call.again()).output() else { return false };
    let said = String::from_utf8_lossy(&said.stdout).to_lowercase();
    let is = |key: &str, usual: &[&str]| said.lines().filter_map(|l| l.split_once(' ')).filter(|(k, _)| *k == key).all(|(_, v)| usual.contains(&v));
    is("remotecommand", &["none"]) && is("sessiontype", &["default"]) && is("requesttty", &["auto", "yes", "force", "true"])
}

/// In single quotes, for sh.
pub fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// For the marks: see marks.rs.
fn encoded(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect::<String>().replace('%', "%25").replace(';', "%3B")
}

/// Without comments and indentation.
fn short(script: &str) -> String {
    script.lines().map(str::trim_start).filter(|l| !l.is_empty() && !l.starts_with('#')).map(|l| format!("{l}\n")).collect()
}

/// What the server is to run. It is read first by the user's shell there,
/// whichever that is, and so it has nothing that they read differently.
pub fn command(server: &str, directory: Option<&str>) -> String {
    let script = script(server, directory);
    let mut safe = String::with_capacity(script.len() * 3 / 2);
    for c in script.chars() {
        match c {
            '\'' | '"' | '$' | '`' | '\\' | '!' | '%' | '\n' => safe += &format!("\\0{:03o}", c as u32),
            c => safe.push(c),
        }
    }
    format!("{OURS} eval \"$(printf %b \"{safe}\")\"'")
}

fn script(server: &str, directory: Option<&str>) -> String {
    let start = directory.map_or(String::new(), |d| format!("cd {} 2>/dev/null\n", quoted(d)));
    // As a login shell, which --rcfile does not make it.
    let own = BASH.split_once("# PS0 needs").map_or(BASH, |(_, rest)| rest);
    let own = own.split_once('\n').map_or(own, |(_, rest)| rest);
    let bash = format!(
        "exec 9<&-\n__ait_away=1\nif [ -r /etc/profile ]; then . /etc/profile; fi\n\
         for __ait_f in ~/.bash_profile ~/.bash_login ~/.profile; do\nif [ -r \"$__ait_f\" ]; then . \"$__ait_f\"; break; fi\ndone\nunset __ait_f\n{}",
        short(own)
    );
    // zsh takes its files from a directory: it is gone as soon as it is read.
    let zsh = format!("rm -f \"$AIT_DIR/.zshenv\"\nrmdir \"$AIT_DIR\"\nunset AIT_DIR\n__ait_away=1\n{}", short(ZSH));
    let fish = quoted(&format!("set -g __ait_away 1\n{}", short(FISH)));
    let server = quoted(&encoded(server));
    // ssh does not show the message of the day when it is given a command.
    format!(
        r#"s=${{SHELL:-/bin/sh}}
n=${{s##*/}}
export COLORTERM=truecolor
[ -e ~/.hushlogin ] || cat /run/motd.dynamic /etc/motd 2>/dev/null
{start}here() {{ printf '\033]133;ait-server;server=%s;shell=%s\007' {server} "$n"; }}
case $n in
bash) here
exec 9<<'AIT_END'
{bash}AIT_END
exec "$s" --rcfile /dev/fd/9 -i;;
zsh) if AIT_DIR=$(mktemp -d); then
cat > "$AIT_DIR/.zshenv" <<'AIT_END'
{zsh}AIT_END
if [ -n "${{ZDOTDIR+x}}" ]; then export AIT_ZDOTDIR="$ZDOTDIR"; fi
export AIT_DIR ZDOTDIR="$AIT_DIR"
here
exec "$s" -l
fi;;
fish) here
exec "$s" -l -C {fish};;
esac
exec "$s" -l
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(line: &str) -> Option<Call> {
        Call::parse(&line.split(' ').filter(|a| !a.is_empty()).map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn what_is_asked_of_ssh() {
        let c = call("-vp 22 -i key felix@web1 -A").unwrap();
        assert_eq!((c.name(), c.is_a_shell()), ("felix@web1", true));
        assert_eq!(c.again().join(" "), "-vp 22 -i key -A -- felix@web1");
        assert_eq!(call("ssh://felix@web1:2222/").unwrap().name(), "felix@web1");
        assert_eq!(call("-p2222 web1").unwrap().options, ["-p2222"]);
        for other in ["web1 ls -la", "-N -L 80:a:80 web1", "-fN web1", "-W a:22 web1", "web1 -T", "-O exit web1", "-vN web1"] {
            assert!(!call(other).unwrap().is_a_shell(), "{other}");
        }
        // Letters in values are no options.
        assert!(call("-l TNf -o Nf=x -pN web1").unwrap().is_a_shell());
        assert!(call("-- web1").unwrap().is_a_shell());
        for nothing in ["", "-V", "-p", "-p 22"] {
            assert_eq!(call(nothing), None, "{nothing}");
        }
        // What we have added is not the user's.
        let mut args = c.again();
        args.insert(0, "-t".into());
        args.push(command("web1", None));
        assert_eq!(Call::parse(&args), Some(c));
    }

    #[test]
    fn every_shell_can_read_the_command() {
        let c = command("we'b\u{1b}1;", Some("/tmp/a'b $(x)"));
        let inside = c.strip_prefix(OURS).unwrap().strip_suffix('\'').unwrap();
        assert!(!inside.contains(['\'', '!', '\n', '`']), "{c}");
        assert!(c.len() < 16 * 1024, "{}", c.len());
        assert!(script("a", None).contains("__ait_precmd() {") && !script("a", None).contains("~/.bashrc"));
    }
}
