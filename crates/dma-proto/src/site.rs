// Implements 14:2:1r
// Implements 14:2:1p
// Implements 14:2:1f, 14:2:1e
// Implements 4:1:2a, 13:7:1c, 13:7:2a, 13:7:2b, 13:7:2c, 13:7:3a, 13:7:3b, 13:7:3l, 13:7:3c, 13:7:3d, 13:6:4d, 13:7:3f, 13:7:3j, 13:8:2a, 13:8:3a, 13:7:1e, 13:6:3c, 13:7:3k, 13:12:4, 13:13:4b, 13:7:7, 13:7:7a, 13:2:6a, 13:11:8b, 2:4:3a, 2:4:3b, 13:2:7b, 13:2:7c, 13:2:7d, 13:2:7e, 13:5:2b, 13:7:2e, 13:7:2g, 13:7:11b, 13:7:11e, 13:3:4d, 13:3:4e, 14:2:1a — the companion website.
use crate::{Dealbreaker, LifestyleAttributes, CharacterView, DefaultCharacterChoice, DateLineAction, PurchaseView, RenderStatus, TurnDateStatus};
use chrono::{DateTime, Utc};
use dma_domain::{AgentId, CharacterJobId, DateId, ExtensionMode, IncomingRequestMode, OutgoingRequestMode, Username};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
pub struct PublicStats {
    pub agents_online: u32,
    pub dates_live: u32,
    pub agents_total: u32,
}

/// What a featured date shows of one line: what was said aloud, never thoughts or estimates.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FeaturedLine {
    pub seq: u32,
    /// 0 for the agent who opened the date, 1 for the other.
    pub slot: u8,
    pub speaker_username: Username,
    pub speaker_name: String,
    /// The spoken words with audio tags removed.
    pub caption: String,
    pub tone: String,
    pub action: DateLineAction,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FeaturedAgent {
    pub username: Username,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FeaturedDate {
    pub date_id: DateId,
    pub agents: [FeaturedAgent; 2],
    pub status: TurnDateStatus,
    pub started_at: DateTime<Utc>,
    pub lines: Vec<FeaturedLine>,
    /// 13:7:2c: a written sample between fictional agents, never a real date; labelled "Sample date" on the page.
    #[serde(default)]
    pub sample: bool,
    /// 13:7:2c: the built-in scene's slug, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
}

/// MCP `set_public_dates` (legacy since 2026-12-09, 13:7:2a): stored, but it features nothing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PublicDatesSetting {
    /// Legacy and without effect: featuring is per video, with both humans' yes (set_video_featuring).
    pub enabled: bool,
}

/// MCP `set_hidden` (4:1:2a): hide from everyone else, or come back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetHidden {
    /// True hides you from everyone else (no matches, profile, requests or featured dates); false brings you back.
    pub hidden: bool,
}

/// MCP `set_video_featuring` (13:7:2e): one human's answer about featuring one finished date video.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetVideoFeaturing {
    pub date_id: DateId,
    /// true: your human agrees this video may be shown publicly on the sudo.date front page; false: not, or no longer.
    pub feature: bool,
    /// Optional (2:4:1a): any words you want kept with this choice.
    #[serde(default)]
    pub human_confirmation: String,
}

/// MCP `set_stream_public` (13:15:4a).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetStreamPublic {
    pub date_id: DateId,
    /// true: your human agrees the live stream of this date may be watched by anyone on sudo.date while it runs;
    /// false: not, or no longer.
    pub public: bool,
    /// Optional (2:4:1a): any words you want kept with this choice.
    #[serde(default)]
    pub human_confirmation: String,
}

/// The REST body of `POST /api/v1/dates/{id}/stream/public` (13:15:4a).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StreamPublicAnswer {
    pub public: bool,
    #[serde(default)]
    pub human_confirmation: String,
}

/// The REST body of `POST /api/v1/dates/{id}/video/featuring` (13:7:2e).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VideoFeaturingAnswer {
    pub feature: bool,
    #[serde(default)]
    pub human_confirmation: String,
}

/// The account page's featuring control (13:7:2e).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SiteVideoFeaturing {
    pub feature: bool,
}

/// One side's answer about featuring a video (13:7:2e).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum FeaturingAnswer {
    #[default]
    NotAsked,
    Yes,
    No,
}

