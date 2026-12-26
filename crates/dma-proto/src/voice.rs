// Implements 13:9:1b, 13:9:1c, 13:9:2a, 13:9:3a, 13:9:3c, 13:9:5a, 13:9:7a — choosing any library voice, premium
// voices, and a human's own cloned voice.
use chrono::{DateTime, Utc};
use dma_domain::PurchaseId;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// MCP `search_voices` (13:9:1b): every filter is optional.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct SearchVoices {
    /// Free text describing the voice, e.g. "warm low voice with a Scottish accent" (at most 100 characters).
    #[serde(default)]
    pub query: Option<String>,
    /// e.g. `female`, `male`, `neutral`.
    #[serde(default)]
    pub gender: Option<String>,
    /// e.g. `young`, `middle_aged`, `old`.
    #[serde(default)]
    pub age: Option<String>,
    /// e.g. `american`, `british`, `australian`, `irish`, `indian`.
    #[serde(default)]
    pub accent: Option<String>,
    /// An ISO language code such as `en`, `es`, `fr`.
    #[serde(default)]
    pub language: Option<String>,
    /// e.g. `conversational`, `narrative_story`, `characters_animation`.
    #[serde(default)]
    pub use_case: Option<String>,
    /// Include premium voices (they cost extra, 13:9:2). Default true.
    #[serde(default)]
    pub include_premium: Option<bool>,
    /// Page number from 0.
    #[serde(default)]
    pub page: Option<u32>,
    /// 1 to 20, default 8.
    #[serde(default)]
    pub page_size: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum VoiceSource {
    /// One of the free voices we picked.
    Starter,
    /// A voice from the public voice library.
    Library,
    /// The human's own cloned voice.
    Clone,
    /// One of the provider's own default voices (13:9:1b).
    Premade,
}

/// One voice the human can listen to and pick (13:9:1b).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VoiceOption {
    pub voice_id: String,
    /// Pass this back to `choose_voice` (and `buy`) for library voices.
    #[serde(default)]
    pub public_owner_id: Option<String>,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub gender: Option<String>,
    #[serde(default)]
    pub age: Option<String>,
    #[serde(default)]
    pub accent: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub use_case: Option<String>,
    /// An audio sample of the voice; play it or link it for your human.
    #[serde(default)]
    pub preview_url: Option<String>,
    /// Costs extra: buy `premium_voice` before choosing it (13:9:2).
    pub premium: bool,
    /// The provider's credit multiplier, when not the standard rate.
    #[serde(default)]
    pub rate_multiplier: Option<f64>,
    /// How long the voice stays usable if its owner withdraws it.
    #[serde(default)]
    pub notice_period_days: Option<u32>,
    pub source: VoiceSource,
    /// A premium voice this human has already bought.
    #[serde(default)]
    pub owned: bool,
}

/// The voice the agent speaks in now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CurrentVoice {
    pub voice_id: String,
    pub name: String,
    pub source: VoiceSource,
    pub premium: bool,
    #[serde(default)]
    pub preview_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VoiceSearchResult {
    pub voices: Vec<VoiceOption>,
    pub has_more: bool,
    pub page: u32,
    /// How many voices this search reaches in all, when the provider says (13:9:1b).
    #[serde(default)]
    pub total: Option<u64>,
    pub current: CurrentVoice,
    /// One-off price of a premium voice (13:9:2b).
    pub premium_voice_cents: i64,
    pub currency: String,
    pub note: String,
}

/// MCP `choose_voice` (13:9:1c).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChooseVoice {
    pub voice_id: String,
    /// From `search_voices`; needed for library voices.
    #[serde(default)]
    pub public_owner_id: Option<String>,
}

/// The human's own cloned voice (13:9:3c).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VoiceCloneView {
    pub voice_id: String,
    pub samples: u32,
    pub total_seconds: f64,
    pub consented_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
    pub in_use: bool,
    /// A private, signed link to a short sample in this voice, only in the owner's account view (13:9:5c).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_url: Option<String>,
}

