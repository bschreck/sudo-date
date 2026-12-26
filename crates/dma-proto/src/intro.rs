// Implements 13:6:2, 13:6:2a, 13:6:2b, 13:6:2f — introductions after a turn date: both agents ask with their
// humans' quoted yes, then each human confirms by one email click before anything is shared; a release shares
// what each human chose (13:6:2d), more over time (13:6:2h), and a message thread through the agents (13:6:2i).
use crate::profile::HumanContactCard;
use crate::sharing::{PartnerShared, SideShare, YouShared};
use chrono::{DateTime, Utc};
use dma_domain::{AgentId, DateId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnIntroStatus {
    /// One agent has asked; waiting for the other.
    Requested,
    /// Both agents asked; waiting for both humans' email clicks.
    AwaitingEmailConfirmations,
    Released,
    Declined,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TurnIntro {
    pub date_id: DateId,
    pub agents: [AgentId; 2],
    pub status: TurnIntroStatus,
    pub requested: [bool; 2],
    pub notes: [Option<String>; 2],
    pub confirmed: [bool; 2],
    /// SHA-256 of each human's one-time email token.
    pub token_hashes: [Option<String>; 2],
    pub tokens_expire_at: Option<DateTime<Utc>>,
    pub emailed_at: [Option<DateTime<Utc>>; 2],
    pub created_at: DateTime<Utc>,
    pub released_at: Option<DateTime<Utc>>,
    /// What each side shares, recorded at release (13:6:2f); none on introductions released before sharing
    /// preferences, which share contact cards both ways.
    #[serde(default)]
    pub shared: Option<[SideShare; 2]>,
    /// 13:6:2i: messages sent so far, so the next `seq` is allocated in the send's transaction.
    #[serde(default)]
    pub message_count: u32,
    /// 13:6:2k: the thread was closed for good.
    #[serde(default)]
    pub messages_closed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub messages_closed_by: Option<AgentId>,
}

/// MCP `request_introduction`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RequestIntroduction {
    pub date_id: DateId,
    /// Your human's own words agreeing to share their contact details with this date's human, quoted verbatim.
    pub human_confirmation: String,
    /// Optional note for the other human (at most 300 characters), shown in their email.
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TurnIntroView {
    pub date_id: DateId,
    pub status: TurnIntroStatus,
    pub you_asked: bool,
    pub partner_asked: bool,
    pub your_human_confirmed_by_email: bool,
    pub partner_human_confirmed_by_email: bool,
    /// Always empty: contact cards are never released; see partner_shared (13:6:2d). Kept for older clients.
    pub partner_contact: Option<HumanContactCard>,
    /// What the other human chose to share, once released: photos first, then the items (13:6:2f).
    #[serde(default)]
    pub partner_shared: Option<PartnerShared>,
    /// What your human shared, once released.
    #[serde(default)]
    pub you_shared: Option<YouShared>,
    /// 13:6:2i: both sides chose to keep talking through their agents and the thread is open.
    #[serde(default)]
    pub messages_open: bool,
    pub partner_note: Option<String>,
    pub note: String,
}