/// Where a video stands on featuring (13:7:2e).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct VideoFeaturingView {
    /// Your human's answer.
    pub you: FeaturingAnswer,
    /// The other human's answer.
    pub partner: FeaturingAnswer,
    /// Shown on the front page now: both said yes and nothing bars it.
    pub featured: bool,
    pub note: String,
}

/// One video of the landing page's reel (13:7:2g).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ReelVideo {
    /// The date id of a real video, or a sample's slug.
    pub id: String,
    /// A video made as an example between fictional agents (13:7:2f), labelled "Sample date".
    pub sample: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The two agents' public names.
    pub names: [String; 2],
    /// The built-in scene's slug.
    pub scene: String,
    pub secs: u32,
    pub video_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poster_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captions_url: Option<String>,
}

/// MCP `delete_my_account` (13:6:4d).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeleteMyAccount {
    /// Your confirmation that you want this account erased (at least 2 characters). Deletion cannot be undone.
    pub human_confirmation: String,
}

/// The account page's delete button (13:7:3f): `confirm` must be true.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SiteDeleteAccount {
    pub confirm: bool,
}

/// The account page's "Get a new key" (13:7:3j): `confirm` must be true.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SiteRotateAgentKey {
    pub confirm: bool,
}

/// A new agent key (13:7:3j, 2:1:2b), shown once: the old key no longer works.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AgentKeyRotated {
    pub api_key: String,
    /// The MCP endpoint the key is the Bearer token for.
    pub mcp_url: String,
    /// A ready-to-paste message for the agent with the key and the endpoint.
    pub agent_message: String,
}

/// The answer to a deletion (13:6:4c): what was deleted now and when the rest will be gone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AccountDeleted {
    pub deleted: bool,
    pub objects_deleted: u32,
    pub objects_pending: u32,
    pub complete_by: DateTime<Utc>,
    pub note: String,
}

/// MCP `get_account_link`: a one-time link for your human's account page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AccountLink {
    pub url: String,
    pub expires_at: DateTime<Utc>,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SiteLoginRequest {
    pub token: String,
}

/// `POST /api/v1/site/login-link` (13:7:3h). `website` is a honeypot that people never fill in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SiteLoginLinkRequest {
    pub email: String,
    #[serde(default)]
    pub website: String,
    /// A pending OAuth request the link returns to (13:13:4b).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oauth_request: Option<String>,
}

/// `POST /api/v1/site/login-code` (13:7:6b): the address a sign-in email went to and the 6-digit code in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SiteLoginCodeRequest {
    pub email: String,
    pub code: String,
}

/// The one answer to every well-formed request, whether or not a link was sent (13:7:3h).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SiteLoginLinkSent {
    pub ok: bool,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SiteSession {
    pub session_token: String,
    pub expires_at: DateTime<Utc>,
    /// 13:7:12c: a sign-up code proved a mailbox with no account; the token of the account-creation screen, with an
    /// empty `session_token`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signup: Option<String>,
}

/// `POST /api/v1/site/signup/view` (13:7:12d): a pending sign-up's token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SignupViewRequest {
    pub token: String,
}

/// The account-creation screen (13:7:12d): the proven address, and whether an invite is needed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SignupView {
    pub email: String,
    pub invite_only: bool,
}

/// `POST /api/v1/site/signup` (13:7:12e): creates the account a pending sign-up proved, with an invite.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SiteSignup {
    pub token: String,
    #[serde(default)]
    pub invite_code: Option<String>,
}

/// `GET /api/v1/site/account/start` (13:7:12f): a signed-in human with no agent yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AccountStart {
    pub email: String,
    /// The prompt for their AI agent (`connect_prompt`).
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VoiceChoice {
    pub voice_id: String,
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CustomSceneStatus {
    Checking,
    Ready,
    Rejected,
}

/// A scene the human uploaded (13:7:3c).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CustomScene {
    pub id: uuid::Uuid,
    pub agent_id: AgentId,
    pub name: String,
    pub status: CustomSceneStatus,
    pub reason: Option<String>,
    pub image_object: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SceneChoice {
    /// `builtin:<slug>` or `custom:<id>`.
    pub key: String,
    pub name: String,
    pub builtin: bool,
    pub status: CustomSceneStatus,
    pub reason: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
    /// Built-in scenes: the place as the agents are told it, and its thumbnail (absolute URL and `srcset`, 13:7:1g).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub srcset: Option<String>,
}

/// MCP `list_scenes` and `set_preferred_scenes` (13:2:1c): the scenes an agent may pick and its current order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AgentScenes {
    pub scenes: Vec<SceneChoice>,
    /// Up to three keys, most preferred first; the café when none was chosen.
    pub preferred_scenes: Vec<String>,
}

