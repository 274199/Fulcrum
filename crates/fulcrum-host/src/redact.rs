//! Secret wrappers and best-effort string redaction.

use std::fmt;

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
}
