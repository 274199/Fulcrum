//! Secret wrappers and best-effort string redaction.

use regex::Regex;
use std::fmt;
use std::sync::OnceLock;

/// A string that redacts itself in `Debug` and `Display` output.
#[derive(Clone, PartialEq, Eq)]
pub struct SecretString(String);

impl SecretString {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn expose_secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// Replaces every non-empty secret occurrence in `message`.
///
/// This is a defense-in-depth helper for error paths; callers must still avoid
/// formatting secrets in the first place.
pub fn redact_all(message: &str, secrets: &[&str]) -> String {
    let mut redacted = message.to_owned();
    for secret in secrets {
        if !secret.is_empty() {
            redacted = redacted.replace(secret, "[REDACTED]");
        }
    }
    redacted
}

fn authorization_regex() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?i)authorization\s*[:=]\s*[^\r\n]*").expect("valid authorization regex")
    })
}

fn bearer_regex() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?i)\bbearer\s+[A-Za-z0-9._~+/=-]+").expect("valid bearer regex")
    })
}

fn api_key_assignment_regex() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r#"(?i)(api_key\s*[:=]\s*)("[^"]*"|'[^']*'|[^\s,;]+)"#)
            .expect("valid api_key regex")
    })
}

fn env_api_key_regex() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r#"(?i)(FULCRUM_API_KEY\s*=\s*)("[^"]*"|'[^']*'|[^\s,;]+)"#)
            .expect("valid env api key regex")
    })
}

fn x_api_key_regex() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| {
        Regex::new(r"(?i)(x-api-key\s*[:=]\s*)[^\s,;]+").expect("valid x-api-key regex")
    })
}

fn sk_token_regex() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"\bsk-[A-Za-z0-9_-]{8,}\b").expect("valid sk token regex"))
}

/// Redacts secrets and common credential patterns before text reaches logs or user-facing errors.
///
/// Callers should still avoid formatting secrets in the first place; this is a defense-in-depth
/// layer for log files and error summaries.
pub fn sanitize_log_text(message: &str, secrets: &[&str]) -> String {
    let mut sanitized = redact_all(message, secrets);
    sanitized = authorization_regex()
        .replace_all(&sanitized, "[REDACTED]")
        .into_owned();
    sanitized = bearer_regex()
        .replace_all(&sanitized, "Bearer [REDACTED]")
        .into_owned();
    sanitized = api_key_assignment_regex()
        .replace_all(&sanitized, "${1}[REDACTED]")
        .into_owned();
    sanitized = env_api_key_regex()
        .replace_all(&sanitized, "${1}[REDACTED]")
        .into_owned();
    sanitized = x_api_key_regex()
        .replace_all(&sanitized, "${1}[REDACTED]")
        .into_owned();
    sanitized = sk_token_regex()
        .replace_all(&sanitized, "[REDACTED]")
        .into_owned();
    sanitized
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_string_never_exposes_its_value_when_formatted() {
        let secret = SecretString::new("sk-super-secret");
        assert_eq!(secret.expose_secret(), "sk-super-secret");
        assert_eq!(format!("{secret}"), "[REDACTED]");
        assert_eq!(format!("{secret:?}"), "[REDACTED]");
    }

    #[test]
    fn redact_all_replaces_every_non_empty_secret() {
        let message = "first=sk-one second=sk-two third=sk-one";
        let redacted = redact_all(message, &["sk-one", "sk-two", ""]);
        assert_eq!(
            redacted,
            "first=[REDACTED] second=[REDACTED] third=[REDACTED]"
        );
    }

    #[test]
    fn sanitize_log_text_redacts_headers_assignments_and_tokens() {
        let message = concat!(
            "Authorization: Bearer sk-header-secret-123456\n",
            "api_key = \"file-secret-key\"\n",
            "FULCRUM_API_KEY=env-secret-key\n",
            "x-api-key: header-key\n",
            "raw=sk-raw-token-abcdefgh\n",
            "exact=my-exact-secret"
        );
        let sanitized = sanitize_log_text(message, &["my-exact-secret"]);
        assert!(!sanitized.contains("sk-header-secret"), "{sanitized}");
        assert!(!sanitized.contains("Authorization"), "{sanitized}");
        assert!(!sanitized.contains("Bearer sk-"), "{sanitized}");
        assert!(!sanitized.contains("file-secret-key"), "{sanitized}");
        assert!(!sanitized.contains("env-secret-key"), "{sanitized}");
        assert!(!sanitized.contains("header-key"), "{sanitized}");
        assert!(!sanitized.contains("sk-raw-token"), "{sanitized}");
        assert!(!sanitized.contains("my-exact-secret"), "{sanitized}");
        assert!(sanitized.contains("api_key = [REDACTED]"), "{sanitized}");
        assert!(
            sanitized.contains("FULCRUM_API_KEY=[REDACTED]"),
            "{sanitized}"
        );
        assert!(sanitized.contains("exact=[REDACTED]"), "{sanitized}");
    }
}
