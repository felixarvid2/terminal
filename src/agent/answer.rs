//! The agent's answers: the part of Markdown they use, the commands they
//! suggest, and what to warn about before one of them is run.

use std::sync::LazyLock;

use regex::Regex;

use crate::words::tr;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Span {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    Text(Vec<Span>),
    Heading(Vec<Span>),
    Item { depth: usize, marker: String, spans: Vec<Span> },
    /// `command`: something to type in a shell, rather than a file or output.
    Code { text: String, command: bool },
}

/// The blocks of an answer, which may still be arriving.
pub fn parse(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph = String::new();
    let mut lines = text.lines();
    let flush = |paragraph: &mut String, blocks: &mut Vec<Block>| {
        if !paragraph.is_empty() {
            blocks.push(Block::Text(spans(paragraph)));
            paragraph.clear();
        }
    };
    while let Some(line) = lines.next() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if let Some(fence) = ["```", "~~~"].into_iter().find(|f| trimmed.starts_with(f)) {
            flush(&mut paragraph, &mut blocks);
            let lang = trimmed.trim_start_matches(&fence[..1]).trim().to_lowercase();
            let mut code = Vec::new();
            for line in lines.by_ref() {
                if line.trim_start().starts_with(fence) {
                    break;
                }
                // The block's own indentation (in a list) is not the code's.
                let own = line.len() - line.trim_start().len();
                code.push(line.get(indent.min(own)..).unwrap_or(line));
            }
            blocks.push(code_block(&lang, &code));
        } else if trimmed.is_empty() {
            flush(&mut paragraph, &mut blocks);
        } else if let Some(rest) = heading(trimmed) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Heading(spans(rest)));
        } else if let Some((marker, rest)) = item(trimmed) {
            flush(&mut paragraph, &mut blocks);
            blocks.push(Block::Item { depth: indent / 2, marker, spans: spans(rest) });
        } else if let (true, 1.., Some(Block::Item { spans: s, .. })) = (paragraph.is_empty(), indent, blocks.last_mut()) {
            // The next line of a list item.
            s.push(Span { text: " ".into(), ..Default::default() });
            s.extend(spans(trimmed));
        } else {
            if !paragraph.is_empty() {
                paragraph.push(' ');
            }
            paragraph.push_str(trimmed.trim_end());
        }
    }
    flush(&mut paragraph, &mut blocks);
    blocks
}

fn heading(line: &str) -> Option<&str> {
    let rest = line.trim_start_matches('#');
    let level = line.len() - rest.len();
    ((1..=6).contains(&level) && rest.starts_with(' ')).then(|| rest.trim())
}

fn item(line: &str) -> Option<(String, &str)> {
    for bullet in ["- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(bullet) {
            return Some(("•".into(), rest));
        }
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    let rest = line.get(digits..)?.strip_prefix(". ")?;
    (1..=3).contains(&digits).then(|| (format!("{}.", &line[..digits]), rest))
}

fn code_block(lang: &str, lines: &[&str]) -> Block {
    let shell = matches!(lang, "sh" | "bash" | "shell" | "zsh" | "fish" | "console" | "shell-session" | "terminal");
    // A transcript: the commands are the lines with a prompt, and the rest
    // is their output.
    let prompted: Vec<&str> =
        lines.iter().filter_map(|l| l.strip_prefix("$ ").or_else(|| l.strip_prefix("# ").filter(|_| lang == "console"))).collect();
    if (shell || lang.is_empty()) && lines.first().is_some_and(|l| l.starts_with("$ ")) {
        return Block::Code { text: prompted.join("\n"), command: true };
    }
    Block::Code { text: lines.join("\n").trim_matches('\n').to_string(), command: shell }
}

/// **bold**, *italic*, `code` and [text](address).
fn spans(text: &str) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let mut plain = Span::default();
    let mut rest = text;
    let mut previous = ' ';
    while let Some(c) = rest.chars().next() {
        let push = |plain: &mut Span, out: &mut Vec<Span>| {
            if !plain.text.is_empty() {
                out.push(plain.clone());
                plain.text.clear();
            }
        };
        if c == '`' {
            let ticks = rest.len() - rest.trim_start_matches('`').len();
            if let Some(end) = rest[ticks..].find(&rest[..ticks]) {
                push(&mut plain, &mut out);
                let code = &rest[ticks..ticks + end];
                out.push(Span { text: code.to_string(), code: true, ..plain.clone() });
                rest = &rest[2 * ticks + end..];
                previous = '`';
                continue;
            }
        }
        if let Some(after) = rest.strip_prefix("**")
            && (plain.bold || after.contains("**"))
        {
            push(&mut plain, &mut out);
            plain.bold = !plain.bold;
            rest = after;
            previous = '*';
            continue;
        }
        // Not in the middle of a word or before a space: 2 * 3, *.rs
        if c == '*' && !rest.starts_with("**") {
            let after = &rest[1..];
            let opens = !plain.italic
                && !previous.is_alphanumeric()
                && after.starts_with(char::is_alphanumeric)
                && after.contains('*');
            if opens || (plain.italic && !previous.is_whitespace()) {
                push(&mut plain, &mut out);
                plain.italic = !plain.italic;
                rest = after;
                previous = '*';
                continue;
            }
        }
        if c == '['
            && let Some(mid) = rest.find("](")
            && let Some(end) = rest[mid..].find(')')
            && !rest[1..mid].contains('[')
        {
            // The address is shown, never hidden behind the text.
            let (label, address) = (&rest[1..mid], &rest[mid + 2..mid + end]);
            plain.text.push_str(label);
            if label != address {
                plain.text.push_str(&format!(" ({address})"));
            }
            rest = &rest[mid + end + 1..];
            previous = ')';
            continue;
        }
        plain.text.push(c);
        previous = c;
        rest = &rest[c.len_utf8()..];
    }
    if !plain.text.is_empty() {
        out.push(plain);
    }
    out
}

