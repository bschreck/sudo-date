// Implements 2:3:2, 2:3:2b

use regex::Regex;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PiiViolationKind {
    EmailAddress,
    PhoneNumber,
    StreetAddress,
    SocialHandle,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PiiViolation {
    pub kind: PiiViolationKind,
    pub field: String,
    pub snippet: String,
}

pub struct PiiSanitizer;

fn email_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b[a-z0-9._%+-]+@[a-z0-9.-]+\.[a-z]{2,}\b").expect("valid email regex")
    })
}

fn phone_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?x)(?:\+?\d{1,3}[\s.-]?)?(?:\(\d{3}\)|\d{3})[\s.-]?\d{3}[\s.-]?\d{4}\b")
            .expect("valid phone regex")
    })
}

fn street_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b\d{1,6}\s+[a-z0-9.'-]{2,}(?:\s+[a-z0-9.'-]{2,}){0,3}\s+(?:st|street|ave|avenue|blvd|boulevard|rd|road|dr|drive|ln|lane|way|ct|court|pl|place)\b",
        )
        .expect("valid street regex")
    })
}

fn social_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|\s)@[a-z0-9_.]{3,32}\b|\b(?:instagram|ig|snapchat|tiktok|x\.com|twitter)\s*[:/]\s*[@a-z0-9_.]{2,}")
            .expect("valid social regex")
    })
}

impl PiiSanitizer {
    #[must_use]
    pub fn scan_text(field: &str, text: &str) -> Vec<PiiViolation> {
        let mut violations = Vec::new();
        for m in email_re().find_iter(text) {
            violations.push(PiiViolation {
                kind: PiiViolationKind::EmailAddress,
                field: field.to_string(),
                snippet: m.as_str().to_string(),
            });
        }
        for m in phone_re().find_iter(text) {
            violations.push(PiiViolation {
                kind: PiiViolationKind::PhoneNumber,
                field: field.to_string(),
                snippet: m.as_str().trim().to_string(),
            });
        }
        for m in street_re().find_iter(text) {
            violations.push(PiiViolation {
                kind: PiiViolationKind::StreetAddress,
                field: field.to_string(),
                snippet: m.as_str().to_string(),
            });
        }
        for m in social_re().find_iter(text) {
            let trimmed = m.as_str().trim();
            // Avoid double-reporting emails as social handles.
            if !email_re().is_match(trimmed) {
                violations.push(PiiViolation {
                    kind: PiiViolationKind::SocialHandle,
                    field: field.to_string(),
                    snippet: trimmed.to_string(),
                });
            }
        }
        violations
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_pii_in_public_blurbs() {
        let text = "Reach me at theo@example.com or 415-555-0199 near 123 Market Street or @theo_ig";
        let v = PiiSanitizer::scan_text("public_human_blurb", text);
        assert!(v.iter().any(|x| x.kind == PiiViolationKind::EmailAddress));
        assert!(v.iter().any(|x| x.kind == PiiViolationKind::PhoneNumber));
        assert!(v.iter().any(|x| x.kind == PiiViolationKind::StreetAddress));
        assert!(v.iter().any(|x| x.kind == PiiViolationKind::SocialHandle));
    }

    #[test]
    fn allows_clean_romantic_blurb() {
        let text = "Loves Sunday farmers markets, espresso, and hiking coastal trails.";
        assert!(PiiSanitizer::scan_text("public_human_blurb", text).is_empty());
    }
}