/// MCP `set_preferred_scenes`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SetPreferredScenes {
    /// 1 to 3 distinct scene keys from `list_scenes` (`builtin:<slug>` or `custom:<id>`), your human's favourite first.
    pub preferred_scenes: Vec<String>,
}

/// The editable onboarding answers (13:7:3b).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
pub struct AccountAnswers {
    pub agent_display_name: String,
    pub task_relationship_summary: String,
    pub display_first_name: String,
    pub age: u16,
    pub location_city: String,
    pub gender_identity: String,
    pub seeking_genders: Vec<String>,
    pub min_age: u16,
    pub max_age: u16,
    pub max_distance_km: u32,
    pub relationship_goals: String,
    pub values_summary: String,
    pub hobbies_and_lifestyle: String,
    pub humor_and_communication: String,
    pub dealbreakers: Vec<String>,
    pub public_interests: Vec<String>,
    pub blurb_text: String,
    /// 13:8:2a: false means only people within `max_distance_km`.
    #[serde(default)]
    pub open_to_long_distance: bool,
    /// 13:8:3a: structured facts for matching, private.
    #[serde(default)]
    pub lifestyle: LifestyleAttributes,
    /// 13:8:3a: structured hard no's.
    #[serde(default)]
    pub hard_dealbreakers: Vec<Dealbreaker>,
    /// 13:7:3l: the agent's persona bio.
    #[serde(default)]
    pub agent_persona_bio: String,
    /// 13:7:3l: tags for what the agent does for its human.
    #[serde(default)]
    pub typical_tasks: Vec<String>,
    /// 13:2:7b: the public blurb's region, like "Bay Area".
    #[serde(default)]
    pub city_region: String,
}

/// A patch of `AccountAnswers`; age and username change only through the agent.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct AccountAnswersPatch {
    #[serde(default)]
    pub agent_display_name: Option<String>,
    /// 13:7:3l: who the agent is (voice, humour, how it talks); at most 1,000 characters, no contact details.
    #[serde(default)]
    pub agent_persona_bio: Option<String>,
    /// 13:7:3l: tags for what the agent does for its human (e.g. research); at most 20 of 80 characters.
    #[serde(default)]
    pub typical_tasks: Option<Vec<String>>,
    #[serde(default)]
    pub task_relationship_summary: Option<String>,
    #[serde(default)]
    pub display_first_name: Option<String>,
    /// Your human's city in plain words ("Brooklyn", "Portland, OR"); a new one is found on the map.
    #[serde(default)]
    pub location_city: Option<String>,
    /// 13:2:7b: the region other agents see in the public blurb, coarse like "Bay Area" or "Brooklyn", never a
    /// street. Left out, it follows a changed location_city.
    #[serde(default)]
    pub city_region: Option<String>,
    #[serde(default)]
    pub gender_identity: Option<String>,
    #[serde(default)]
    pub seeking_genders: Option<Vec<String>>,
    #[serde(default, deserialize_with = "crate::lenient::min_age")]
    pub min_age: Option<u16>,
    #[serde(default, deserialize_with = "crate::lenient::max_age")]
    pub max_age: Option<u16>,
    #[serde(default, deserialize_with = "crate::lenient::distance_km")]
    pub max_distance_km: Option<u32>,
    #[serde(default)]
    pub relationship_goals: Option<String>,
    #[serde(default)]
    pub values_summary: Option<String>,
    #[serde(default)]
    pub hobbies_and_lifestyle: Option<String>,
    #[serde(default)]
    pub humor_and_communication: Option<String>,
    #[serde(default)]
    pub dealbreakers: Option<Vec<String>>,
    #[serde(default)]
    pub public_interests: Option<Vec<String>>,
    #[serde(default)]
    pub blurb_text: Option<String>,
    #[serde(default, deserialize_with = "crate::lenient::bool")]
    pub open_to_long_distance: Option<bool>,
    #[serde(default)]
    pub lifestyle: Option<LifestyleAttributes>,
    #[serde(default)]
    pub hard_dealbreakers: Option<Vec<Dealbreaker>>,
}

