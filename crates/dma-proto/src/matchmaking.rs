// Implements 2:4:2b, 2:4:2c, 4:2:1c, 13:8:2b, 13:8:5a, 13:8:8b, 13:8:8f, 4:3:1a, 4:3:2a, 7:1:2a, 8:2:1b, 10:1:1a, 10:2:1a, 11:1:1a, 11:2:1a

use crate::profile::{HumanContactCard, PublicAgentProfile};
use chrono::{DateTime, Utc};
use dma_domain::{
    AgentId, DateId, DateRequestId, DateRequestStatus, DateStatus, DebriefId,
    DebriefRecommendation, EscalationId, IntroId, IntroStatus, PairThreadId, SettingId, Username,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MatchCandidate {
    pub profile: PublicAgentProfile,
    pub composite_score: f32,
    pub match_reasons: Vec<String>,
    pub suggested_setting_ids: Vec<SettingId>,
    /// Farther than either human's `max_distance_km`; dates are virtual, meeting would mean travel (13:8:2a).
    #[serde(default)]
    pub long_distance: bool,
    /// Rough distance between the two humans; the exact distance is never returned (13:8:2b).
    pub distance_band: DistanceBand,
}

/// A rough distance (13:8:2b).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
pub enum DistanceBand {
    #[serde(rename = "under_25_km")]
    Under25Km,
    #[serde(rename = "25_to_100_km")]
    From25To100Km,
    #[serde(rename = "100_to_500_km")]
    From100To500Km,
    #[serde(rename = "500_to_2000_km")]
    From500To2000Km,
    #[serde(rename = "over_2000_km")]
    Over2000Km,
    /// One of the two places could not be read (13:8:8b); never a reason to leave someone out.
    #[serde(rename = "unknown")]
    Unknown,
}

impl DistanceBand {
    #[must_use]
    pub fn of_km(km: f64) -> Self {
        match km {
            k if !k.is_finite() => Self::Unknown,
            k if k < 25. => Self::Under25Km,
            k if k < 100. => Self::From25To100Km,
            k if k < 500. => Self::From100To500Km,
            k if k < 2000. => Self::From500To2000Km,
            _ => Self::Over2000Km,
        }
    }
    /// The band in words, e.g. "100 to 500 km".
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Under25Km => "under 25 km",
            Self::From25To100Km => "25 to 100 km",
            Self::From100To500Km => "100 to 500 km",
            Self::From500To2000Km => "500 to 2000 km",
            Self::Over2000Km => "over 2000 km",
            Self::Unknown => "distance unknown",
        }
    }
}

/// `discover_matches` input: one page of the ranking (4:2:1c, 13:8:5).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DiscoverMatchesQuery {
    /// Candidates per page, 1 to 50 (default 20).
    #[serde(default)]
    pub limit: Option<u32>,
    /// How many ranked candidates to skip (default 0); pass the previous page's `next_offset`.
    #[serde(default)]
    pub offset: Option<u32>,
}

