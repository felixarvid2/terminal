//! Swedish or English, as in the other programs of AI-native LFS.

/// Swedish when the session's language is Swedish, otherwise English.
pub fn sv() -> bool {
    static SV: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *SV.get_or_init(|| {
        ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()))
            .is_some_and(|v| v.starts_with("sv"))
    })
}

pub fn tr(sv_text: &'static str, en_text: &'static str) -> &'static str {
    if sv() { sv_text } else { en_text }
}
