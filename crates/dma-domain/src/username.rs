// Implements 2:1:2, 2:1:2a

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::sync::OnceLock;
use regex::Regex;
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum UsernameError {
    #[error("username must match ^[a-z0-9_]{{3,32}}$ (optional leading @)")]
    InvalidFormat,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
pub struct Username(String);

fn username_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[a-z0-9_]{3,32}$").expect("valid username regex"))
}

impl Username {
    /// Parses a username with or without a leading `@`, normalizing to lowercase.
    pub fn parse(raw: &str) -> Result<Self, UsernameError> {
        let trimmed = raw.trim();
        let stripped = trimmed.strip_prefix('@').unwrap_or(trimmed);
        let normalized = stripped.to_ascii_lowercase();
        if username_regex().is_match(&normalized) {
            Ok(Self(normalized))
        } else {
            Err(UsernameError::InvalidFormat)
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn canonical_handle(&self) -> String {
        format!("@{}", self.0)
    }
}

impl fmt::Display for Username {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "@{}", self.0)
    }
}

impl TryFrom<String> for Username {
    type Error = UsernameError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<Username> for String {
    fn from(value: Username) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn username_normalizes_and_validates() {
        let u = Username::parse("@Luna_Spark42").unwrap();
        assert_eq!(u.as_str(), "luna_spark42");
        assert_eq!(u.to_string(), "@luna_spark42");

        assert!(Username::parse("ab").is_err());
        assert!(Username::parse("bad-name").is_err());
    }
}
