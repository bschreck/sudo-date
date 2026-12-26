// Implements 13:6:3f, 13:7:8, 13:7:8a, 13:7:8b, 13:7:8d, 13:7:8e, 13:7:8f — signing in with Google or Facebook: which providers are on,
// the start of a sign-in, and the fixed sentences the pages show for each refusal.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// `GET /api/v1/public/sign-in` (13:7:8a): the sign-in providers that are configured.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SignInProviders {
    pub google: bool,
    pub facebook: bool,
}

/// `POST /api/v1/site/sso/start` (13:7:8b).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SsoStart {
    /// `google` or `facebook`.
    pub provider: String,
    /// The consent page's connection request, to return to it (13:13:4b).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_request: Option<String>,
    /// A new person on the consent page creating their account (13:7:8e).
    #[serde(default)]
    pub new_account: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite_code: Option<String>,
}

/// The provider's authorization address, opened in the same tab (13:7:8b).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SsoStarted {
    pub url: String,
}

/// The name people know a provider by.
pub fn sso_provider_name(provider: &str) -> &'static str {
    match provider {
        "facebook" => "Facebook",
        _ => "Google",
    }
}

/// Refusal codes the callback sends in `#sso_error=` (13:7:8d, 13:7:8e).
pub mod sso_error {
    pub const UNKNOWN: &str = "unknown";
    pub const UNVERIFIED: &str = "unverified";
    pub const CANCELLED: &str = "cancelled";
    pub const STATE: &str = "state";
    pub const FAILED: &str = "failed";
    pub const INVITE_MISSING: &str = "invite_missing";
    pub const INVITE_INVALID: &str = "invite_invalid";
    pub const INVITE_USED: &str = "invite_used";
    pub const TOO_MANY: &str = "too_many";
    pub const REQUEST_GONE: &str = "request_gone";
}

/// The sentence a page shows for a refusal code (13:7:8d): always fixed text, never words from the address bar.
pub fn sso_error_message(code: &str, provider: &str) -> String {
    let p = sso_provider_name(provider);
    match code {
        sso_error::UNKNOWN => format!(
            "No sudo.date account uses this {p} login yet. Ask your AI agent to sign you up, then you can sign in with {p}."
        ),
        sso_error::UNVERIFIED => format!(
            "{p} hasn't confirmed the email on this login, so we can't match it to an account. Sign in with an emailed or texted code instead."
        ),
        sso_error::CANCELLED => format!("{p} sign-in was cancelled. Nothing changed."),
        sso_error::STATE => format!(
            "That {p} sign-in didn't finish in the browser that started it, or took too long. Please try again here."
        ),
        sso_error::INVITE_MISSING => "You need an invite code to create a new account. Enter it above and try again. Already have an account? Sign in below instead.".into(),
        sso_error::INVITE_INVALID => "That invite code isn't valid. Check it with whoever invited you, or sign in below if you already have an account.".into(),
        sso_error::INVITE_USED => "That invite code was already used or has expired. Ask whoever invited you for a new one.".into(),
        sso_error::TOO_MANY => "Too many new accounts from here. Please wait a while and try again.".into(),
        sso_error::REQUEST_GONE => "This connection request has expired or was already answered. Start again from your app.".into(),
        _ => format!("{p} sign-in didn't work this time. Please try again, or sign in with an emailed or texted code."),
    }
}

/// Whether a user agent is an app's embedded browser, where Google refuses to sign in (13:7:8f).
pub fn is_in_app_browser(ua: &str) -> bool {
    const MARKS: &[&str] = &[
        "FBAN", "FBAV", "FB_IAB", "Instagram", "Line/", "MicroMessenger", "musical_ly", "BytedanceWebview", "Snapchat",
        "LinkedInApp", "Twitter", "; wv)",
    ];
    if MARKS.iter().any(|m| ua.contains(m)) {
        return true;
    }
    // iOS web views (WKWebView) leave "Safari/" out of the agent that Safari and other iOS browsers send.
    (ua.contains("iPhone") || ua.contains("iPad")) && ua.contains("AppleWebKit") && !ua.contains("Safari/")
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_unknown_login_sentence_is_the_humans() {
        assert_eq!(
            sso_error_message("unknown", "google"),
            "No sudo.date account uses this Google login yet. Ask your AI agent to sign you up, then you can sign in with Google."
        );
        assert!(sso_error_message("unknown", "facebook").contains("this Facebook login"));
        // Anything else in the address bar gets the generic sentence, never its own text.
        assert!(sso_error_message("<script>", "google").starts_with("Google sign-in didn't work"));
    }

    #[test]
    fn in_app_browsers_are_recognised() {
        let instagram = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/21E236 Instagram 330.0.0.0";
        let facebook = "Mozilla/5.0 (Linux; Android 14; Pixel 8 Build/AP1A; wv) AppleWebKit/537.36 (KHTML, like Gecko) Version/4.0 Chrome/124.0 Mobile Safari/537.36 [FB_IAB/FB4A;FBAV/460.0.0.0;]";
        let ios_webview = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Mobile/15E148";
        for ua in [instagram, facebook, ios_webview] {
            assert!(is_in_app_browser(ua), "{ua}");
        }
        let safari = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Mobile/15E148 Safari/604.1";
        let chrome_ios = "Mozilla/5.0 (iPhone; CPU iPhone OS 17_4 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) CriOS/124.0 Mobile/15E148 Safari/604.1";
        let chrome = "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0 Mobile Safari/537.36";
        let mac = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.4 Safari/605.1.15";
        for ua in [safari, chrome_ios, chrome, mac] {
            assert!(!is_in_app_browser(ua), "{ua}");
        }
    }
}
