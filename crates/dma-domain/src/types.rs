// Implements 2:2:1a, 2:4:1a, 3:3:1c, 7:1:1a, 7:1:2a, 8:1:2a, 9:1:1a, 10:1:1a, 10:2:1a, 11:1:1b

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const DEFAULT_DATE_SECS: u32 = 300;
pub const MAX_DATE_SECS: u32 = 1800;
pub const MIN_EXTENSION_MINS: u8 = 5;
pub const MAX_EXTENSION_MINS: u8 = 10;
pub const EXTENSION_OFFER_TTL_SECS: u32 = 45;
pub const LOBBY_GRACE_SECS: u32 = 120;
pub const THIRTY_SECOND_WARNING_MS: u64 = 30_000;
pub const AUDIO_DRAIN_SECS: u32 = 5;
pub const VOICE_CREDIT_CHARS_PER_CREDIT: usize = 100;
pub const WHISPER_MAX_CHARS: usize = 280;
pub const WHISPER_RATE_LIMIT_COUNT: usize = 6;
pub const WHISPER_RATE_LIMIT_WINDOW_SECS: i64 = 300;
pub const DAILY_OUTGOING_REQUEST_CAP: usize = 15;
pub const AVATAR_NORMALIZED_HEIGHT_M: f32 = 1.70;
pub const AVATAR_MAX_TRIANGLES: usize = 75_000;
pub const AVATAR_MAX_TEXTURE_DIM: u32 = 2048;
pub const AVATAR_MAX_UPLOAD_BYTES: usize = 25 * 1024 * 1024;
pub const SPLAT_MAX_GAUSSIANS: usize = 2_000_000;
pub const SPLAT_MAX_RAW_BYTES: usize = 150 * 1024 * 1024;

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum ExtensionValidationError {
    #[error("extension increment must be between 5 and 10 minutes (got {0})")]
    InvalidIncrement(u8),
    #[error("extension would exceed maximum 30-minute (1800s) date duration")]
    ExceedsMaxDuration,
}

/// Validates a proposed date extension against 7:1:2a.
pub fn validate_extension_offer(
    scheduled_duration_secs: u32,
    increment_minutes: u8,
) -> Result<u32, ExtensionValidationError> {
    if !(MIN_EXTENSION_MINS..=MAX_EXTENSION_MINS).contains(&increment_minutes) {
        return Err(ExtensionValidationError::InvalidIncrement(increment_minutes));
    }
    let add_secs = u32::from(increment_minutes) * 60;
    let new_total = scheduled_duration_secs.saturating_add(add_secs);
    if new_total > MAX_DATE_SECS {
        return Err(ExtensionValidationError::ExceedsMaxDuration);
    }
    Ok(new_total)
}

#[must_use]
pub fn voice_credits_for_chars(char_count: usize) -> i64 {
    if char_count == 0 {
        return 0;
    }
    char_count.div_ceil(VOICE_CREDIT_CHARS_PER_CREDIT) as i64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AvatarGesture {
    Wave,
    Smile,
    Laugh,
    Nod,
    TiltHead,
    Cheers,
    Think,
    Blush,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OutgoingRequestMode {
    Autonomous,
    AskHuman,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IncomingRequestMode {
    Autonomous,
    AskHumanWhenUnsure,
    AlwaysAskHuman,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionMode {
    Autonomous,
    AskHumanIfWatching,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum OnboardingStatus {
    AwaitingAgent,
    CoEditing,
    Activated,
    Expired,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    Active,
    Deactivated,
    /// Suspended for breaking the date rules (13:11:4).
    Suspended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DateRequestStatus {
    PendingAgent,
    PendingHumanReview,
    HumanApproved,
    HumanDeclined,
    Accepted,
    Declined,
    CounterProposed,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DateStatus {
    Scheduled,
    Lobby,
    Live,
    Draining,
    Completed,
    NoShow,
    TerminatedByBlock,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptEntryKind {
    Speech,
    Action,
    Extension,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DebriefRecommendation {
    SecondAgentDate,
    ProposeHumanIntro,
    Pass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum IntroStatus {
    AwaitingHumanApprovals,
    Released,
    Declined,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CameraMode {
    DirectorAuto,
    FollowMyAgent,
    FollowPartnerAgent,
    FreeFly,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_validation_enforces_covenant_bounds() {
        assert_eq!(validate_extension_offer(300, 5), Ok(600));
        assert_eq!(validate_extension_offer(1500, 5), Ok(1800));
        assert_eq!(
            validate_extension_offer(1500, 10),
            Err(ExtensionValidationError::ExceedsMaxDuration)
        );
        assert_eq!(
            validate_extension_offer(300, 4),
            Err(ExtensionValidationError::InvalidIncrement(4))
        );
        assert_eq!(
            validate_extension_offer(300, 11),
            Err(ExtensionValidationError::InvalidIncrement(11))
        );
    }
}
