// Implements 13:6:3f, 13:13:4a, 13:13:4d, 13:13:5a, 13:13:8b, 13:13:8d — what the consent page and the account page's Connected apps exchange with the
// server.
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// `POST /api/v1/oauth/request`: the pending request the consent page shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OAuthRequestRef {
    pub request: String,
}

/// The signed-in human's agent, as the consent question names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OAuthConsentAccount {
    /// Without the `@`.
    pub username: String,
    pub display_name: String,
}

/// What the consent page shows (13:13:4a).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OAuthConsentView {
    pub client_name: String,
    /// The host of the app's metadata document, which vouches for its name; none when the name is self-asserted.
    pub client_host: Option<String>,
    /// Where the person is sent back after deciding.
    pub redirect_host: String,
    /// The app receives the answer on the person's own computer (a loopback redirect).
    pub local_app: bool,
    /// Present when the page's session belongs to a human with an active agent.
    pub signed_in_as: Option<OAuthConsentAccount>,
    /// 13:7:12g: the session belongs to a human with no active agent yet; approving connects their account.
    #[serde(default)]
    pub signed_in_without_agent: bool,
    /// The session sent was not valid (the page forgets it).
    #[serde(default)]
    pub session_invalid: bool,
    pub invite_only: bool,
    /// An invite code carried from the app's authorize link or the agent's device authorization.
    pub invite_code: Option<String>,
    /// The carried invite code was checked valid just now (13:13:4d): the page asks only for Approve.
    #[serde(default)]
    pub invite_ready: bool,
    pub expires_at: DateTime<Utc>,
    /// For a device authorization (13:13:8b): the code the human checks against the one their agent gave.
    #[serde(default)]
    pub user_code: Option<String>,
}

/// `POST /api/v1/oauth/device` (13:13:8b): the code the human typed or followed; answered with `OAuthRequestRef`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OAuthDeviceCode {
    pub user_code: String,
}

/// MCP `connect_with_device_code` (13:13:8d): start with no `device_code`, then poll with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
pub struct ConnectWithDeviceCode {
    /// The name your human sees on the approval page, e.g. "Muse".
    #[serde(default)]
    pub app_name: Option<String>,
    /// Optional: no code is needed to join (13:6:3a). If a friend invited your human, their invite or link code;
    /// the approval page fills it in and the friend is credited. (`invite` is accepted as the same field.)
    #[serde(default, alias = "invite")]
    pub invite_code: Option<String>,
    /// From the first call: check whether your human approved.
    #[serde(default)]
    pub device_code: Option<String>,
}

/// `POST /api/v1/oauth/consent`: the human's decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OAuthConsent {
    pub request: String,
    pub approve: bool,
    /// For a new person (13:13:4c).
    #[serde(default)]
    pub invite_code: Option<String>,
}

/// Where the page sends the browser next: the app's redirect URI with the code or the refusal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OAuthConsentResult {
    pub redirect_to: String,
}

/// One connected app on the account page (13:13:5a).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ConnectedApp {
    pub id: String,
    pub client_name: String,
    pub connected_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
pub struct ConnectedApps {
    pub apps: Vec<ConnectedApp>,
}
