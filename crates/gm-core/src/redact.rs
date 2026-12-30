//! Removal of secrets from anything that is printed, logged or stored.

use regex::Regex;
use std::sync::{LazyLock, RwLock};

static KNOWN: RwLock<Vec<String>> = RwLock::new(Vec::new());

pub const MASK: &str = "[REDACTED]";

/// Registers a value that GM holds in memory so it can never be printed.
pub fn register_secret(value: &str) {
    let value = value.trim();
    if value.len() >= 6
        && let Ok(mut known) = KNOWN.write()
        && !known.iter().any(|k| k == value)
    {
        known.push(value.to_owned());
    }
}

static PATTERNS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        // user:password@ or token@ in URLs
        (r"(?i)\b([a-z][a-z0-9+.-]*://)[^/\s@'\x22]+@", "${1}[REDACTED]@"),
        // Hashtree share key in a URL fragment
        (r"#k=[0-9A-Za-z]+", "#k=[REDACTED]"),
        (r"(?i)(authorization:\s*(?:bearer|basic|token)\s+)\S+", "${1}[REDACTED]"),
        (r"\b(?:nsec1|ncryptsec1|nbunksec1)[02-9ac-hj-np-z]{20,}", MASK),
        (r"(?i)bunker://\S+", MASK),
        (r"\bAGE-SECRET-KEY-(?:PQ-)?1[0-9A-Z]{20,}", MASK),
        (r"\bgh[pousr]_[0-9A-Za-z_.-]{20,}", MASK),
        (r"\bgithub_pat_[0-9A-Za-z_]{20,}", MASK),
        (r"\bgl(?:pat|dt|rt|cbt|ptt|ft|soat)-[0-9A-Za-z_.-]{16,}", MASK),
        (r"\b(?:forge_pat|dgp|dga|gmp|gms)_[0-9A-Za-z_-]{12,}", MASK),
        (r"\b(?:AKIA|ASIA)[0-9A-Z]{16}\b", MASK),
        (r"\bxox[abeoprs]-[0-9A-Za-z-]{10,}", MASK),
        (r"\bsk-[0-9A-Za-z_-]{20,}", MASK),
        (
            r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----.*?(?:-----END [A-Z0-9 ]*PRIVATE KEY(?: BLOCK)?-----|\z)",
            MASK,
        ),
    ]
    .into_iter()
    .map(|(p, r)| (Regex::new(p).expect("static pattern"), r))
    .collect()
});

pub fn redact(text: &str) -> String {
    let mut out = text.to_owned();
    if let Ok(known) = KNOWN.read() {
        for secret in known.iter() {
            if out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), MASK);
            }
        }
    }
    for (pattern, replacement) in PATTERNS.iter() {
        if pattern.is_match(&out) {
            out = pattern.replace_all(&out, *replacement).into_owned();
        }
    }
    out
}

/// Redacts every string inside a JSON value.
pub fn redact_json(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::String(s) => *s = redact(s),
        serde_json::Value::Array(items) => items.iter_mut().for_each(redact_json),
        serde_json::Value::Object(map) => map.values_mut().for_each(redact_json),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_credentials_but_keeps_context() {
        let nsec = format!("nsec1{}", "q".repeat(58));
        let text = format!("clone https://bob:hunter2@example.com/a.git with {nsec} ok");
        let out = redact(&text);
        assert!(!out.contains("hunter2") && !out.contains(&nsec));
        assert!(out.contains("example.com/a.git") && out.ends_with("ok"));
    }

    #[test]
    fn keeps_public_identifiers_and_scp_urls() {
        let npub = format!("npub1{}", "q".repeat(58));
        assert_eq!(redact(&npub), npub);
        assert_eq!(redact("git@github.com:a/b.git"), "git@github.com:a/b.git");
    }

    #[test]
    fn masks_registered_values_and_truncated_keys() {
        register_secret("correct-horse-battery");
        assert_eq!(redact("x correct-horse-battery y"), "x [REDACTED] y");
        let key = format!("-----BEGIN OPENSSH {}-----\nabc", "PRIVATE KEY");
        assert_eq!(redact(&key), MASK);
    }
}
