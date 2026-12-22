//! Where goose serve listens, the secret to reach it and the privacy rules:
//! the same sources as the `ai` command and cosmic-applet-ai in
//! felixarvid2/lfs.

use std::{env, fs, io::ErrorKind, path::Path};

use super::redact::Redactor;
use crate::words::tr;

const DEFAULT_CONFIG: &str = "/etc/ai/agent.toml";
const CLIENT_SECRET: &str = "/etc/ai/client/goose-secret";

pub struct Endpoint {
    pub url: String,
    pub secret: String,
}

fn config() -> Result<toml::Table, String> {
    let path = env::var("AI_AGENT_CONFIG").unwrap_or_else(|_| DEFAULT_CONFIG.to_string());
    let text = match fs::read_to_string(Path::new(&path)) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{path}: {e}")),
    };
    text.parse().map_err(|e: toml::de::Error| format!("{path}: {}", e.message()))
}

/// ws://host:port/acp from [goose] in /etc/ai/agent.toml ($AI_AGENT_CONFIG),
/// and the secret from $AI_ACP_SECRET or the file readable by ai-users.
pub fn endpoint() -> Result<Endpoint, String> {
    let (host, port) = goose_address(&config()?)?;
    // An IPv6 address goes in brackets in a URL.
    let host = if host.contains(':') { format!("[{host}]") } else { host };
    Ok(Endpoint { url: format!("ws://{host}:{port}/acp"), secret: secret()? })
}

fn goose_address(config: &toml::Table) -> Result<(String, i64), String> {
    let goose = config.get("goose").and_then(|g| g.as_table());
    let host = match goose.and_then(|g| g.get("host")) {
        None => "127.0.0.1".to_string(),
        Some(v) => v.as_str().ok_or("[goose] host must be a string")?.to_string(),
    };
    let port = match goose.and_then(|g| g.get("port")) {
        None => 3284,
        Some(v) => v
            .as_integer()
            .filter(|p| (1..=65535).contains(p))
            .ok_or("[goose] port must be a number 1-65535")?,
    };
    Ok((host, port))
}

fn secret() -> Result<String, String> {
    if let Ok(s) = env::var("AI_ACP_SECRET")
        && !s.trim().is_empty()
    {
        return Ok(s.trim().to_string());
    }
    fs::read_to_string(CLIENT_SECRET).map(|s| s.trim().to_string()).map_err(|e| match e.kind() {
        ErrorKind::PermissionDenied => tr(
            "Du är inte med i gruppen ai-users. Kör: sudo usermod -aG ai-users $USER, och logga sedan ut och in.",
            "You are not in the group ai-users. Run: sudo usermod -aG ai-users $USER, then log out and in again.",
        )
        .into(),
        ErrorKind::NotFound => tr(
            "Agenten är inte installerad: /etc/ai/client/goose-secret saknas. Kör system/install-agent.sh som root.",
            "The agent is not installed: /etc/ai/client/goose-secret is missing. Run system/install-agent.sh as root.",
        )
        .into(),
        _ => format!("{CLIENT_SECRET}: {e}"),
    })
}

/// The privacy rules, read again for every question: they may have changed.
/// An error means that nothing may be sent.
pub fn redactor() -> Result<Redactor, String> {
    from_privacy(&config()?)
}

fn from_privacy(config: &toml::Table) -> Result<Redactor, String> {
    let list = |key: &str| -> Result<Vec<String>, String> {
        match config.get("privacy").and_then(|p| p.get(key)) {
            None => Ok(Vec::new()),
            Some(v) => v
                .as_array()
                .and_then(|a| a.iter().map(|s| s.as_str().map(str::to_string)).collect())
                .ok_or_else(|| format!("[privacy] {key} must be a list of strings")),
        }
    };
    Redactor::new(&list("redact_keys")?, &list("redact_patterns")?).map_err(|p| {
        format!("{} {p}", tr("[privacy] redact_patterns har en regel som inte går att läsa:",
                             "[privacy] redact_patterns has a rule that cannot be read:"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        text.parse().unwrap()
    }

    #[test]
    fn address() {
        assert_eq!(goose_address(&table("")).unwrap(), ("127.0.0.1".into(), 3284));
        assert_eq!(
            goose_address(&table("[goose]\nmode = \"approve\"\nhost = \"::1\"\nport = 3299\n")).unwrap(),
            ("::1".into(), 3299)
        );
        assert!(goose_address(&table("[goose]\nport = \"x\"\n")).is_err());
        assert!(goose_address(&table("[goose]\nport = 70000\n")).is_err());
    }

    #[test]
    fn privacy_rules() {
        // The rule that system/ai/agent.toml ships with.
        let r = from_privacy(&table("[privacy]\nredact_keys = []\nredact_patterns = ['\\b(19|20)?\\d{6}[-+]\\d{4}\\b']\n"));
        assert_eq!(r.unwrap().redact("pnr 19900101-1234."), "pnr [REDACTED].");
        // Python's lookbehind does not exist here: refuse, do not skip.
        assert!(from_privacy(&table("[privacy]\nredact_patterns = ['(?<=x)y']\n")).is_err());
        assert!(from_privacy(&table("[privacy]\nredact_keys = 'x'\n")).is_err());
    }
}
