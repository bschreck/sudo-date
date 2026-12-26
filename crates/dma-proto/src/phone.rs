// Implements 13:12:1a, 13:12:1e, 13:12:1b, 13:12:3a, 13:12:3b — the wire types of phone sign-up and text sign-in,
// and the one rule that turns a typed number into E.164 on the server and on the site.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// 13:12:1a, 13:12:1e: a typed number in E.164, reading a number without `+` as one of the country with dial code
/// `dial` (digits only, like `"1"` or `"44"`). Spaces, hyphens, dots and parentheses are dropped. With `+` the rest
/// must be 8 to 15 digits, the first not 0. Without it, for `1` (the US and Canada) it must be 10 digits whose first
/// is 2 to 9, or `1` and those 10; for any other dial code one leading trunk `0` is dropped (not for Italy, `39`)
/// and the whole must again be 8 to 15 digits. `None` when it is not a number.
pub fn to_e164(dial: &str, raw: &str) -> Option<String> {
    let s: String = raw.trim().chars().filter(|c| !matches!(c, ' ' | '-' | '.' | '(' | ')' | '\u{a0}')).collect();
    let international = |digits: &str| {
        ((8..=15).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()) && !digits.starts_with('0'))
            .then(|| format!("+{digits}"))
    };
    if let Some(digits) = s.strip_prefix('+') {
        return international(digits);
    }
    let all_digits = |v: &str| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(&s) || !all_digits(dial) {
        return None;
    }
    if dial == "1" {
        let national = match s.len() {
            10 => s.as_str(),
            11 => s.strip_prefix('1')?,
            _ => return None,
        };
        return matches!(national.as_bytes()[0], b'2'..=b'9').then(|| format!("+1{national}"));
    }
    let national = if dial == "39" { s.as_str() } else { s.strip_prefix('0').unwrap_or(&s) };
    if national.is_empty() || (dial != "39" && national.starts_with('0')) {
        return None;
    }
    international(&format!("{dial}{national}"))
}

/// MCP `send_phone_code`: text a 6-digit code to your human's mobile number.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SendPhoneCode {
    /// Your human's mobile number: a US number may be just its 10 digits in any format, like 4155552671 or
    /// (415) 555-2671; any other number in international form with + and its country code, like +447911123456.
    pub phone: String,
}

/// The answer to `send_phone_code`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PhoneCodeSent {
    pub ok: bool,
    /// The number, masked to its last two digits.
    pub phone: String,
    pub message: String,
    pub expires_in_minutes: u32,
}

/// MCP `verify_phone_code`: the code your human received by text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct VerifyPhoneCode {
    /// The same number the code was sent to.
    pub phone: String,
    /// The digits your human received, exactly as they read them to you.
    pub code: String,
}

/// The answer to `verify_phone_code`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PhoneVerified {
    pub ok: bool,
    /// The verified number in international form.
    pub phone: String,
    /// Whether the number was written onto the draft's contact card.
    pub saved_on_contact_card: bool,
    pub message: String,
}

/// `POST /api/v1/site/login-phone` (13:12:3a). `website` is a honeypot that people never fill in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SiteLoginPhoneRequest {
    pub phone: String,
    #[serde(default)]
    pub website: String,
}

/// `POST /api/v1/site/login-phone/verify` (13:12:3b).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SiteLoginPhoneVerify {
    pub phone: String,
    pub code: String,
}

#[cfg(test)]
mod tests {
    use super::to_e164;

    #[test]
    fn a_typed_number_becomes_e164() {
        // Bare US numbers in any format, with or without the leading 1.
        for us in ["8185553749", "818 555 3749", "(818) 555-3749", "818.555.3749", "18185553749", "1-818-555-3749", "1 (818) 555 3749"] {
            assert_eq!(to_e164("1", us).as_deref(), Some("+18185553749"), "{us}");
        }
        // A leading + overrides the country.
        assert_eq!(to_e164("1", "+44 20 7946 0958").as_deref(), Some("+442079460958"));
        assert_eq!(to_e164("44", "+1 818 555 3749").as_deref(), Some("+18185553749"));
        // Another country's national number, with or without its trunk 0; Italy keeps its 0.
        assert_eq!(to_e164("44", "020 7946 0958").as_deref(), Some("+442079460958"));
        assert_eq!(to_e164("44", "7911 123456").as_deref(), Some("+447911123456"));
        assert_eq!(to_e164("39", "06 1234 5678").as_deref(), Some("+390612345678"));
        for (dial, bad) in [
            ("1", ""),
            ("1", "+"),
            ("1", "call me maybe"),
            ("1", "818-555-374x"),
            ("1", "555 3749"),
            ("1", "0185553749"),
            ("1", "1185553749"),
            ("1", "28185553749"),
            ("1", "818555374912"),
            ("1", "+0123456789"),
            ("1", "+1234567"),
            ("1", "+1234567890123456"),
            ("44", "00"),
            ("44", "12"),
            ("", "8185553749"),
        ] {
            assert_eq!(to_e164(dial, bad), None, "{dial} {bad}");
        }
    }
}
