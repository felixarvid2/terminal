//! Remove secrets from text before it goes to the agent, and from there to a
//! language model. The rules are those of agent/src/ai_agent/redact.py in
//! felixarvid2/lfs, with [privacy] from /etc/ai/agent.toml, plus a few for
//! what is typed on a command line.

use regex::Regex;

use super::answer::invisible;

pub const REDACTED: &str = "[REDACTED]";

const KEYS: &[&str] = &[
    "password", "passwd", "pwd", "psk", "passphrase", "secret", "token", "api_key", "apikey",
    "api-key", "auth_key", "client_secret", "access_key", "private_key", "wep-key0", "wep-key1",
    "wep-key2", "wep-key3", "lösenord", "lösenordet", "lösenfras",
    // WireGuard, Azure, kubeconfig, signed links
    "privatekey", "presharedkey", "accountkey", "sharedaccesskey", "client-key-data", "x-amz-signature", "sig",
];

/// Words that end the names of secrets: aws_secret_access_key, db.password,
/// X-Auth-Token.
const ENDINGS: &str = "password|passwd|passphrase|secret|token|api[_-]?key|access[_-]?key|secret[_-]?key|private[_-]?key";

pub struct Redactor {
    /// Rule and replacement, in order.
    rules: Vec<(Regex, String)>,
    key_value: Vec<Regex>,
}