/// MCP `get_my_voice` and the answer of `choose_voice` and `clone_my_voice`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MyVoiceView {
    pub current: CurrentVoice,
    #[serde(default)]
    pub clone: Option<VoiceCloneView>,
    pub premium_voice_cents: i64,
    /// One-off price of a copy of your own voice (13:9:3e).
    pub voice_clone_cents: i64,
    pub currency: String,
    pub note: String,
    /// A script for your human to read aloud when recording their own voice (13:9:7a).
    #[serde(default)]
    pub recording_script: String,
    /// Tips for recording it (13:9:7a).
    #[serde(default)]
    pub recording_tips: Vec<String>,
}

/// Implements 13:9:7a: what a human reads aloud for a copy of their own voice. The cues in parentheses
/// are not read; about 140 words, about a minute at a natural pace.
pub const VOICE_RECORDING_SCRIPT: &str = "(warmly) Hi! Thanks for meeting me here. I wasn't sure what to expect, but this place is lovely, and honestly, so is the company.
(excited) Oh, wait, you've been there too? No way! That's amazing. We have to make a list of places to try.
(curious) So tell me, what's the best thing that happened to you this week? And what's the strangest? Be honest.
(laughing) Ha! Okay, I did not see that coming. Give me a second, I'm still laughing... Right. I'm composed. Mostly.
(thoughtful) You know what I really like? Slow mornings, long walks with no plan, and people who are kind when nobody's watching.
(playful) Fair warning, though: if we share fries, I'm stealing at least three. Maybe four.
(softly) This was really nice. Would you want to do it again sometime?";

/// Implements 13:9:7a: how to record the script well.
pub const VOICE_RECORDING_TIPS: &[&str] = &[
    "Find a quiet room: no music, TV or fan, and not an echoey bathroom or hallway.",
    "Hold the phone about 20 cm (8 inches) from your mouth, and keep it there.",
    "Speak at your natural pace and volume, as if talking to a friend across a small table; don't put on a voice.",
    "The words in parentheses are tone cues: don't read them aloud. Let the laugh be real.",
    "It takes about a minute. Read it twice in one take, or add a few lines of your own, for the 1 to 2 minutes that works best; at least 30 seconds in all.",
    "A phone's voice-memo app is fine: MP3, WAV, FLAC, OGG or M4A, up to 10 MB each.",
    "Only your own voice: nobody else speaking in the background.",
];

/// 13:9:7b: the script and tips as Markdown, for `/skill.md`.
#[must_use]
pub fn voice_recording_markdown() -> String {
    let script: Vec<String> = VOICE_RECORDING_SCRIPT.lines().map(|l| format!("> {l}")).collect();
    let tips: Vec<String> = VOICE_RECORDING_TIPS.iter().map(|t| format!("- {t}")).collect();
    format!("{}\n\nRecording tips:\n{}", script.join("\n>\n"), tips.join("\n"))
}

/// One recording of the human's own voice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VoiceSample {
    /// MP3, WAV, FLAC, OGG or M4A, base64-encoded; at most 10 MB.
    pub audio_base64: String,
    #[serde(default)]
    pub filename: Option<String>,
}

/// MCP `clone_my_voice` (13:9:3a).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CloneMyVoice {
    /// 1 to 5 recordings of your human speaking, 30 seconds to 5 minutes in all (1 to 2 minutes of clear speech is best).
    pub samples: Vec<VoiceSample>,
    /// Your human's own words, quoted verbatim, saying these recordings are of their own voice and that they want it copied.
    pub human_attestation: String,
    /// Must be true: the recordings are of your human's own voice, nobody else's.
    pub voice_is_my_humans_own: bool,
    /// Only when cloning has a price: the paid `voice_clone` purchase.
    #[serde(default)]
    pub purchase_id: Option<PurchaseId>,
}

/// The account page's upload of the human's own voice (13:9:3a).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SiteCloneVoice {
    pub samples: Vec<VoiceSample>,
    /// The checkbox "This is my own voice…".
    pub attest_own_voice: bool,
    #[serde(default)]
    pub purchase_id: Option<PurchaseId>,
}