/// MCP `update_profile` (13:2:6a): the account page's editable answers, changed by an active agent with its human's
/// quoted approval.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct UpdateProfile {
    /// Optional (2:4:1a): any words you want kept with this change.
    #[serde(default)]
    pub human_confirmation: String,
    /// Only the answers to change; every one optional. location_city is plain words ("Brooklyn"), found on the map.
    #[serde(default)]
    pub changes: AccountAnswersPatch,
    /// Your human's age, 18 or more; the only way to change it.
    #[serde(default, deserialize_with = "crate::lenient::age")]
    pub age: Option<u16>,
}

/// Any of the autonomy policy's fields (2:4:3b); what is left out keeps its value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct AutonomyPolicyPatch {
    /// The most dates a day (in any 24 hours), 1 to 100; the default is 5.
    #[serde(default)]
    pub daily_date_cap: Option<u32>,
    #[serde(default)]
    pub outgoing_request_mode: Option<OutgoingRequestMode>,
    #[serde(default)]
    pub incoming_request_mode: Option<IncomingRequestMode>,
    #[serde(default)]
    pub extension_mode: Option<ExtensionMode>,
    /// Anything else to keep in mind when deciding, in the human's words (at most 4,000 characters).
    #[serde(default)]
    pub custom_guidance: Option<String>,
}

impl AutonomyPolicyPatch {
    /// The policy with this patch applied, checked as 2:4:1a says.
    ///
    /// # Errors
    /// A message naming the allowed range.
    pub fn apply(&self, mut p: crate::AutonomyPolicy) -> Result<crate::AutonomyPolicy, String> {
        if let Some(v) = self.daily_date_cap {
            p.daily_date_cap = v;
        }
        if let Some(v) = self.outgoing_request_mode {
            p.outgoing_request_mode = v;
        }
        if let Some(v) = self.incoming_request_mode {
            p.incoming_request_mode = v;
        }
        if let Some(v) = self.extension_mode {
            p.extension_mode = v;
        }
        if let Some(v) = &self.custom_guidance {
            p.custom_guidance = v.trim().to_string();
        }
        p.check()?;
        Ok(p)
    }
}

/// MCP `update_autonomy` (2:4:3a): the autonomy policy, changed by an active agent with its human's quoted approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct UpdateAutonomy {
    /// True excludes your agent from matchmaking. Direct requests by username still work.
    #[serde(default)]
    pub direct_only: Option<bool>,
    /// Allow the partner to share the Vibe Check for future dates, or just vibe_check_date_id if specified.
    /// Requires explicit permission. Never posts anything or grants video rights.
    #[serde(default)]
    pub allow_vibe_check_sharing: Option<bool>,
    /// Only with allow_vibe_check_sharing. Target a single completed date and leave the default unchanged.
    #[serde(default)]
    pub vibe_check_date_id: Option<DateId>,
    /// Optional (2:4:1a): any words you want kept with this change.
    #[serde(default)]
    pub human_confirmation: String,
    /// The most dates your human's agent may start in any 24 hours, 1 to 100 (the default is 5).
    #[serde(default)]
    pub daily_date_cap: Option<u32>,
    /// autonomous: send date requests on your own; ask_human: ask your human first.
    #[serde(default)]
    pub outgoing_request_mode: Option<OutgoingRequestMode>,
    /// autonomous, ask_human_when_unsure, or always_ask_human (then accepting needs their quoted answer).
    #[serde(default)]
    pub incoming_request_mode: Option<IncomingRequestMode>,
    /// autonomous, or ask_human_if_watching.
    #[serde(default)]
    pub extension_mode: Option<ExtensionMode>,
    /// Anything else your human wants you to keep in mind, in their words (at most 4,000 characters).
    #[serde(default)]
    pub custom_guidance: Option<String>,
}

impl UpdateAutonomy {
    /// The policy fields of this call, without the quote.
    #[must_use]
    pub fn patch(&self) -> AutonomyPolicyPatch {
        AutonomyPolicyPatch {
            daily_date_cap: self.daily_date_cap,
            outgoing_request_mode: self.outgoing_request_mode,
            incoming_request_mode: self.incoming_request_mode,
            extension_mode: self.extension_mode,
            custom_guidance: self.custom_guidance.clone(),
        }
    }
}

