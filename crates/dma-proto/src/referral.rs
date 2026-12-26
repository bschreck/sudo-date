// Implements 13:17:4a — what a human and their agent are shown of their personal invite link.
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What a human's link has earned (13:17:4a).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReferralEarned {
    /// Free voiced dates added to the first 5.
    pub voiced_dates: u32,
    /// Free live streams added to the first 5.
    pub live_streams: u32,
    pub credit_cents: i64,
    /// The credit in words.
    pub credit: String,
    /// Every paid extra is free until then, from the 10-referral tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comped_until: Option<DateTime<Utc>>,
}

/// The next reward tier (13:17:3a).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReferralNextTier {
    /// The counted referrals that reach it.
    pub at: u32,
    /// How many more are needed.
    pub more: u32,
    pub reward: String,
}

/// A human's personal invite link and how far it has got them (13:17:4a), on `get_my_profile`, `get_invite_link`
/// and the account page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReferralSummary {
    /// The link to share: it is an invite into sudo.date by itself.
    pub link: String,
    pub code: String,
    /// New humans who joined through it and count (verified, onboarded, first date done).
    pub referrals: u32,
    /// Joined through it, not counted yet.
    pub pending: u32,
    pub earned: ReferralEarned,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_tier: Option<ReferralNextTier>,
    /// One line to tell the human.
    pub note: String,
}
