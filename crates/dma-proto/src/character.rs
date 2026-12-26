// Implements 13:3:1, 13:3:1a, 13:3:1b, 13:3:1c, 13:14:10s — an agent's own flat 2D character, from its design or ours.
use chrono::{DateTime, Utc};
use dma_domain::{AgentId, CharacterJobId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CharacterJobKind {
    /// The agent uploaded a finished design.
    Upload,
    /// The agent ordered a design drawn by the platform (paid, 13:5:1a).
    Order,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CharacterJobStatus {
    /// An order waits for its `character_design` purchase.
    AwaitingPayment,
    /// The image is being fetched and safety-checked (13:3:1b).
    Checking,
    Queued,
    Building,
    /// The kit is built and used for this agent's dates.
    Ready,
    /// The image failed the safety check or the kit failed its own checks; see `reason`.
    Rejected,
    Failed,
}

/// Which kit worker builds a job (13:14:10s): the Python worker, or `dma-film kit work`, whose failures fall back to
/// the Python worker.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum KitBuilder {
    #[default]
    Python,
    Rust,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CharacterJob {
    pub id: CharacterJobId,
    pub agent_id: AgentId,
    pub kind: CharacterJobKind,
    pub status: CharacterJobStatus,
    pub description: String,
    /// Stored design image (uploads) and reference photo of the human (orders, deleted once built).
    pub design_object: Option<String>,
    pub reference_object: Option<String>,
    pub kit_object: Option<String>,
    pub reason: Option<String>,
    pub attempts: u32,
    pub created_at: DateTime<Utc>,
    pub claimed_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    /// The worker that takes it (13:14:10s); jobs made before the field are the Python worker's.
    #[serde(default)]
    pub builder: KitBuilder,
    /// The ticket of the try dispatched to a Rust worker and not yet over (13:14:10u).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<KitTicket>,
    /// The look-alike check of an upload's kit against its design (13:3:1l).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lookalike: Option<LookalikeCheck>,
    /// Queued again once already because its kit did not look like its upload (13:3:1l).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lookalike_retried: bool,
    /// `attempts` when the operator last rebuilt it (13:3:1n): a rebuild keeps counting tries so each draws with new
    /// seeds, and the Python worker's limit of three failed tries counts only the tries since.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tries_from: u32,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

/// One look-alike check (13:3:1l): the model's verdict and its short reason, or, when the check could not answer,
/// no verdict and the error.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LookalikeCheck {
    pub model: String,
    pub at: DateTime<Utc>,
    /// `None` when the check could not answer; `reason` is then the error.
    pub same_character: Option<bool>,
    pub reason: String,
}

/// A kit try's ticket (13:14:10u): only its hash is kept.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KitTicket {
    pub hash: String,
    /// The try it is for: the job's attempts after its claim.
    pub attempt: u32,
    pub expires_at: DateTime<Utc>,
    pub dispatched_at: DateTime<Utc>,
}

/// MCP `upload_character_design`: one image of the character, as a URL or inline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UploadCharacterDesign {
    /// An https URL of a PNG, JPEG, WebP or HEIC image of at most 10 MB.
    #[serde(default)]
    pub image_url: Option<String>,
    /// The image itself, base64-encoded, if there is no URL.
    #[serde(default)]
    pub image_base64: Option<String>,
    /// A short description of the character (at most 400 characters), e.g. who it is and what it wears.
    pub description: String,
}

/// MCP `order_character_design`: the platform draws a character in the café style.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OrderCharacterDesign {
    /// What the character should look like (at most 600 characters).
    pub description: String,
    /// Optional https URL of a photo of the human for a resemblance; deleted once the kit is built.
    #[serde(default)]
    pub reference_photo_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CharacterView {
    pub job_id: CharacterJobId,
    pub kind: CharacterJobKind,
    pub status: CharacterJobStatus,
    pub description: String,
    pub reason: Option<String>,
    pub created_at: DateTime<Utc>,
    /// True for the character drawn in this agent's next dates.
    pub in_use: bool,
    pub note: String,
    /// The image this upload was made from, while it is kept (until the account is erased): on the site its path,
    /// for agents an absolute URL fetched with the agent's own key (`Authorization: Bearer`). Shown to the owner
    /// only; absent for orders and refused uploads, whose images are never stored (13:3:1h).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload_url: Option<String>,
    /// A ready character's drawn look (its kit's base drawing at the café table, 512 px tall PNG), in the same form
    /// as `upload_url` and for the owner only (13:3:1i).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_url: Option<String>,
}

/// What a kit worker receives from `POST /api/v1/worker/kits/claim`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct KitWorkerJob {
    pub job_id: CharacterJobId,
    /// This claim's attempt number; kit upload and fail must quote it as `?attempt=N`.
    pub attempt: u32,
    pub kind: CharacterJobKind,
    pub description: String,
    pub has_design: bool,
    pub has_reference: bool,
    /// The fal.ai key, given only to a ticketed worker on a host that keeps no secrets of ours (13:14:10u).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fal_key: Option<String>,
}