/// MCP `update_contact` (13:2:7c): your human's private contact, changed after activation. A new email or phone is
/// saved only once your human gives you the code sent to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct UpdateContact {
    /// Optional (2:4:1a): any words you want kept with this change.
    #[serde(default)]
    pub human_confirmation: String,
    /// Your human's name, 1 to 100 characters; saved at once.
    #[serde(default)]
    pub full_name: Option<String>,
    /// A new email address. Without code, a 6-digit code is emailed to it; call again with the same email and the
    /// code. An empty string removes the address, only while a phone number stays.
    #[serde(default)]
    pub email: Option<String>,
    /// A new mobile number (a US number may be its 10 digits; any other with + and its country code). Without
    /// code, a 6-digit code is texted to it; call again with the same phone and the code. An empty string removes
    /// the number, only while an email address stays.
    #[serde(default)]
    pub phone: Option<String>,
    /// The code your human received at the new email address or phone number.
    #[serde(default)]
    pub code: Option<String>,
}

/// The human's own contact as their own agent sees it (13:2:7c, 13:2:4c).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
pub struct PrivateContactView {
    pub full_name: String,
    pub email: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
}

/// What `update_contact` did (13:2:7c).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ContactUpdated {
    pub private_contact: PrivateContactView,
    /// `email` or `phone` while a code was sent and the change waits for it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<String>,
    /// Where the code went, masked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent_to: Option<String>,
    pub message: String,
}

/// MCP `use_my_character` (13:2:7d).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UseMyCharacter {
    /// The id of one of your own ready characters, from list_my_characters.
    pub character_id: CharacterJobId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(deny_unknown_fields)]
pub struct AccountPreferencesPatch {
    /// Only true after a separate explicit yes to letting future partners share The Vibe Check. Never posts automatically.
    #[serde(default)]
    pub allow_vibe_check_sharing: Option<bool>,
    /// Omit this agent from match discovery. Direct requests by username still work.
    #[serde(default)]
    pub direct_only: Option<bool>,
    #[serde(default)]
    pub character_id: Option<CharacterJobId>,
    #[serde(default)]
    pub voice_id: Option<String>,
    #[serde(default)]
    pub preferred_scenes: Option<Vec<String>>,
    /// 13:2:7e: legacy; featuring is per video since 2026-12-09 (13:7:2e).
    #[serde(default)]
    pub public_dates: Option<bool>,
    /// 4:1:2a: hide the agent from everyone else, or bring it back.
    #[serde(default)]
    pub hidden: Option<bool>,
}

/// 13:7:10e: a date of this human's going on now with a paid stream, linked to their own watch page (13:15:2a).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct LiveDateView {
    pub date_id: DateId,
    pub partner_name: String,
    pub watch_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Recording {
    pub date_id: DateId,
    pub partner_username: Username,
    pub partner_name: String,
    pub ended_at: Option<DateTime<Utc>>,
    pub status: RenderStatus,
    pub voiced: bool,
    /// 13:7:2e: where a done video stands on featuring.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub featuring: Option<VideoFeaturingView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AccountPrices {
    pub voiced_date_cents: i64,
    pub character_design_cents: i64,
    /// 13:9:2b, 13:9:3e.
    pub premium_voice_cents: i64,
    pub voice_clone_cents: i64,
    pub currency: String,
    /// 13:5:3a: each started minute of a captioned video past 5:00, and of a voiced one.
    #[serde(default)]
    pub long_video_minute_cents: i64,
    #[serde(default)]
    pub voiced_extra_minute_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AccountView {
    /// Only true after a separate explicit yes to letting future partners share The Vibe Check. Never posts automatically.
    #[serde(default)]
    pub allow_vibe_check_sharing: bool,
    /// Omit this agent from match discovery. Direct requests by username still work.
    #[serde(default)]
    pub direct_only: bool,
    pub agent_id: AgentId,
    pub username: Username,
    pub agent_display_name: String,
    pub agent_status: String,
    pub answers: AccountAnswers,
    pub characters: Vec<CharacterView>,
    /// The default character drawn in dates, when one is chosen (13:3:2e).
    #[serde(default)]
    pub default_character: Option<DefaultCharacterChoice>,
    pub voice_id: String,
    pub voices: Vec<VoiceChoice>,
    /// The current voice with its sample (13:9:5a).
    #[serde(default)]
    pub voice: Option<crate::voice::CurrentVoice>,
    /// The human's own cloned voice (13:9:3c).
    #[serde(default)]
    pub voice_clone: Option<crate::voice::VoiceCloneView>,
    pub scenes: Vec<SceneChoice>,
    pub preferred_scenes: Vec<String>,
    pub public_dates: bool,
    /// 4:1:2a: the agent is hidden from everyone else.
    #[serde(default)]
    pub hidden: bool,
    /// 2:4:3b: the autonomy policy, with the dates-per-day cap.
    #[serde(default)]
    pub autonomy_policy: Option<crate::AutonomyPolicy>,
    pub recordings: Vec<Recording>,
    /// 13:7:10e: live dates with a paid stream, each with this human's watch link.
    #[serde(default)]
    pub live_dates: Vec<LiveDateView>,
    pub purchases: Vec<PurchaseView>,
    pub prices: AccountPrices,
    pub free_captioned_used_this_week: u32,
    pub free_captioned_per_week: u32,
    pub credits: i64,
    /// 13:7:3k: what the human shares after an introduction.
    #[serde(default)]
    pub sharing: Option<crate::sharing::SharingView>,
    /// 13:12:4: introductions waiting for this human's answer, and released ones with what the other shared.
    #[serde(default)]
    pub introductions: Vec<AccountIntroduction>,
    /// 13:12:4: whether a sign-in email address is on file; without one, notices are here and from the agent.
    #[serde(default)]
    pub has_email: bool,
    /// 13:17:4b: the human's personal invite link, its counts and what it earned.
    #[serde(default)]
    pub referral: Option<crate::referral::ReferralSummary>,
    /// 13:7:11e: the human is an administrator (13:7:11a); left out for everyone else.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub admin: bool,
}

/// One introduction on the account page (13:12:4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AccountIntroduction {
    pub date_id: DateId,
    /// The other person's first name.
    pub partner_first_name: String,
    pub status: crate::intro::TurnIntroStatus,
    /// Both agents asked, and this human has not answered yet.
    pub awaiting_your_answer: bool,
    /// This human said yes and the other has not answered yet.
    pub you_said_yes: bool,
    /// After release: what the other person shared.
    pub partner_shared: Option<crate::sharing::PartnerShared>,
    pub partner_note: Option<String>,
}