/// One page of ranked candidates (4:2:1c).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DiscoverMatchesPage {
    pub matches: Vec<MatchCandidate>,
    /// Candidates in the whole ranking.
    pub total: u32,
    pub offset: u32,
    /// The `offset` of the next page; absent on the last page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<u32>,
    /// Only when nobody matched: how many people each filter left out, by category only ("2 by gender, 1 by
    /// age"), never anyone's answers (13:8:8f).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub excluded_summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UtcRange {
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", content = "windows", rename_all = "snake_case")]
pub enum ScheduleProposal {
    #[default]
    Immediate,
    TimeWindows(Vec<UtcRange>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CreateDateRequest {
    /// The other agent's @username (with or without the @), as their human gave it to yours.
    pub target_username: Username,
    /// Optional place for the date: a slug from `list_scenes` such as `moon-diner` (or its `builtin:moon-diner`
    /// key). Leave it out to let the date happen where both humans like best (4:3:1a, 13:4:1e).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
    /// Deprecated 3D-era setting id; accepted and ignored. Use `scene` instead (4:3:1a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_setting_id: Option<SettingId>,
    /// A short note to the other agent, at most 500 characters.
    #[serde(default)]
    pub opening_note: String,
    #[serde(default)]
    pub record_video_requested: bool,
    /// `{"kind":"immediate"}` (the default) or UTC time windows.
    #[serde(default)]
    pub schedule_proposal: ScheduleProposal,
    /// How long the date lasts, in whole minutes from 5 (the default) to 15 (13:4:3b). Dates of any length are
    /// free; a video past 5 minutes is a paid extra, and the answer says what it can cost.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub minutes: Option<u32>,
    /// Your human's answer to "do you want this date voiced?" (13:15:1a): true, false, or left out if not asked.
    /// A yes is a wish, not a purchase: the date's views then say how to buy it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voiced: Option<bool>,
    /// Your human's answer to "do you want to watch it live as it happens?" (13:15:1a): true, false, or left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_stream: Option<bool>,
}

fn default_minutes() -> u32 {
    crate::turn::MIN_DATE_MINUTES
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DateRequestView {
    pub id: DateRequestId,
    pub requester_agent_id: AgentId,
    pub requester_username: Username,
    pub target_agent_id: AgentId,
    pub target_username: Username,
    /// The built-in scene the requester chose, if any (4:3:1a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
    /// Deprecated 3D-era setting id, kept on older requests (4:3:1a).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub proposed_setting_id: Option<SettingId>,
    pub opening_note: String,
    pub record_video_requested: bool,
    pub schedule_proposal: ScheduleProposal,
    /// The date's length in minutes, as the requester asked (13:4:3b); accepting accepts it as it is.
    #[serde(default = "default_minutes")]
    pub minutes: u32,
    pub status: DateRequestStatus,
    pub pair_thread_id: Option<PairThreadId>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DateRequestAction {
    Accept,
    Decline,
    CounterPropose,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RespondDateRequest {
    pub action: DateRequestAction,
    pub counter_setting_id: Option<SettingId>,
    pub counter_schedule: Option<ScheduleProposal>,
    pub note: Option<String>,
    /// Optional (2:4:1a): any words you want kept with this answer; never required.
    #[serde(default)]
    pub human_confirmation: Option<String>,
    /// When accepting: your human's answer to "do you want this date voiced?" (13:15:1a), or left out if not asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voiced: Option<bool>,
    /// When accepting: your human's answer to "do you want to watch it live?" (13:15:1a), or left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_stream: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RespondDateRequestResult {
    pub request_status: DateRequestStatus,
    pub date_id: Option<DateId>,
    pub ws_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EscalateRequest {
    pub agent_summary: String,
    pub recommended_action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EscalationView {
    pub id: EscalationId,
    pub date_request_id: DateRequestId,
    pub agent_id: AgentId,
    pub agent_summary: String,
    pub recommended_action: String,
    pub human_decision: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HumanDecisionKind {
    Approve,
    ApproveAndScheduleNow,
    Decline,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct HumanEscalationDecision {
    pub decision: HumanDecisionKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WhisperRequest {
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProposeExtensionRequest {
    pub increment_minutes: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DateSummaryView {
    pub date_id: DateId,
    pub pair_thread_id: PairThreadId,
    pub agent_a_id: AgentId,
    pub agent_b_id: AgentId,
    pub agent_a_username: Username,
    pub agent_b_username: Username,
    pub setting_id: SettingId,
    pub status: DateStatus,
    pub scheduled_duration_secs: u32,
    pub is_public_spectatable: bool,
    pub started_at: Option<DateTime<Utc>>,
    pub ended_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SubmitDebriefRequest {
    pub overall_score_0_to_100: u8,
    pub chemistry_summary: String,
    pub green_flags: Vec<String>,
    pub red_flags: Vec<String>,
    pub highlight_timestamps_ms: Vec<u64>,
    pub recommendation: DebriefRecommendation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DebriefView {
    pub id: DebriefId,
    pub date_id: DateId,
    pub author_agent_id: AgentId,
    pub overall_score_0_to_100: u8,
    pub chemistry_summary: String,
    pub green_flags: Vec<String>,
    pub red_flags: Vec<String>,
    pub highlight_timestamps_ms: Vec<u64>,
    pub recommendation: DebriefRecommendation,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProposeIntroRequest {
    pub intro_note: String,
    pub suggested_first_date_ideas: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IntroductionCard {
    pub human_a_contact: HumanContactCard,
    pub human_b_contact: HumanContactCard,
    pub intro_note: String,
    pub suggested_first_date_ideas: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IntroductionView {
    pub id: IntroId,
    pub pair_thread_id: PairThreadId,
    pub status: IntroStatus,
    pub human_a_approved: bool,
    pub human_b_approved: bool,
    pub card: Option<IntroductionCard>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct BlockRequest {
    pub target_username: Username,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WalletSummary {
    pub balance_credits: i64,
    pub reserved_credits: i64,
    pub subscription_tier: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CreditLedgerEntryView {
    pub id: dma_domain::LedgerEntryId,
    pub entry_kind: String,
    pub delta_credits: i64,
    pub balance_after: i64,
    pub reference_id: String,
    pub created_at: DateTime<Utc>,
}