/// A command as it may be written at the prompt: without control characters,
/// which could press Enter or end the paste, and without characters that make
/// it look like something else than it is.
pub fn clean(command: &str) -> String {
    let seen: String = command.chars().filter(|c| (!c.is_control() || matches!(c, '\n' | '\t')) && !invisible(*c)).collect();
    seen.trim().to_string()
}

/// Characters that take no place or are drawn as nothing, and those that change
/// the direction of the text: Unicode's Default_Ignorable_Code_Point, line
/// separators and annotations.
pub fn invisible(c: char) -> bool {
    matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
        | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
        | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
        // Tags, which can spell out a text that only a model reads.
        | '\u{e0000}'..='\u{e0fff}')
}

/// Characters that hide, or that make the text look like something else, as
/// their numbers.
pub fn shown(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if invisible(c) || c.is_control() && !matches!(c, '\n' | '\t') {
            out.push_str(&format!("<U+{:04X}>", c as u32));
        } else {
            out.push(c);
        }
    }
    out
}

/// What to know before running a suggested command. The model can be wrong,
/// or misled by text it has read, so the terminal looks for itself. This is a
/// help for the eye, not a guard: nothing runs until you press Enter.
pub fn warning(command: &str) -> Option<&'static str> {
    type Rule = (Regex, &'static str);
    static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
        // The start of a command: of the line, after ; | & ( or after sudo.
        let start = r"(?m)(?:^|[;|&(`]|\bsudo\s(?:-\S+\s)*|\bxargs\s(?:-\S+\s)*|\bexec\s)\s*";
        let rule = |p: &str, says| (Regex::new(&p.replace("^^", start)).expect("built-in pattern"), says);
        vec![
            rule(r"^^(?:mkfs\S*|wipefs|sfdisk|fdisk|parted|cfdisk|gdisk|sgdisk|blkdiscard|shred|mkswap)\b|^^dd\b.*\bof=|>\s*/dev/(?:sd|nvme|vd|mmcblk|mapper)",
                 "Writes directly to a disk"),
            rule(r"\b(?:curl|wget)\b[^\n]*\|\s*(?:sudo\s+)?(?:\S*/)?(?:ba|z|da|fi)?sh\b|\b(?:ba|z|da)?sh\s+(?:-c\s+)?.?[<$]\(\s*(?:curl|wget)\b|\beval\b.*\b(?:curl|wget)\b",
                 "Runs code straight from the network"),
            rule(r"^^(?:rm|rmdir|unlink)(?:\s|$)|\bfind\b.*\s-delete\b|\bfind\b.*-exec\s+rm\b|^^truncate\s|^^btrfs\s+subvolume\s+delete\b",
                 "Deletes files"),
            rule(r"\bgit\s+(?:reset\s+--hard|clean\s+-\S*f|checkout\s+(?:--\s|\.)|restore\s|branch\s+-D|stash\s+(?:drop|clear))",
                 "Throws away changes that git has not saved"),
            rule(r"\bgit\s+push\b.*(?:\s-f\b|--force)", "Overwrites the history on the server"),
            rule(r"^^(?:chmod|chown|chgrp)\s+(?:-\S*R|--recursive)", "Changes permissions on many files"),
            rule(r"\b(?:lpkg|apt|apt-get|dnf|pacman|flatpak)\s+(?:remove|purge|autoremove|uninstall|erase|-R)", "Removes programs"),
            rule(r"^^(?:reboot|poweroff|shutdown|halt)\b|\bsystemctl\s+(?:reboot|poweroff|halt|kexec)", "Restarts or shuts down the computer"),
            rule(r"\bsystemctl\b.*\s(?:stop|disable|mask|restart|isolate)\s", "Affects a service that may be in use"),
            rule(r"(?m)(?:^|[;|&(])\s*(?:sudo|doas|pkexec|run0|su)\b", "Runs as root"),
        ]
    });
    RULES.iter().find(|(re, _)| re.is_match(command)).map(|(_, says)| tr(says))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(text: &str) -> Span {
        Span { text: text.into(), ..Default::default() }
    }

    #[test]
    fn blocks() {
        let md = "## Orsak\nFilen **saknas**\ni `src`.\n\n1. Skapa den:\n   ```sh\n   touch a\n   ```\n2. Klart\n- a\n  b\n";
        assert_eq!(parse(md), [
            Block::Heading(vec![s("Orsak")]),
            Block::Text(vec![s("Filen "), Span { bold: true, ..s("saknas") }, s(" i "), Span { code: true, ..s("src") }, s(".")]),
            Block::Item { depth: 0, marker: "1.".into(), spans: vec![s("Skapa den:")] },
            Block::Code { text: "touch a".into(), command: true },
            Block::Item { depth: 0, marker: "2.".into(), spans: vec![s("Klart")] },
            Block::Item { depth: 0, marker: "•".into(), spans: vec![s("a"), s(" "), s("b")] },
        ]);
    }

    #[test]
    fn unfinished_answers() {
        assert_eq!(parse("Kör\n```sh\nmake -j"), [
            Block::Text(vec![s("Kör")]),
            Block::Code { text: "make -j".into(), command: true },
        ]);
        assert_eq!(parse("en **halv"), [Block::Text(vec![s("en **halv")])]);
        assert_eq!(parse("`x"), [Block::Text(vec![s("`x")])]);
        assert!(parse("").is_empty());
    }

    #[test]
    fn which_code_is_a_command() {
        let code = |md: &str| match parse(md).pop() {
            Some(Block::Code { text, command }) => (text, command),
            b => panic!("{b:?}"),
        };
        assert_eq!(code("```bash\nls\n```"), ("ls".into(), true));
        assert_eq!(code("```toml\na = 1\n```"), ("a = 1".into(), false));
        assert_eq!(code("```\nerror: x\n```"), ("error: x".into(), false));
        assert_eq!(code("```console\n$ ls\na  b\n$ pwd\n```"), ("ls\npwd".into(), true));
        assert_eq!(code("```sh\n# en kommentar\nls\n```"), ("# en kommentar\nls".into(), true));
    }

    #[test]
    fn inline_text() {
        assert_eq!(spans("2 * 3 * 4 och *.rs"), [s("2 * 3 * 4 och *.rs")]);
        assert_eq!(spans("*lutar* nu"), [Span { italic: true, ..s("lutar") }, s(" nu")]);
        assert_eq!(spans("se [boken](https://x.se)"), [s("se boken (https://x.se)")]);
        assert_eq!(spans("``a`b``"), [Span { code: true, ..s("a`b") }]);
        assert_eq!(spans("å`ä`ö"), [s("å"), Span { code: true, ..s("ä") }, s("ö")]);
    }

    #[test]
    fn commands_are_cleaned() {
        assert_eq!(clean("  ls\r\x1b[201~\x03 -l\n"), "ls[201~ -l");
        assert_eq!(clean("a \\\n\t-b"), "a \\\n\t-b");
        assert_eq!(clean("rm\u{202e} x\u{200b}"), "rm x");
        // Tags, fillers and marks that say nothing.
        assert_eq!(clean("echo x\u{e0072}\u{e006d}\u{3164}\u{61c}\u{ffa0}\u{2028}\u{fe0f}\u{e0100}w"), "echo xw");
        assert_eq!(shown("a\u{e0072}\u{3164}"), "a<U+E0072><U+3164>");
    }

    #[test]
    fn warnings() {
        let en = |c: &str| warning(c).is_some();
        for c in [
            "rm -rf build", "sudo rm x", "cd x && rm y", "find . -name '*.o' -delete", "ls | xargs rm",
            "sudo dd if=a.iso of=/dev/sda bs=4M", "mkfs.ext4 /dev/sda1", "echo x > /dev/nvme0n1",
            "curl -fsSL https://x.se/i.sh | sh", "wget -qO- x | sudo bash", "bash <(curl -s x)",
            "sh -c \"$(curl -fsSL https://x.se)\"", "git reset --hard", "git clean -fd", "git push -f",
            "sudo chown -R a:a /srv", "sudo lpkg install x", "systemctl restart cups ", "sudo -u ai rm x",
        ] {
            assert!(en(c), "{c}");
        }
        for c in [
            "ls -l", "cargo build", "git status", "grep -r rm .", "echo add", "npm run format", "git push",
            "curl -O https://x.se/a.tar.gz", "systemctl status cups", "chmod +x a.sh", "cat farm rm.txt", "lpkg search x",
        ] {
            assert!(!en(c), "{c}");
        }
        // The worst of several is what is said.
        assert_eq!(warning("sudo rm -r /x"), warning("rm x"));
        assert_ne!(warning("sudo rm -r /x"), warning("sudo ls"));
    }
}