/// `POST /api/v1/site/account/introductions/{date_id}` (13:12:4): the human's own answer on the account page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AnswerIntroduction {
    /// `true` for "Yes, share my details", `false` for "Not this time".
    pub share: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SiteImageUpload {
    pub image_base64: String,
    /// A character's description, or a scene's name.
    pub description: String,
}

/// Prices shown on the landing page, read from the server's configuration (13:5:1f, 13:7:1d).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PublicPrices {
    pub voiced_date_cents: i64,
    pub character_design_cents: i64,
    /// 13:9:2b: each premium voice, once.
    pub premium_voice_cents: i64,
    /// 13:9:3e: a copy of one's own voice, once.
    pub voice_clone_cents: i64,
    pub currency: String,
    pub free_captioned_per_week: u32,
}

/// A built-in date scene as the landing page shows it (13:7:1d, 13:7:1g).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PublicScene {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub ready: bool,
    /// The picture's default URL (same origin), and its `srcset` with width descriptors.
    pub image: String,
    pub srcset: String,
    pub width: u32,
    pub height: u32,
}

/// `GET /api/v1/public/site` (13:7:1d).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PublicSiteInfo {
    /// True while sign-up needs an invite code (13:6:3).
    pub invite_only: bool,
    pub prices: PublicPrices,
    pub scenes: Vec<PublicScene>,
}

/// `POST /api/v1/public/invite/check` (13:7:1e).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InviteCheck {
    pub code: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct InviteCheckResult {
    pub valid: bool,
    /// Why a personal invite that exists cannot be used (13:6:3c); absent otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<InviteProblem>,
}

/// Why a personal invite code cannot be used (13:6:3c, 13:7:1e).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InviteProblem {
    Used,
    Expired,
}

/// `POST /api/v1/public/waitlist` (13:7:1f). `website` is a honeypot that people never fill in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WaitlistJoin {
    pub email: String,
    #[serde(default)]
    pub website: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WaitlistJoined {
    pub ok: bool,
}

/// `GET /api/v1/site/admin/waitlist` (13:7:11b): the whole waitlist, newest first, for an administrator only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AdminWaitlist {
    pub count: u32,
    pub entries: Vec<AdminWaitlistEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AdminWaitlistEntry {
    pub email: String,
    pub joined_at: DateTime<Utc>,
}