impl Redactor {
    /// Fails if one of the user's own patterns cannot be used: then nothing
    /// may be sent, rather than sent with a rule missing.
    pub fn new(extra_keys: &[String], extra_patterns: &[String]) -> Result<Self, String> {
        let re = |p: &str| Regex::new(p).expect("built-in pattern");
        let mut rules = vec![
            (
                re(r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)"),
                "[REDACTED PRIVATE KEY]".to_string(),
            ),
            (
                re(r"(?i)\b(authorization(?:\\*['\x22])?\s*:\s*(?:\\*['\x22])?(?:bearer|basic|token)\s+)[^\s'\x22\\]+"),
                format!("${{1}}{REDACTED}"),
            ),
            (re(r"(?i)([a-z][a-z0-9+.-]*://[^/\s:@]+:)[^@\s/]+@"), format!("${{1}}{REDACTED}@")),
            (
                re(concat!(
                    r"\b(?:",
                    r"sk-ant-[A-Za-z0-9_\-]{10,}",      // Anthropic
                    r"|sk-[A-Za-z0-9_\-]{20,}",         // OpenAI-style
                    r"|gh[pousr]_[A-Za-z0-9]{20,}",     // GitHub
                    r"|github_pat_[A-Za-z0-9_]{20,}",
                    r"|xox[abprs]-[A-Za-z0-9\-]{10,}",  // Slack
                    r"|xapp-[A-Za-z0-9\-]{10,}",
                    r"|A[KS]IA[0-9A-Z]{16}",            // AWS access key id
                    r"|glpat-[A-Za-z0-9_\-]{20,}",      // GitLab
                    r"|AIza[A-Za-z0-9_\-]{35}",         // Google
                    r"|ya29\.[A-Za-z0-9_\-]{20,}",
                    r"|GOCSPX-[A-Za-z0-9_\-]{20,}",
                    r"|[srp]k_(?:live|test)_[A-Za-z0-9]{16,}", // Stripe
                    r"|npm_[A-Za-z0-9]{36}",
                    r"|pypi-[A-Za-z0-9_\-]{16,}",
                    r"|hf_[A-Za-z0-9]{30,}",            // Hugging Face
                    r"|do[opr]_v1_[a-f0-9]{64}",        // DigitalOcean
                    r"|SG\.[A-Za-z0-9_\-]{16,}\.[A-Za-z0-9_\-]{16,}", // SendGrid
                    r"|shp(?:at|ca|pa|ss)_[a-fA-F0-9]{32}", // Shopify
                    r"|hv[sbr]\.[A-Za-z0-9_\-]{20,}",   // Vault
                    r"|AGE-SECRET-KEY-1[A-Z0-9]{50,}",
                    r"|eyJ[A-Za-z0-9_\-]{8,}\.eyJ[A-Za-z0-9_\-]{8,}\.[A-Za-z0-9_\-]{8,}", // JWT
                    r")",
                )),
                REDACTED.to_string(),
            ),
            // Telegram, also in /bot123…:AA…/
            (re(r"[0-9]{8,10}:AA[A-Za-z0-9_\-]{33}"), REDACTED.to_string()),
            // The secret is a part of the address.
            (
                re(r"(https://(?:hooks\.slack\.com/(?:services|workflows)|(?:\w+\.)?discord(?:app)?\.com/api/webhooks)/)[^\s'\x22]+"),
                format!("${{1}}{REDACTED}"),
            ),
            // /etc/shadow, htpasswd
            (re(r"\$(?:[156]|2[abxy]?|y|gy|7|argon2id?|apr1)\$[^\s:'\x22]{12,}"), REDACTED.to_string()),
            (re(r"(?im)^((?:[<>*] ?)?(?:set-)?cookie\s*:\s*).+$"), format!("${{1}}{REDACTED}")),
            (re(r"(?im)^((?:[<>*] ?)?(?:proxy-)?authorization\s*:\s*(?:digest|negotiate|aws4-hmac-sha256)\s).+$"), format!("${{1}}{REDACTED}")),
            // .netrc
            (re(r"(?i)(\blogin\s+\S+\s+password\s+)\S+"), format!("${{1}}{REDACTED}")),
            // ~/.docker/config.json
            (re(r"(\x22(?:auth|identitytoken)\x22\s*:\s*\x22)[^\x22]+"), format!("${{1}}{REDACTED}")),
            // Command lines: mysql -phunter2, sshpass -p hunter2, openssl -passin pass:hunter2
            (re(r"(\b(?:mysql|mysqldump|mysqladmin|mariadb|mariadb-dump)\b[^\n|;]*?\s-p)[^\s'\x22]+"), format!("${{1}}{REDACTED}")),
            (re(r"(\bsshpass\s+-p\s*)(?:'[^'\n]*'|\x22[^\x22\n]*\x22|\S+)"), format!("${{1}}{REDACTED}")),
            (re(r"(\s-pass(?:in|out)?\s+pass:)\S+"), format!("${{1}}{REDACTED}")),
            // <password>hunter2</password>
            (
                re(&format!(r"(?i)(<(?:[a-z0-9]+[:_.-])*(?:{ENDINGS})(?:\s[^<>]*)?>)[^<]+(</)")),
                format!("${{1}}{REDACTED}${{2}}"),
            ),
            // In an address or a form: password%3Dhunter2%26x
            (
                re(&format!(r"(?i)((?:{ENDINGS})%3D)(?:[^%&\s'\x22]|%(?:[013-9a-f][0-9a-f]|2[0-57-9a-f]))+")),
                format!("${{1}}{REDACTED}"),
            ),
            // ~/.pgpass
            (
                re(r"(?m)^([\w.*/-]+:(?:[0-9]{2,5}|\*):(?:[\w-]*[A-Za-z_][\w-]*|\*):[^:\s]+:)[^:\s]\S*$"),
                format!("${{1}}{REDACTED}"),
            ),
            // "Your password is hunter2", but not "the password is wrong".
            (
                re(r"(?i)(\b(?:password|passphrase|lösenord|lösenordet)\s+(?:is|är)\s*:?\s+)[^\s0-9]*[0-9]\S*"),
                format!("${{1}}{REDACTED}"),
            ),
            // --password hunter2, curl -u user:hunter2
            (
                re(r"(?i)(\s--?(?:password|passwd|passphrase|secret|token|api-?key|client-secret)\s+)(?:'[^'\n]*'|\x22[^\x22\n]*\x22|[^\s'\x22-][^\s]*)"),
                format!("${{1}}{REDACTED}"),
            ),
            (
                re(r"(\bcurl\b[^\n|;]*?\s(?:-u|--user)[\s=]*['\x22]?[^\s:'\x22]+:)[^\s'\x22]+"),
                format!("${{1}}{REDACTED}"),
            ),
        ];
        for p in extra_patterns {
            let r = Regex::new(p).map_err(|_| p.clone())?;
            rules.push((r, REDACTED.to_string()));
        }

        let mut keys: Vec<String> =
            KEYS.iter().copied().chain(extra_keys.iter().map(String::as_str)).map(regex::escape).collect();
        keys.sort_by_key(|k| std::cmp::Reverse(k.len()));
        // key=value, key: value, JSON "key": "value". A plain space is not a
        // separator: "Failed password for user" must stay readable.
        // JSON may be a string in other JSON: {\"key\": \"value\"}.
        let value = concat!(
            r#"(\\"(?:[^"\\\n]|\\\\(?:\\.|[^\\\n])|\\[^"\\\n])*\\"|\\+"[^"\n]*""#,
            r#"|"(?:[^"\\\n]|\\.)*"|"[^"\n]*"|'[^'\n]*'|[^\s,;}\]]+)"#,
        );
        let key_value = vec![
            re(&format!(r#"(?i)(["']?\b(?:{})\b(?:\\*["'])?\s*[=:]\s*){value}"#, keys.join("|"))),
            re(&format!(r#"(?i)(["']?\b[a-z0-9]+(?:[_.-][a-z0-9]+)*[_.-](?:{ENDINGS})(?:\\*["'])?\s*[=:]\s*){value}"#)),
            // Environment variables: GITHUB_TOKEN=…, PGPASSWORD=…
            re(&format!(
                r"(\b[A-Z0-9_]*(?:PASSWORD|PASSWD|PASSPHRASE|SECRET|TOKEN|API_?KEY|ACCESS_KEY|PRIVATE_KEY)=){value}"
            )),
        ];
        Ok(Self { rules, key_value })
    }

    pub fn redact(&self, text: &str) -> String {
        if text.contains(invisible) {
            // They may stand in the middle of a word that a rule looks for.
            let seen: String = text.chars().filter(|c| !invisible(*c)).collect();
            let out = self.apply(&seen);
            if out != seen {
                return out;
            }
        }
        self.apply(text)
    }

    fn apply(&self, text: &str) -> String {
        // The user's patterns come after the key=value rule in redact.py too,
        // but the order does not change what is removed.
        let mut text = text.to_string();
        for (re, with) in &self.rules {
            text = re.replace_all(&text, with.as_str()).into_owned();
        }
        for re in &self.key_value {
            text = re
                .replace_all(&text, |c: &regex::Captures| {
                    let value = &c[2];
                    if value.trim_start_matches(['"', '\'', '\\']).starts_with("[REDACTED") {
                        return c[0].to_string();
                    }
                    let slashes = value.len() - value.trim_start_matches('\\').len();
                    let quote = if value[slashes..].starts_with(['"', '\'']) { &value[..=slashes] } else { "" };
                    format!("{}{quote}{REDACTED}{quote}", &c[1])
                })
                .into_owned();
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(text: &str) -> String {
        Redactor::new(&[], &[]).unwrap().redact(text)
    }

    // The cases of agent/tests/test_redact.py.
    #[test]
    fn key_values() {
        assert_eq!(r("password=hunter2"), "password=[REDACTED]");
        assert_eq!(r("psk: 'abc def'"), "psk: '[REDACTED]'");
        assert_eq!(r(r#"{"api_key": "xyz", "user": "bob"}"#), r#"{"api_key": "[REDACTED]", "user": "bob"}"#);
        assert_eq!(r("WPA PSK=supersecret ssid=home"), "WPA PSK=[REDACTED] ssid=home");
    }

    #[test]
    fn log_lines_stay_readable() {
        let line = "Failed password for invalid user bob from 10.0.0.5 port 4242 ssh2";
        assert_eq!(r(line), line);
        let line = "error: unexpected token `}` in src/main.rs:4";
        assert_eq!(r(line), line);
    }

    #[test]
    fn tokens_and_headers() {
        assert_eq!(r("key sk-ant-api03-abcdefghijklmnopqrstuvwxyz"), "key [REDACTED]");
        assert!(!r("Authorization: Bearer abcdefghijklmnop").contains("abcdefghij"));
        assert_eq!(r("https://alice:s3cret@example.com/x"), "https://alice:[REDACTED]@example.com/x");
        assert_eq!(r("AKIAABCDEFGHIJKLMNOP"), "[REDACTED]");
    }

    #[test]
    fn private_key_block() {
        let pem = "a\n-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\nBBBB\n-----END OPENSSH PRIVATE KEY-----\nb";
        assert_eq!(r(pem), "a\n[REDACTED PRIVATE KEY]\nb");
        // Output cut in the middle of a key.
        assert_eq!(r("-----BEGIN PRIVATE KEY-----\nAAAA"), "[REDACTED PRIVATE KEY]");
    }

    #[test]
    fn extra_rules() {
        let custom = Redactor::new(&["pin".into()], &[r"\b\d{6}-\d{4}\b".into()]).unwrap();
        assert_eq!(custom.redact("pin=1234"), "pin=[REDACTED]");
        assert_eq!(custom.redact("personnummer 900101-1234"), "personnummer [REDACTED]");
        assert_eq!(Redactor::new(&[], &["(".into()]).err().unwrap(), "(");
    }

    /// One of each kind: what comes before, the secret, and what comes after.
    #[test]
    fn every_kind_of_secret() {
        let x = |n: usize| "aB3".chars().cycle().take(n).collect::<String>();
        let hex = |n: usize| "a1b2".chars().cycle().take(n).collect::<String>();
        let up = |n: usize| "AB3D".chars().cycle().take(n).collect::<String>();
        let cases: Vec<(&str, String, &str)> = vec![
            // By what they look like.
            ("token is ", format!("glpat-{}", x(20)), " now"),
            ("", format!("AIza{}", x(35)), ""),
            ("", format!("ya29.{}", x(40)), ""),
            ("", format!("GOCSPX-{}", x(28)), ""),
            ("", format!("sk_live_{}", x(24)), ""),
            ("", format!("rk_test_{}", x(24)), ""),
            ("", format!("npm_{}", x(36)), ""),
            ("", format!("pypi-{}", x(60)), ""),
            ("", format!("hf_{}", x(34)), ""),
            ("", format!("dop_v1_{}", hex(64)), ""),
            ("", format!("SG.{}.{}", x(22), x(43)), ""),
            ("", format!("shpat_{}", hex(32)), ""),
            ("", format!("hvs.{}", x(24)), ""),
            ("", format!("ASIA{}", up(16)), ""),
            ("", format!("xapp-{}", x(20)), ""),
            ("bot", format!(" 123456789:AA{}", x(33)).trim().to_string(), ""),
            ("", format!("AGE-SECRET-KEY-1{}", up(58)), ""),
            ("https://hooks.slack.com/services/", "T000/B000/abcdef".into(), ""),
            ("curl https://discord.com/api/webhooks/", "123/abc-def".into(), " -d x"),
            ("root:", "$6$salt$abcdefghijklmnop/x.".into(), ":19000:0"),
            ("root:", "$y$j9T$abc$defghijklmnop".into(), ":19000:0"),
            ("bob:", "$2y$10$abcdefghijklmnopqrstuv".into(), ""),
            // By where they are.
            ("Cookie: ", "session=abc; other=def".into(), "\nAccept: */*"),
            ("< Set-Cookie: ", "id=abc; Path=/".into(), "\n< Server: x"),
            ("Authorization: Digest ", "username=\"bob\", response=\"abc\"".into(), ""),
            ("machine x.se login bob password ", "hunter2".into(), "\n"),
            (r#"{"auths": {"x.se": {"auth": ""#, "Ym9iOmh1bnRlcjI=".into(), r#""}}}"#),
            ("mysql -u root -p", "hunter2".into(), " db"),
            ("sshpass -p ", "'a b'".into(), " ssh bob@x.se"),
            ("openssl rsa -passin pass:", "hunter2".into(), " -in k.pem"),
            ("aws_secret_access_key = ", x(40), ""),
            ("spring.datasource.password=", "hunter2".into(), ""),
            ("X-Auth-Token: ", "abc123".into(), "\n"),
            ("PrivateKey = ", format!("{}=", x(43)), "\nAddress = 10.0.0.1"),
            ("PresharedKey = ", format!("{}=", x(43)), ""),
            ("AccountName=x;AccountKey=", format!("{}==", x(86)), ";EndpointSuffix=core"),
            ("https://x.se/a?sv=2024&sig=", "abc%3D".into(), ""),
            ("    client-key-data: ", x(80), "\n"),
        ];
        for (before, secret, after) in cases {
            let text = r(&format!("{before}{secret}{after}"));
            assert!(!text.contains(secret.trim_matches('\'')), "{before}{secret}: {text}");
            assert!(text.starts_with(before) && text.ends_with(after) && text.contains(REDACTED), "{text:?}");
            assert_eq!(r(&text), text);
        }
        let pgp = "-----BEGIN PGP PRIVATE KEY BLOCK-----\n\nabc\n-----END PGP PRIVATE KEY BLOCK-----\nb";
        assert_eq!(r(pgp), "[REDACTED PRIVATE KEY]\nb");
    }

    #[test]
    fn what_only_looks_like_one_stays() {
        for line in [
            "mysql -u root -p", "mkdir -p /srv/data", "ssh -p 2222 bob@x.se", "npm_config_cache is set", "echo $1$2 $PATH",
            "error[E0425]: cannot find value `token` in this scope", "commit 3f2a9c1b7d3f2a9c1b7d3f2a9c1b7d3f2a9c1b7d",
            "sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08", "The cookie jar: empty",
            "tokenizer: fast", "task-list-of-things", "2026-12-26 10:11:12 INFO auth: ok", "Permission denied (publickey,password).",
        ] {
            assert_eq!(r(line), line);
        }
    }

    #[test]
    fn json_in_json() {
        assert_eq!(r(r#""{\"password\":\"hunter2\",\"user\":\"bob\"}""#), r#""{\"password\":\"[REDACTED]\",\"user\":\"bob\"}""#);
        assert_eq!(r(r#"{\\\"db_password\\\": \\\"hunter2\\\"}"#), r#"{\\\"db_password\\\": \\\"[REDACTED]\\\"}"#);
        // A quotation mark in the secret does not end it.
        assert_eq!(r(r#"{"password": "a\"hunter2", "x": 1}"#), r#"{"password": "[REDACTED]", "x": 1}"#);
        assert_eq!(r(r#""{\"password\":\"a\\\"hunter2\"}""#), r#""{\"password\":\"[REDACTED]\"}""#);
        assert_eq!(r(r#"{"Authorization": "Bearer hunter2"}"#), r#"{"Authorization": "Bearer [REDACTED]"}"#);
    }

    #[test]
    fn other_places_for_secrets() {
        for (text, out) in [
            ("<password>hunter2</password>", "<password>[REDACTED]</password>"),
            ("<db:api_key id='1'>abc</db:api_key>", "<db:api_key id='1'>[REDACTED]</db:api_key>"),
            ("body=password%3Dhunter%212%26x%3D1", "body=password%3D[REDACTED]%26x%3D1"),
            ("lösenord=hunter2", "lösenord=[REDACTED]"),
            ("Lösenord: hunter2", "Lösenord: [REDACTED]"),
            ("db.x.se:5432:shop:bob:hunter2", "db.x.se:5432:shop:bob:[REDACTED]"),
            ("*:*:*:bob:hunter2", "*:*:*:bob:[REDACTED]"),
            ("Your password is hunter2", "Your password is [REDACTED]"),
            ("pass\u{200b}word=hunter2", "password=[REDACTED]"),
        ] {
            assert_eq!(r(text), out);
            assert_eq!(r(out), out);
        }
        for line in [
            "usage: login <token> [options] <name>", "the password is incorrect", "src/main.rs:12:5: error: no 1",
            "12:34:56:78:90", "::1:22:33:a:b", "nothing\u{200b}hidden", "a%3Db%26c",
        ] {
            assert_eq!(r(line), line);
        }
    }

    #[test]
    fn idempotent() {
        let once = r("password=hunter2 token: abc psk='x y'");
        assert_eq!(r(&once), once);
    }

    #[test]
    fn command_lines() {
        assert_eq!(r("export GITHUB_TOKEN=abc123"), "export GITHUB_TOKEN=[REDACTED]");
        assert_eq!(r("PGPASSWORD='a b' psql"), "PGPASSWORD='[REDACTED]' psql");
        assert_eq!(r("mysql --password hunter2 db"), "mysql --password [REDACTED] db");
        assert_eq!(r("tool --token \"a b\" -v"), "tool --token [REDACTED] -v");
        assert_eq!(r("curl -s -u bob:hunter2 https://x.se"), "curl -s -u bob:[REDACTED] https://x.se");
        assert_eq!(
            r("curl -H 'Authorization: Bearer abc.def' https://x.se"),
            "curl -H 'Authorization: Bearer [REDACTED]' https://x.se"
        );
        assert_eq!(r("grep --token -v x"), "grep --token -v x");
    }
}
