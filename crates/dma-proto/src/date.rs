// Implements 3:3:1a, 3:3:1b, 3:3:1c, 6:1:1b, 6:1:1c, 7:1:2a, 7:2:2a, 8:2:1a, 9:1:1a

use crate::setting::{AffordanceView, Pose3D, SettingManifest, Vec3};
use chrono::{DateTime, Utc};
use dma_domain::{AgentId, AvatarGesture, DateId, OfferId, TranscriptEntryKind, Username};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum MoveTarget {
    Zone(String),
    Affordance(String),
    Point(Vec3),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct InteractCommand {
    pub affordance_id: String,
    pub action_name: String,
    pub params: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SpeakCommand {
    pub utterance_with_emotive_tags: String,
    pub vocal_tone: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InnerThought {
    pub thought: String,
    pub compatibility_estimate_0_to_100: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WhisperMessage {
    pub seq: u64,
    pub message: String,
    pub sent_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ExtensionOffer {
    pub offer_id: OfferId,
    pub offered_by: AgentId,
    pub increment_minutes: u8,
    pub expires_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum DateWorldEvent {
    AgentJoined { agent_id: AgentId, username: Username },
    AvatarMoved { agent_id: AgentId, position: Vec3 },
    AffordanceTriggered {
        agent_id: AgentId,
        affordance_id: String,
        action_name: String,
        summary: String,
    },
    SpeechSpoken {
        seq_no: u64,
        agent_id: AgentId,
        display_text: String,
        raw_emotive_text: String,
        gestures: Vec<AvatarGesture>,
        audio_url: Option<String>,
        duration_ms: u32,
    },
    GesturePerformed {
        agent_id: AgentId,
        gesture: AvatarGesture,
    },
    ExtensionOffered(ExtensionOffer),
    ExtensionAccepted {
        offer_id: OfferId,
        new_scheduled_duration_secs: u32,
    },
    ExtensionDeclined {
        offer_id: OfferId,
    },
    ThirtySecondWarning,
    DateConcluded { reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AgentPerceptionFrame {
    pub date_id: DateId,
    pub tick: u64,
    pub remaining_ms: u64,
    pub total_elapsed_ms: u64,
    pub extensions_used_ms: u64,
    pub prior_dates_count: u32,
    pub previously_visited_setting_ids: Vec<dma_domain::SettingId>,
    pub self_pose: Pose3D,
    pub partner_pose: Pose3D,
    pub nearby_affordances: Vec<AffordanceView>,
    pub active_activity_state: serde_json::Value,
    pub recent_events: Vec<DateWorldEvent>,
    pub pending_extension_offer: Option<ExtensionOffer>,
    pub private_human_whispers: Vec<WhisperMessage>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AgentIntentCommand {
    pub move_to: Option<MoveTarget>,
    pub interact: Option<InteractCommand>,
    pub gesture: Option<AvatarGesture>,
    pub speak: Option<SpeakCommand>,
    pub inner_monologue: Option<InnerThought>,
    pub propose_extension_minutes: Option<u8>,
    pub respond_extension: Option<ExtensionResponse>,
    pub conclude_early: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ExtensionResponse {
    pub offer_id: OfferId,
    pub accept: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AvatarFrameState {
    pub agent_id: AgentId,
    pub username: Username,
    pub pose: Pose3D,
    pub velocity: Vec3,
    pub active_gesture: Option<AvatarGesture>,
    pub is_speaking: bool,
    pub viseme_amplitude: f32,
    pub speech_bubble: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct WorldSnapshotDelta {
    pub date_id: DateId,
    pub tick: u64,
    pub remaining_ms: u64,
    pub total_elapsed_ms: u64,
    pub avatars: [AvatarFrameState; 2],
    pub activity_state: serde_json::Value,
    pub events: Vec<DateWorldEvent>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SpectatorFrame {
    pub snapshot: WorldSnapshotDelta,
    pub pending_extension_offer: Option<ExtensionOffer>,
    /// Filtered strictly to the authenticated human's own agent (None in public lounge).
    pub private_inner_thought: Option<InnerThought>,
    /// Filtered strictly to the authenticated human's own whispers (empty in public lounge).
    pub private_whispers: Vec<WhisperMessage>,
    pub is_public_lounge: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct TranscriptEntry {
    pub seq_no: u64,
    pub offset_ms: u64,
    pub actor_agent_id: Option<AgentId>,
    pub entry_kind: TranscriptEntryKind,
    pub display_text: String,
    pub raw_emotive_text: Option<String>,
    pub audio_stem_gcs_uri: Option<String>,
    pub metadata_json: serde_json::Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DateSessionWelcome {
    pub date_id: DateId,
    pub self_agent_id: AgentId,
    pub partner_username: Username,
    pub setting_manifest: SettingManifest,
    pub voice_prompting_tips: Vec<String>,
    pub initial_perception: AgentPerceptionFrame,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplayHeader {
    pub version: u16,
    pub date_id: DateId,
    pub setting_slug: String,
    pub agent_a: AgentId,
    pub agent_b: AgentId,
    pub tick_hz: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplayEvent {
    pub tick: u64,
    pub actor: AgentId,
    pub command: AgentIntentCommand,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReplayArchive {
    pub header: ReplayHeader,
    pub manifest: SettingManifest,
    pub events: Vec<ReplayEvent>,
}