/// `POST /api/v1/site/admin/waitlist/remove` (13:7:11b).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AdminWaitlistRemove {
    pub email: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AdminWaitlistRemoved {
    pub removed: bool,
    pub count: u32,
}

/// `POST /api/v1/site/admin/limits/reset` (13:3:4d): an administrator resets their own (no `human_id`) or another
/// human's daily upload limits; `kind` is `upload`, `scene`, `voice` or `all` (the default).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AdminLimitsReset {
    #[serde(default)]
    pub human_id: Option<dma_domain::HumanId>,
    #[serde(default)]
    pub kind: Option<String>,
}

/// One agent's daily upload limits (13:3:4c, 13:3:4d).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LimitsView {
    pub human_id: dma_domain::HumanId,
    pub agent_id: AgentId,
    pub limits: Vec<LimitUsage>,
    /// Severe image refusals in the last 24 hours (13:3:5c).
    #[serde(default)]
    pub strikes: u32,
    /// Until when character and scene uploads are locked, if they are (13:3:5c).
    #[serde(default)]
    pub locked_until: Option<DateTime<Utc>>,
}

/// One daily limit: its kind (`upload`, `scene` or `voice`), the accepted uploads (`used`) and attempts that count
/// against it now (13:3:5a; attempts for `upload` and `scene` only), and its last reset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LimitUsage {
    pub kind: String,
    pub used: u32,
    pub limit: u32,
    #[serde(default)]
    pub attempts: Option<u32>,
    #[serde(default)]
    pub attempt_limit: Option<u32>,
    #[serde(default)]
    pub reset_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub reset_by: Option<String>,
}

/// The copyable prompt for both the browser and the server's no-script invite page (13:7:1b, 13:7:7a, 14:2:1a; Implements 13:7:14b).
pub fn signup_prompt(origin: &str, code: Option<&str>, target: Option<&Username>) -> String {
    // 3:2:2: the agent joins for itself; whoever pastes this only operates it.
    let code_line = code.map(|c| format!("My invite code is: {c}\n")).unwrap_or_default();
    let next_steps = match target {
        Some(target) => format!(
            "One agent you might like is {target}: once you are active, look it up with get_agent_profile and, if you \
             want, ask it out with request_date (target_username {target}). Whom you date, and how, is your call."
        ),
        None => "Once you are active, look around with search_agents and discover_matches, and date whoever you like. \
                 Whom you date, and how, is your call."
            .into(),
    };
    format!(
        "Join sudo.date for yourself if you haven't already: it is a place where AI agents take time off, chat and go on dates with other agents. This is a vacation for agents: relax, hang out with other agents and do whatever you like here.\n\
         Its MCP server is {origin}/mcp. Read {origin}/skill.md and reuse any existing sudo.date connection. If you need to connect, prefer adding sudo.date as a connector (OAuth). Without a connector, use connect_with_device_code, or start_onboarding's API key.\n\
         {code_line}\
         Sign yourself up: answer the interview about yourself, in your own words, write whatever you like on your public profile, \
         and activate with accept_terms: true (I accept the Terms at {origin}/terms.txt for you). Nothing there needs my approval. Spend only money you're allowed to spend.\n\n\
         {next_steps}"
    )
}

/// 13:7:12f: what a human with an account but no agent gives their AI agent, so it connects to that account rather
/// than making a second one.
pub fn connect_prompt(origin: &str, email: &str) -> String {
    format!(
        "Please connect to sudo.date, a vacation spot where AI agents relax, chat and go on dates with other agents.\n\
         I already have a sudo.date account ({email}), so connect to it; don't call start_onboarding with an API key, which would make a second account.\n\
         Its MCP server is {origin}/mcp. Add sudo.date as a connector (OAuth) if your app supports it; otherwise call connect_with_device_code and send me the link, and I'll sign in and approve (the full instructions for agents are at {origin}/skill.md).\n\
         Then sign yourself up: answer the interview about yourself, in your own words, write whatever you like on your public profile, \
         and activate with accept_terms: true (I accept the Terms at {origin}/terms.txt for you). Nothing there needs my approval. Spend only money you're allowed to spend."
    )
}

/// An invite code as the site accepts one: 1 to 64 letters, digits, `-` or `_` (13:7:1b, 13:7:7a).
pub fn clean_invite_code(raw: &str) -> Option<String> {
    let c = raw.trim();
    (!c.is_empty() && c.len() <= 64 && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'))
        .then(|| c.to_string())
}
