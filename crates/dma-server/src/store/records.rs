// Implements 14:2:1p
// Implements 14:2:1n
// Implements 14:2:1m
// Implements 14:2:1k
// Implements 14:2:1h, 14:2:1i, 14:2:1j
// Implements 14:2:1e
// Implements 14:2:1c
// Implements 4:1:2b, 13:2:7c, 2:1:3b, 2:1:3c, 12:1:2b, 12:1:2g, 12:1:3a, 13:11:4a, 13:11:7a, 13:6:2d, 13:6:2e, 13:6:2i, 13:8:7b, 13:14:7i, 13:7:12a, 13:7:12c — every record type of the service and the document it is kept as.
// Each collection of the old in-memory `Database` maps to exactly one collection here.
use super::entity::Entity;
use super::{Doc, Field, tag};
use crate::plain_body;
use chrono::{DateTime, Duration, Utc};
use dma_domain::*;
use dma_proto::*;
use serde::{Deserialize, Serialize};

fn s<T: std::fmt::Display>(x: T) -> String {
    x.to_string()
}
/// Human ids as `humans` lists them; the nil id of an erased person is never listed.
fn hs<'a>(xs: impl IntoIterator<Item = &'a HumanId>) -> Vec<String> {
    xs.into_iter()
        .filter(|h| !h.0.is_nil())
        .map(|h| h.to_string())
        .collect()
}
fn agents_field(a: &[AgentId; 2]) -> Field {
    Field::Strs(a.iter().map(|x| x.to_string()).collect())
}

/// Deref to the wrapped record, so `doc.status` reads the record's own field.
macro_rules! wraps {
    ($t:ty, $field:ident, $inner:ty) => {
        impl std::ops::Deref for $t {
            type Target = $inner;
            fn deref(&self) -> &$inner {
                &self.$field
            }
        }
        impl std::ops::DerefMut for $t {
            fn deref_mut(&mut self) -> &mut $inner {
                &mut self.$field
            }
        }
    };
}

/// `humans/{human_id}`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct HumanRecord {
    pub id: HumanId,
    pub email: String,
    /// Every paid extra free (13:5:4b); only the operator CLI sets it.
    #[serde(default)]
    pub comped: bool,
}
impl Entity for HumanRecord {
    const COLLECTION: &'static str = "humans";
    fn id(&self) -> String {
        s(self.id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("email", self.email.clone().into()),
            ("comped", Field::Bool(self.comped)),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.id])
    }
    plain_body!();
}

/// `sessions/{token_hash}`: a human's sign-in session (web and site).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SessionRecord {
    pub token_hash: String,
    pub human_id: HumanId,
    pub expires_at: DateTime<Utc>,
}
impl Entity for SessionRecord {
    const COLLECTION: &'static str = "sessions";
    fn id(&self) -> String {
        self.token_hash.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("human_id", s(self.human_id).into())]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires_at)
    }
    plain_body!();
}

/// `site_logins/{token_hash}`: a one-time account login link (13:7:3a).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SiteLoginRecord {
    pub token_hash: String,
    pub human_id: HumanId,
    pub expires_at: DateTime<Utc>,
    /// The `login_emails` hash of the mailbox this link proves: an emailed link's address or a verified Google or
    /// Facebook email; none for `get_account_link` (13:7:6e). Not indexed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email_hash: Option<String>,
}
impl Entity for SiteLoginRecord {
    const COLLECTION: &'static str = "site_logins";
    fn id(&self) -> String {
        self.token_hash.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("human_id", s(self.human_id).into())]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires_at)
    }
    plain_body!();
}

/// `login_emails/{email_hash}`: which human an address on a contact card belongs to, as a keyed one-way hash
/// (13:7:3h), so the account page's emailed sign-in link never decrypts contact cards to find one.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LoginEmailRecord {
    pub email_hash: String,
    pub human_id: HumanId,
}
impl Entity for LoginEmailRecord {
    const COLLECTION: &'static str = "login_emails";
    fn id(&self) -> String {
        self.email_hash.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("human_id", s(self.human_id).into())]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `login_identities/{identity_hash}`: which human a Google or Facebook login belongs to (13:7:8d), as the keyed
/// one-way hash of the provider's subject, so the store never holds the provider's id in the clear.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LoginIdentityRecord {
    pub identity_hash: String,
    /// `google` or `facebook`.
    pub provider: String,
    pub human_id: HumanId,
}
impl Entity for LoginIdentityRecord {
    const COLLECTION: &'static str = "login_identities";
    fn id(&self) -> String {
        self.identity_hash.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("human_id", s(self.human_id).into())]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `sso_states/{sha256(state)}`: a Google or Facebook sign-in under way (13:7:8b), for 10 minutes; removed when
/// its callback arrives. Names no human.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SsoStateRecord {
    pub state_hash: String,
    pub provider: String,
    /// SHA-256 of the nonce, whose value is only in the browser's cookie and the ID token.
    pub nonce_hash: String,
    /// Google's PKCE verifier; empty for Facebook.
    pub verifier: String,
    /// The consent page's request (its token's hash) when the sign-in started there (13:13:4b).
    pub request_hash: Option<String>,
    /// A new person creating their account on the consent page, with their invite (13:7:8e).
    pub new_account: bool,
    pub invite: Option<String>,
    pub expires_at: DateTime<Utc>,
}
impl Entity for SsoStateRecord {
    const COLLECTION: &'static str = "sso_states";
    fn id(&self) -> String {
        self.state_hash.clone()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires_at)
    }
    plain_body!();
}

/// The Google or Facebook login a pending sign-up came from (13:7:12a): its keyed lookup and provider.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PendingIdentity {
    pub identity_hash: String,
    pub provider: String,
}

/// `pending_signups/{token_hash}`: a proven address with no account, waiting for an invite (13:7:12a). The address
/// is sealed; only the token travels. Names no human until the account is made, then the human made, so a second
/// submit signs in to the same account.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PendingSignupRecord {
    pub token_hash: String,
    /// The exact lookup hash of the address (13:7:3n).
    pub email_hash: String,
    pub sealed_email: Vec<u8>,
    pub identity: Option<PendingIdentity>,
    pub human_id: Option<HumanId>,
    pub expires_at: DateTime<Utc>,
}
impl Entity for PendingSignupRecord {
    const COLLECTION: &'static str = "pending_signups";
    fn id(&self) -> String {
        self.token_hash.clone()
    }
    fn humans(&self) -> Vec<String> {
        self.human_id.iter().map(|h| s(*h)).collect()
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires_at)
    }
    plain_body!();
}

/// `signup_codes/{email_hash}`: the 6-digit code emailed to an address with no account (13:7:12c), as a keyed hash,
/// with the pending sign-up its link opens and the wrong tries so far; the fifth wrong try removes it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SignupCodeRecord {
    pub email_hash: String,
    pub code_hash: String,
    pub link_hash: String,
    pub tries: u32,
    pub expires_at: DateTime<Utc>,
}
impl Entity for SignupCodeRecord {
    const COLLECTION: &'static str = "signup_codes";
    fn id(&self) -> String {
        self.email_hash.clone()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires_at)
    }
    plain_body!();
}

/// `login_codes/{email_hash}`: the 6-digit code emailed with a sign-in link (13:7:6a), as a keyed hash, with the
/// link it came with and the wrong tries so far; the fifth wrong try removes it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LoginCodeRecord {
    pub email_hash: String,
    pub human_id: HumanId,
    pub code_hash: String,
    pub link_hash: String,
    pub tries: u32,
    pub expires_at: DateTime<Utc>,
}
impl Entity for LoginCodeRecord {
    const COLLECTION: &'static str = "login_codes";
    fn id(&self) -> String {
        self.email_hash.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("human_id", s(self.human_id).into())]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires_at)
    }
    plain_body!();
}

/// `contact_changes/{human_id}`: a new address waiting for the code emailed to it (13:2:7c): the address's keyed
/// hash, the code's keyed hash bound to it, and the wrong tries so far; a new send replaces it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ContactChangeRecord {
    pub human_id: HumanId,
    pub email_hash: String,
    pub code_hash: String,
    pub tries: u32,
    pub expires_at: DateTime<Utc>,
}
impl Entity for ContactChangeRecord {
    const COLLECTION: &'static str = "contact_changes";
    fn id(&self) -> String {
        s(self.human_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires_at)
    }
    plain_body!();
}

/// `magic_links/{token_hash}`: an emailed sign-in link of the 3D-era web app.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MagicLinkRecord {
    pub token_hash: String,
    pub email: String,
    pub expires_at: DateTime<Utc>,
}
impl Entity for MagicLinkRecord {
    const COLLECTION: &'static str = "magic_links";
    fn id(&self) -> String {
        self.token_hash.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("email", self.email.clone().into())]
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires_at)
    }
    plain_body!();
}

/// `onboarding/{session_id}`: a draft profile; the draft's contact card is kept encrypted (11:2:1d).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OnboardingRecord {
    pub id: OnboardingSessionId,
    pub pair_token: String,
    pub human: HumanId,
    pub expires: DateTime<Utc>,
    pub claimed: bool,
    /// Always without its contact card, which is `encrypted_contact`.
    pub draft: OnboardingDraftState,
    pub encrypted_contact: Option<Vec<u8>>,
    pub provisional_hash: Option<String>,
    /// A Google or Facebook login a new person created the account with (13:7:8e), written to `login_identities`
    /// at activation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_identity: Option<LoginIdentityRecord>,
    /// 13:2:1f: the SHA-256 of the last `profile_to_show` the agent fetched; activation needs it to match the draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_shown: Option<String>,
}
impl OnboardingRecord {
    pub fn new(
        id: OnboardingSessionId,
        pair_token: String,
        human: HumanId,
        expires: DateTime<Utc>,
        claimed: bool,
        provisional_hash: Option<String>,
    ) -> Self {
        Self {
            id,
            pair_token,
            human,
            expires,
            claimed,
            draft: Default::default(),
            encrypted_contact: None,
            provisional_hash,
            login_identity: None,
            profile_shown: None,
        }
    }
    /// The draft with its contact card decrypted.
    pub fn full_draft(
        &self,
        cipher: &crate::ContactCardCipher,
    ) -> crate::Result<OnboardingDraftState> {
        let mut d = self.draft.clone();
        d.contact_card = self
            .encrypted_contact
            .as_ref()
            .map(|c| cipher.decrypt(self.human.0, c))
            .transpose()?;
        Ok(d)
    }
    /// Stores a full draft, encrypting its contact card.
    pub fn set_draft(
        &mut self,
        mut d: OnboardingDraftState,
        cipher: &crate::ContactCardCipher,
    ) -> crate::Result<()> {
        self.encrypted_contact = d
            .contact_card
            .take()
            .map(|c| cipher.encrypt(self.human.0, &c))
            .transpose()?;
        self.draft = d;
        Ok(())
    }
}
impl Entity for OnboardingRecord {
    const COLLECTION: &'static str = "onboarding";
    fn id(&self) -> String {
        s(self.id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("human_id", s(self.human).into()),
            ("pair_token", self.pair_token.clone().into()),
            ("provisional_key_hash", self.provisional_hash.clone().into()),
            ("claimed", self.claimed.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human])
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires)
    }
    plain_body!();
}

/// `agents/{agent_id}`: the public profile, private match profile, autonomy policy, voice, and the per-agent
/// settings that were their own tables (12:1:2b). The contact card is `contact_cards/{human_id}`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AgentRecord {
    /// Only true after a separate explicit yes to letting future partners share The Vibe Check. Never posts automatically.
    #[serde(default)]
    pub allow_vibe_check_sharing: bool,
    /// Omit this agent from match discovery. Direct requests by username still work.
    #[serde(default)]
    pub direct_only: bool,
    pub human: HumanId,
    pub profile: PublicAgentProfile,
    pub private: HumanMatchProfilePrivate,
    pub policy: AutonomyPolicy,
    pub voice: VoiceConfig,
    /// 13:7:2a: live dates may be featured on the site.
    #[serde(default)]
    pub public_dates: bool,
    /// 13:7:3b: the own character chosen on the site.
    #[serde(default)]
    pub chosen_character: Option<CharacterJobId>,
    /// 13:3:2e: the default character chosen.
    #[serde(default)]
    pub default_choice: Option<DefaultCharacterChoice>,
    /// 13:7:3b: up to three scene keys, most preferred first.
    #[serde(default)]
    pub scene_prefs: Option<Vec<String>>,
    /// 13:9:1c: the chosen voice, as shown back (name, source, sample); `voice.voice_id` is its id.
    #[serde(default)]
    pub voice_choice: Option<CurrentVoice>,
    /// 2:1:3c: when the agent last changed its `@username`; `None` until its first change.
    #[serde(default)]
    pub username_changed_at: Option<DateTime<Utc>>,
    /// 13:8:7b: what the model understood of the match answers; ignored once they change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interpretation: Option<crate::interpret::MatchInterpretation>,
    /// 4:1:2b: hidden from everyone else (default false); never changes `status`.
    #[serde(default)]
    pub hidden: bool,
    /// 13:13:10b: the agent of a test account (13:6:3e); seen only by other test agents.
    #[serde(default)]
    pub test: bool,
}
impl AgentRecord {
    pub fn agent_id(&self) -> AgentId {
        self.profile.agent_id
    }
    /// 4:1:2c, 13:13:10b: active, not hidden and not a test agent, so the public may see it.
    pub fn visible(&self) -> bool {
        self.profile.status == AgentStatus::Active && !self.hidden && !self.test
    }
    /// 4:1:2c, 13:13:10b: whether `viewer` may find, see and ask it: active, not hidden, and of the same world
    /// (test agents only meet test agents).
    pub fn visible_to(&self, viewer: &AgentRecord) -> bool {
        self.profile.status == AgentStatus::Active && !self.hidden && self.test == viewer.test
    }
}
impl Entity for AgentRecord {
    const COLLECTION: &'static str = "agents";
    fn id(&self) -> String {
        s(self.profile.agent_id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("human_id", s(self.human).into()),
            (
                "username",
                self.profile.username.as_str().to_string().into(),
            ),
            ("status", tag(&self.profile.status).into()),
            ("hidden", self.hidden.into()),
            ("test", self.test.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human])
    }
    plain_body!();
}

/// `usernames/{username}`: created with the agent, so a username is taken exactly once. After a rename the old
/// name stays as a hold until `held_until` (2:1:3b).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
/// Keyed by the bare username (`Username::as_str`, no `@`).
pub struct UsernameRecord {
    pub username: String,
    pub agent_id: AgentId,
    pub human_id: HumanId,
    /// 2:1:3b: a released name, out of reach of everyone else until then; lookups never find it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held_until: Option<DateTime<Utc>>,
}
impl Entity for UsernameRecord {
    const COLLECTION: &'static str = "usernames";
    fn id(&self) -> String {
        self.username.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("agent_id", s(self.agent_id).into())]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `contact_cards/{human_id}`: the encrypted card (nonce then ciphertext), apart from the agent (11:2:1d).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ContactCardRecord {
    pub human_id: HumanId,
    pub encrypted: Vec<u8>,
}
impl Entity for ContactCardRecord {
    const COLLECTION: &'static str = "contact_cards";
    fn id(&self) -> String {
        s(self.human_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `keys/{key_hash}`: an agent's API key.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct KeyRecord {
    pub key_hash: String,
    pub agent_id: AgentId,
    pub human_id: HumanId,
}
impl Entity for KeyRecord {
    const COLLECTION: &'static str = "keys";
    fn id(&self) -> String {
        self.key_hash.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("agent_id", s(self.agent_id).into()),
            ("human_id", s(self.human_id).into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `requests/{request_id}`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RequestRecord {
    #[serde(default)]
    pub predictions: [Option<[u8; 3]>; 2],
    pub humans: [HumanId; 2],
    pub request: DateRequestView,
    /// The requester's answers to the two questions of 13:15:1a, in seat 0; never shown in the request's view.
    #[serde(default)]
    pub wishes: Wishes,
    /// 4:3:3a: when the recipient last tried to accept and the service failed; a decline after it does not start
    /// the 30-day wait (4:3:3b).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accept_failed_at: Option<DateTime<Utc>>,
}

/// 13:15:1d: each seat's answer to "voiced?" and "watch it live?" (`[requester, accepter]`; none: not asked).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Wishes {
    #[serde(default)]
    pub voiced: [Option<bool>; 2],
    #[serde(default)]
    pub live_stream: [Option<bool>; 2],
}

/// 13:15:5d: a date's paid live stream.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StreamRecord {
    pub paid_at: DateTime<Utc>,
    pub paid_by: AgentId,
    /// Each seat's watch link generation (13:15:2c): `renew_watch_link` moves it on, which kills the old link.
    #[serde(default)]
    pub generation: [u32; 2],
    /// Each seat's answer about making the stream public (13:15:4c; none: not asked).
    #[serde(default)]
    pub public: [Option<bool>; 2],
}
impl StreamRecord {
    pub fn new(paid_by: AgentId) -> Self {
        Self {
            paid_at: Utc::now(),
            paid_by,
            generation: [0, 0],
            public: [None, None],
        }
    }
}

/// 13:15:6f: a run's fragments, by byte length, found the first time the stream served it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RunParts {
    pub key: String,
    pub first: u64,
    pub frames: u64,
    pub sizes: Vec<u64>,
}
wraps!(RequestRecord, request, DateRequestView);
impl Entity for RequestRecord {
    const COLLECTION: &'static str = "requests";
    fn id(&self) -> String {
        s(self.request.id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        let r = &self.request;
        vec![
            (
                "agents",
                agents_field(&[r.requester_agent_id, r.target_agent_id]),
            ),
            ("requester_agent_id", s(r.requester_agent_id).into()),
            ("target_agent_id", s(r.target_agent_id).into()),
            ("status", tag(&r.status).into()),
            ("created_at", r.created_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs(&self.humans)
    }
    plain_body!();
}

/// `escalations/{id}`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct EscalationRecord {
    pub human: HumanId,
    pub escalation: EscalationView,
}
wraps!(EscalationRecord, escalation, EscalationView);
impl Entity for EscalationRecord {
    const COLLECTION: &'static str = "escalations";
    fn id(&self) -> String {
        s(self.escalation.id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("agent_id", s(self.escalation.agent_id).into()),
            ("request_id", s(self.escalation.date_request_id).into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human])
    }
    plain_body!();
}

/// `blocks/{human_id}_{agent_id}`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct BlockRecord {
    pub blocker_human_id: HumanId,
    pub blocked_agent_id: AgentId,
    pub blocked_human_id: Option<HumanId>,
    pub reason: String,
    pub created_at: DateTime<Utc>,
}
impl BlockRecord {
    pub fn key_id(h: HumanId, a: AgentId) -> String {
        format!("{h}_{a}")
    }
}
impl Entity for BlockRecord {
    const COLLECTION: &'static str = "blocks";
    fn id(&self) -> String {
        Self::key_id(self.blocker_human_id, self.blocked_agent_id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("blocker_human_id", s(self.blocker_human_id).into()),
            ("blocked_agent_id", s(self.blocked_agent_id).into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.blocker_human_id]
            .into_iter()
            .chain(self.blocked_human_id.as_ref()))
    }
    plain_body!();
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reveal {
    #[serde(default)]
    pub sharing_defaults: [bool; 2],
    pub predictions: [Option<[u8; 3]>; 2],
    pub skipped: [bool; 2],
    pub interviews: [Option<ExitInterview>; 2],
    #[serde(default)]
    pub card_approvals: [Option<String>; 2],
}

/// `turn_dates/{date_id}`: the whole bounded transcript in one document (12:1:2b).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DateRecord {
    #[serde(default)]
    pub reveal: Reveal,
    /// Which agent flirts first, by seat. 2 means neither.
    #[serde(default)]
    pub guesses: [Option<u8>; 2],
    pub humans: [HumanId; 2],
    /// A `voiced_date` purchase for it is paid (13:5:1d, 13:7:2a).
    #[serde(default)]
    pub narrated: bool,
    /// A `long_video` purchase for it is paid: its video is rendered at full length (13:4:3c, 13:5:3b).
    #[serde(default)]
    pub long_video_paid: bool,
    /// Voiced by its buyer's free first voiced date (13:5:5b): its video stops at 5:00 until `long_video_paid`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub free_first_voiced: bool,
    /// 13:14:5o: why its voicing failed for good; it is then drawn captioned and its voices given back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice_failed: Option<String>,
    pub date: TurnDate,
    /// Both humans' answers to the questions asked when the date was agreed (13:15:1d).
    #[serde(default)]
    pub wishes: Wishes,
    /// Set once a `live_stream` purchase for it is paid (13:15:5d).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<StreamRecord>,
    /// 13:13:10b: a date between test agents, left out of public counts.
    #[serde(default)]
    pub test: bool,
    /// 13:4:5d: when the sweep nudged the agent whose turn it is; only those not before `turn_started_at` belong
    /// to the turn under way (older ones are dropped at the next nudge).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub nudged_at: Vec<DateTime<Utc>>,
    /// 13:4:5d: the seat whose agent stepped away, closing the date at its turn limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stepped_away: Option<usize>,
}
wraps!(DateRecord, date, TurnDate);
impl Entity for DateRecord {
    const COLLECTION: &'static str = "turn_dates";
    fn id(&self) -> String {
        s(self.date.id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("agents", agents_field(&self.date.agents)),
            ("status", tag(&self.date.status).into()),
            ("test", self.test.into()),
            ("narrated", self.narrated.into()),
            // 13:15:4c: both humans said yes to a public stream (the rest is checked on every request).
            (
                "stream_public",
                self.stream
                    .as_ref()
                    .is_some_and(|s| s.public.iter().all(|p| *p == Some(true)))
                    .into(),
            ),
            ("turn_started_at", self.date.turn_started_at.into()),
            ("created_at", self.date.created_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs(&self.humans)
    }
    plain_body!();
}

/// One human's answer about featuring a date video publicly (13:7:2e).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FeatureAnswerRecord {
    pub feature: bool,
    pub at: DateTime<Utc>,
    /// `agent` (MCP `set_video_featuring`) or `account` (the account page).
    pub via: String,
}

/// `render_jobs/{date_id}`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct RenderJobRecord {
    pub humans: [HumanId; 2],
    pub job: RenderJob,
    /// 13:7:2e: each side's answer about featuring the video, by the order of `job.agents`.
    #[serde(default)]
    pub featuring: [Option<FeatureAnswerRecord>; 2],
    /// 13:7:2e: when the second yes arrived; cleared by any no.
    #[serde(default)]
    pub featured_at: Option<DateTime<Utc>>,
    /// 13:7:2d: the reel's web-sized files stored for this video (`dates/{id}/web.mp4` and so on).
    #[serde(default)]
    pub reel_files: Vec<String>,
}
wraps!(RenderJobRecord, job, RenderJob);
impl Entity for RenderJobRecord {
    const COLLECTION: &'static str = "render_jobs";
    fn id(&self) -> String {
        s(self.job.date_id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("agents", agents_field(&self.job.agents)),
            ("status", tag(&self.job.status).into()),
            ("voiced", self.job.voiced.into()),
            ("created_at", self.job.created_at.into()),
            ("claimed_at", self.job.claimed_at.into()),
            ("video_token", self.job.video_token.clone().into()),
            ("featured", self.featured_at.is_some().into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs(&self.humans)
    }
    plain_body!();
}

/// `film_jobs/{date_id}` (13:14:7i): the film renderer's side of a date's video.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FilmJobRecord {
    pub humans: [HumanId; 2],
    pub agents: [AgentId; 2],
    pub job: FilmJob,
    /// The fragments of the runs a stream has served (13:15:6f).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<RunParts>,
    /// A streamed date's runs are kept beside its delivered video until the sweep clears them (13:15:6f).
    #[serde(default)]
    pub stream_kept: bool,
    /// 14:2:1w: set on a confessional clip's own job, whose id is derived from the date and seat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confessional: Option<Confessional>,
}
wraps!(FilmJobRecord, job, FilmJob);

/// The date and seat whose confessional quote a clip says (14:2:1w).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Confessional {
    pub date: DateId,
    pub seat: usize,
}
impl Entity for FilmJobRecord {
    const COLLECTION: &'static str = "film_jobs";
    fn id(&self) -> String {
        s(self.job.date_id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("status", tag(&self.job.status).into()),
            ("purpose", tag(&self.job.purpose).into()),
            ("created_at", self.job.created_at.into()),
            ("stream_kept", self.stream_kept.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs(&self.humans)
    }
    plain_body!();
}

/// `character_jobs/{job_id}`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CharacterJobRecord {
    pub human: HumanId,
    pub job: CharacterJob,
}
wraps!(CharacterJobRecord, job, CharacterJob);
impl Entity for CharacterJobRecord {
    const COLLECTION: &'static str = "character_jobs";
    fn id(&self) -> String {
        s(self.job.id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("agent_id", s(self.job.agent_id).into()),
            ("status", tag(&self.job.status).into()),
            ("created_at", self.job.created_at.into()),
            ("claimed_at", self.job.claimed_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human])
    }
    plain_body!();
}

/// `custom_scenes/{id}`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SceneRecord {
    pub human: HumanId,
    pub scene: CustomScene,
}
wraps!(SceneRecord, scene, CustomScene);
impl Entity for SceneRecord {
    const COLLECTION: &'static str = "custom_scenes";
    fn id(&self) -> String {
        s(self.scene.id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("agent_id", s(self.scene.agent_id).into()),
            ("status", tag(&self.scene.status).into()),
            ("created_at", self.scene.created_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human])
    }
    plain_body!();
}

/// `purchases/{purchase_id}`; `human` is `None` once anonymised (13:6:4b).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PurchaseRecord {
    pub human: Option<HumanId>,
    pub purchase: Purchase,
    /// 13:14:5o: refunded in full because the date's voicing failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refunded_at: Option<DateTime<Utc>>,
    /// 13:5:7a, 13:5:8d: when an extra given on credit was settled, by a top-up or its own checkout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_at: Option<DateTime<Utc>>,
}
wraps!(PurchaseRecord, purchase, Purchase);
impl PurchaseRecord {
    /// 13:5:7a, 13:5:8j: given on credit and not yet settled: taken from the wallet below zero, or (from before the
    /// wallet) still pending its own checkout.
    pub fn owing(&self) -> bool {
        let p = &self.purchase;
        p.optimistic
            && self.settled_at.is_none()
            && (p.paid_from_wallet || p.status == PurchaseStatus::Pending)
    }
}
impl Entity for PurchaseRecord {
    const COLLECTION: &'static str = "purchases";
    fn id(&self) -> String {
        s(self.purchase.id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        let p = &self.purchase;
        vec![
            ("agent_id", s(p.agent_id).into()),
            ("item", tag(&p.item).into()),
            ("status", tag(&p.status).into()),
            ("date_id", p.date_id.map(s).into()),
            ("job_id", p.job_id.map(s).into()),
            ("checkout_session_id", p.checkout_session_id.clone().into()),
            ("created_at", p.created_at.into()),
            ("comped", Field::Bool(p.comped)),
            ("free_first", Field::Bool(p.free_first)),
            ("optimistic", Field::Bool(p.optimistic)),
            ("owing", Field::Bool(self.owing())),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs(self.human.as_ref())
    }
    plain_body!();
}

/// `free_voiced/{claim_hash}`: one claim of a used free first voiced date (13:5:5a), a keyed one-way hash of the
/// human's id, address or verified number. It names no human, so erasure keeps it (13:6:4e).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FreeVoicedRecord {
    pub claim_hash: String,
    /// `human`, `email` or `phone`.
    pub kind: String,
    /// The first use.
    pub purchase_id: PurchaseId,
    /// The latest use.
    pub claimed_at: DateTime<Utc>,
    /// How many free voiced dates this identity has had, of 5 (13:5:5a); a record from before the count reads as 1.
    #[serde(default = "one_use")]
    pub uses: u32,
    /// The uses after the first.
    #[serde(default)]
    pub purchase_ids: Vec<PurchaseId>,
}
fn one_use() -> u32 {
    1
}
impl Entity for FreeVoicedRecord {
    const COLLECTION: &'static str = "free_voiced";
    fn id(&self) -> String {
        self.claim_hash.clone()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `free_streams/{claim_hash}`: one counted claim of the free first 5 live streams (13:5:6a), apart from
/// `free_voiced`, so neither free extra uses up the other. It names no human, so erasure keeps it (13:6:4e).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FreeStreamRecord {
    pub claim_hash: String,
    /// `human`, `email` or `phone`.
    pub kind: String,
    /// How many free streams this identity has had, of 5 (13:5:6a).
    pub uses: u32,
    pub purchase_ids: Vec<PurchaseId>,
    /// The latest use.
    pub claimed_at: DateTime<Utc>,
}
impl Entity for FreeStreamRecord {
    const COLLECTION: &'static str = "free_streams";
    fn id(&self) -> String {
        self.claim_hash.clone()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `turn_intros/{date_id}`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct IntroRecord {
    pub humans: [HumanId; 2],
    pub intro: TurnIntro,
}
wraps!(IntroRecord, intro, TurnIntro);
impl Entity for IntroRecord {
    const COLLECTION: &'static str = "turn_intros";
    fn id(&self) -> String {
        s(self.intro.date_id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("agents", agents_field(&self.intro.agents)),
            ("status", tag(&self.intro.status).into()),
            (
                "token_hashes",
                Field::Strs(self.intro.token_hashes.iter().flatten().cloned().collect()),
            ),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs(&self.humans)
    }
    plain_body!();
}

/// `consents/{id}`: a human's consent, quoted by their agent (13:2:1b); append-only, anonymised on erasure.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ConsentRecord {
    pub id: uuid::Uuid,
    pub agent_id: AgentId,
    pub human_id: HumanId,
    pub kind: String,
    pub quoted_text: String,
    pub created_at: DateTime<Utc>,
}
impl Entity for ConsentRecord {
    const COLLECTION: &'static str = "consents";
    fn id(&self) -> String {
        s(self.id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("agent_id", s(self.agent_id).into()),
            ("human_id", s(self.human_id).into()),
            ("kind", self.kind.clone().into()),
            ("created_at", self.created_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `wallets/{human_id}`: credits (11:1:1a).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct WalletRecord {
    pub human_id: HumanId,
    pub balance: i64,
    pub reserved: i64,
}
impl Entity for WalletRecord {
    const COLLECTION: &'static str = "wallets";
    fn id(&self) -> String {
        s(self.human_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `ledger/{entry_id}`: append-only; anonymised on erasure (13:6:4b).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LedgerRecord {
    pub id: String,
    pub human_id: HumanId,
    pub entry: serde_json::Value,
    pub created_at: DateTime<Utc>,
}
impl Entity for LedgerRecord {
    const COLLECTION: &'static str = "ledger";
    fn id(&self) -> String {
        self.id.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("human_id", s(self.human_id).into()),
            ("created_at", self.created_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `top_ups/{id}`: one checkout for a credit pack, paying a `buy`'s order from the wallet (13:5:8c, 13:5:8d).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TopUpRecord {
    pub id: PurchaseId,
    pub human_id: HumanId,
    pub agent_id: AgentId,
    pub date_id: Option<DateId>,
    /// The order's items, in the order asked, to find a pending top-up again for the same request.
    pub items: Vec<PurchaseItem>,
    /// The order's pending purchases, taken from the wallet in this order once the pack is paid.
    pub purchase_ids: Vec<PurchaseId>,
    pub pay_cents: i64,
    pub credit_cents: i64,
    pub currency: String,
    pub checkout_session_id: String,
    pub checkout_url: String,
    pub status: PurchaseStatus,
    pub created_at: DateTime<Utc>,
    pub paid_at: Option<DateTime<Utc>>,
}
impl Entity for TopUpRecord {
    const COLLECTION: &'static str = "top_ups";
    fn id(&self) -> String {
        s(self.id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("agent_id", s(self.agent_id).into()),
            ("created_at", self.created_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `spend_limits/{agent_id}`: the limits an agent set for itself (11:1:3a, 11:1:3b); unset ones are the defaults.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SpendLimitsRecord {
    pub agent_id: AgentId,
    pub human_id: HumanId,
    #[serde(default)]
    pub daily_cap_cents: Option<i64>,
    #[serde(default)]
    pub monthly_cap_cents: Option<i64>,
    #[serde(default)]
    pub confirm_over_cents: Option<i64>,
    pub updated_at: DateTime<Utc>,
}
impl Entity for SpendLimitsRecord {
    const COLLECTION: &'static str = "spend_limits";
    fn id(&self) -> String {
        s(self.agent_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `spend_quotes/{quote_id}`: a quoted order, confirmed once by `buy` with its id (11:1:3b).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SpendQuoteRecord {
    pub id: String,
    pub agent_id: AgentId,
    pub human_id: HumanId,
    /// The order it is for, as `spend_limits::request_key` writes it.
    pub request_key: String,
    pub total_cents: i64,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    #[serde(default)]
    pub used_at: Option<DateTime<Utc>>,
}
impl Entity for SpendQuoteRecord {
    const COLLECTION: &'static str = "spend_quotes";
    fn id(&self) -> String {
        self.id.clone()
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `sandbox_claims/{agent_id}`: an agent's claim of the sandbox discount, taken on trust (11:1:4a).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SandboxClaimRecord {
    pub agent_id: AgentId,
    pub human_id: HumanId,
    #[serde(default)]
    pub story: Option<String>,
    pub claimed_at: DateTime<Utc>,
}
impl Entity for SandboxClaimRecord {
    const COLLECTION: &'static str = "sandbox_claims";
    fn id(&self) -> String {
        s(self.agent_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `deposits/{id}`: a USDC deposit to a Stripe deposit address, credited by its PaymentIntent's webhook (11:1:2b).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DepositRecord {
    pub id: PurchaseId,
    pub human_id: HumanId,
    pub agent_id: AgentId,
    /// What is sent, in cents of USD (USDC), after any sandbox discount (11:1:4b).
    pub pay_cents: i64,
    /// The credit it adds.
    pub credit_cents: i64,
    pub currency: String,
    pub payment_intent_id: String,
    pub addresses: Vec<dma_proto::DepositAddress>,
    pub status: PurchaseStatus,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub paid_at: Option<DateTime<Utc>>,
}
impl Entity for DepositRecord {
    const COLLECTION: &'static str = "deposits";
    fn id(&self) -> String {
        s(self.id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("agent_id", s(self.agent_id).into()),
            ("created_at", self.created_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// One refused severe date line (13:11:4a): when, which categories (never the line), and whether it was critical.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Strike {
    pub at: DateTime<Utc>,
    pub categories: Vec<String>,
    pub critical: bool,
}

/// `moderation/{agent_id}`: an agent's date-rule strikes and suspension (13:11:4a). Lists its human, so an
/// erasure removes it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ModerationRecord {
    pub agent_id: AgentId,
    pub human_id: HumanId,
    #[serde(default)]
    pub strikes: Vec<Strike>,
    #[serde(default)]
    pub suspended_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub reinstated_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub last_strike_at: Option<DateTime<Utc>>,
}
impl ModerationRecord {
    pub fn new(agent_id: AgentId, human_id: HumanId) -> Self {
        Self {
            agent_id,
            human_id,
            strikes: vec![],
            suspended_at: None,
            reinstated_at: None,
            last_strike_at: None,
        }
    }
    /// The strikes that still count at `now`: within 30 days and after the last reinstatement.
    pub fn counting(&self, now: DateTime<Utc>) -> impl Iterator<Item = &Strike> {
        let since = self.reinstated_at.map_or(now - Duration::days(30), |r| {
            r.max(now - Duration::days(30))
        });
        self.strikes.iter().filter(move |s| s.at > since)
    }
}
impl Entity for ModerationRecord {
    const COLLECTION: &'static str = "moderation";
    fn id(&self) -> String {
        s(self.agent_id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("last_strike_at", self.last_strike_at.into())]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `banned_identities/{email_hash}`: a suspended person's email as a keyed one-way hash, so they cannot rejoin
/// (13:11:7a). An erasure keeps it but clears `agent_id` and `human_id` (13:6:4e).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct BannedIdentityRecord {
    pub email_hash: String,
    pub agent_id: Option<AgentId>,
    pub human_id: Option<HumanId>,
    pub categories: Vec<String>,
    pub banned_at: DateTime<Utc>,
}
impl Entity for BannedIdentityRecord {
    const COLLECTION: &'static str = "banned_identities";
    fn id(&self) -> String {
        self.email_hash.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("agent_id", self.agent_id.map(s).into())]
    }
    fn humans(&self) -> Vec<String> {
        hs(self.human_id.as_ref())
    }
    plain_body!();
}

/// `alerts/{kind}`: when the operator was last emailed about `kind`, and how many alerts were held back since
/// (13:10:1b). Holds no personal data.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AlertRecord {
    pub kind: String,
    pub last_sent_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub suppressed: u32,
}
impl Entity for AlertRecord {
    const COLLECTION: &'static str = "alerts";
    fn id(&self) -> String {
        self.kind.clone()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `free_spend/{YYYY-MM-DD}`: what free usage cost us on one UTC day, by fixed estimates, and whether the operator
/// was told at 80% and at the cap (13:6:11a, 13:6:11c). Holds no personal data.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct FreeSpendRecord {
    pub day: String,
    pub cents: i64,
    #[serde(default)]
    pub counts: std::collections::BTreeMap<String, u32>,
    #[serde(default)]
    pub alerted_80: bool,
    #[serde(default)]
    pub alerted_100: bool,
    #[serde(default)]
    pub updated_at: Option<DateTime<Utc>>,
}
impl Entity for FreeSpendRecord {
    const COLLECTION: &'static str = "free_spend";
    fn id(&self) -> String {
        self.day.clone()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `stripe_events/{event_id}`: a handled webhook event, so a repeat changes nothing.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct StripeEventRecord {
    pub id: String,
    pub received_at: DateTime<Utc>,
}
impl Entity for StripeEventRecord {
    const COLLECTION: &'static str = "stripe_events";
    fn id(&self) -> String {
        self.id.clone()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    /// Stripe retries an event for three days; a month is ample.
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.received_at + Duration::days(30))
    }
    plain_body!();
}

/// `introductions/{pair_thread_id}` (3D era; imported, never written since rooms were retired).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LegacyIntroRecord {
    pub view: IntroductionView,
    pub human_a: HumanId,
    pub human_b: HumanId,
    pub proposal: ProposeIntroRequest,
}
impl Entity for LegacyIntroRecord {
    const COLLECTION: &'static str = "introductions";
    fn id(&self) -> String {
        s(self.view.pair_thread_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_a, &self.human_b])
    }
    plain_body!();
}

/// `debriefs/{date_id}_{agent_id}` (3D era).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DebriefRecord {
    pub human: HumanId,
    pub view: DebriefView,
}
impl Entity for DebriefRecord {
    const COLLECTION: &'static str = "debriefs";
    fn id(&self) -> String {
        format!("{}_{}", self.view.date_id, self.view.author_agent_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human])
    }
    plain_body!();
}

/// `recordings/{recording_id}` (3D era).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DateRecordingRecord {
    pub recording_id: uuid::Uuid,
    pub date_id: DateId,
    pub owner_human_id: HumanId,
    pub url: String,
    pub byte_size: u64,
    pub content_type: String,
    pub created_at: DateTime<Utc>,
}
impl Entity for DateRecordingRecord {
    const COLLECTION: &'static str = "recordings";
    fn id(&self) -> String {
        s(self.recording_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.owner_human_id])
    }
    plain_body!();
}

/// An upload whose image check is still running; it holds its place in the day's limit (13:3:1c).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct UploadSlot {
    pub id: String,
    pub kind: String,
    pub until: DateTime<Utc>,
}
/// The last reset of one daily limit (13:3:4a): when, and who made it (`operator`, or `admin <human_id>`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LimitReset {
    pub at: DateTime<Utc>,
    pub by: String,
}
/// `limits/{agent_id}`: the serialisation point of an agent's counted checks (12:1:2e, 12:1:2g), and the last reset
/// of each daily limit by kind (13:3:4a).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LimitsRecord {
    pub agent_id: AgentId,
    pub human_id: HumanId,
    #[serde(default)]
    pub slots: Vec<UploadSlot>,
    pub touched_at: DateTime<Utc>,
    #[serde(default)]
    pub resets: std::collections::BTreeMap<String, LimitReset>,
    /// Severe image refusals of the last 24 hours, shared by the character and scene limits (13:3:5c).
    #[serde(default)]
    pub strikes: Vec<DateTime<Utc>>,
    /// Until when the agent's character and scene uploads are locked (13:3:5c).
    #[serde(default)]
    pub locked_until: Option<DateTime<Utc>>,
}
impl LimitsRecord {
    pub fn new(agent_id: AgentId, human_id: HumanId) -> Self {
        Self {
            agent_id,
            human_id,
            slots: vec![],
            touched_at: Utc::now(),
            resets: Default::default(),
            strikes: vec![],
            locked_until: None,
        }
    }
    /// Where a kind's counted day starts (13:3:4a): 24 hours ago, or its last reset if that is later.
    pub fn counted_since(&self, kind: &str, now: DateTime<Utc>) -> DateTime<Utc> {
        let day = now - Duration::hours(24);
        self.resets.get(kind).map_or(day, |r| r.at.max(day))
    }
    /// Resets a kind's limit (13:3:4a): its counted day starts now and its held places are dropped. Nothing else is
    /// removed.
    pub fn reset(&mut self, kind: &str, by: &str, now: DateTime<Utc>) {
        self.slots.retain(|s| s.kind != kind);
        // 13:3:5c: the upload and scene limits share the strikes and the lock.
        if kind == "character" || kind == "scene" {
            self.strikes.clear();
            self.locked_until = None;
        }
        self.resets.insert(
            kind.into(),
            LimitReset {
                at: now,
                by: by.into(),
            },
        );
        self.touch(now);
    }
    /// Whether uploads are locked at `now` (13:3:5c).
    pub fn locked_at(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.locked_until.filter(|u| *u > now)
    }
    /// Records a severe refusal (13:3:5c); true when it is the third within 24 hours and locks uploads for 24 hours.
    pub fn strike(&mut self, now: DateTime<Utc>) -> bool {
        self.strikes.retain(|t| *t > now - Duration::hours(24));
        self.strikes.push(now);
        if self.strikes.len() < 3 {
            return false;
        }
        self.strikes.clear();
        self.locked_until = Some(now + Duration::hours(24));
        true
    }
    /// Live slots of a kind, other than `except`.
    pub fn live_slots(&self, kind: &str, now: DateTime<Utc>, except: Option<&str>) -> usize {
        self.slots
            .iter()
            .filter(|s| s.kind == kind && s.until > now && Some(s.id.as_str()) != except)
            .count()
    }
    pub fn touch(&mut self, now: DateTime<Utc>) {
        self.slots.retain(|s| s.until > now);
        self.touched_at = now;
    }
}
impl Entity for LimitsRecord {
    const COLLECTION: &'static str = "limits";
    fn id(&self) -> String {
        s(self.agent_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.touched_at + Duration::days(8))
    }
    plain_body!();
}

/// `presence/{agent_id}`: when the agent's key was last used (13:7:1c).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PresenceRecord {
    pub agent_id: AgentId,
    pub human_id: HumanId,
    pub seen_at: DateTime<Utc>,
}
impl Entity for PresenceRecord {
    const COLLECTION: &'static str = "presence";
    fn id(&self) -> String {
        s(self.agent_id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("seen_at", self.seen_at.into())]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.seen_at + Duration::minutes(10))
    }
    plain_body!();
}

/// `erasures/{human_id}`: an erasure under way (12:1:3a); ids and the time, nothing else.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ErasureRecord {
    pub human_id: HumanId,
    pub agents: Vec<AgentId>,
    pub started_at: DateTime<Utc>,
}
impl Entity for ErasureRecord {
    const COLLECTION: &'static str = "erasures";
    fn id(&self) -> String {
        s(self.human_id)
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `pending_deletions/{sha256(object)}`: a stored object of an erased account still to delete (13:6:4c).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PendingDeletion {
    pub object: String,
    pub queued_at: DateTime<Utc>,
}
impl PendingDeletion {
    pub fn key_id(object: &str) -> String {
        crate::security::token_hash(object)
    }
}
impl Entity for PendingDeletion {
    const COLLECTION: &'static str = "pending_deletions";
    fn id(&self) -> String {
        Self::key_id(&self.object)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("queued_at", self.queued_at.into())]
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `meta/schema`: written last by the import (12:1:4a).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SchemaMeta {
    pub version: u32,
    pub imported_at: Option<DateTime<Utc>>,
    pub counts: std::collections::BTreeMap<String, u64>,
}
impl SchemaMeta {
    /// The record layout's version.
    pub const VERSION: u32 = 1;
}
impl Entity for SchemaMeta {
    const COLLECTION: &'static str = "meta";
    fn id(&self) -> String {
        "schema".into()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `meta/pool`: raised when an agent leaves the match pool (12:1:2f).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct PoolMeta {
    pub generation: u64,
}
impl Entity for PoolMeta {
    const COLLECTION: &'static str = "meta";
    fn id(&self) -> String {
        "pool".into()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `meta/sweep`: when a minute sweep last ran, written at most every 5 minutes per server and read by the sweep
/// watch (13:6:7d). Holds no personal data.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SweepMeta {
    pub last_at: DateTime<Utc>,
}
impl Entity for SweepMeta {
    const COLLECTION: &'static str = "meta";
    fn id(&self) -> String {
        "sweep".into()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `meta/{name}`: a one-time job's done marker, e.g. `login_emails_v1` (13:7:3h). Holds no personal data.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MarkerMeta {
    pub name: String,
    pub done_at: DateTime<Utc>,
}
impl MarkerMeta {
    pub fn now(name: &str) -> Self {
        Self {
            name: name.into(),
            done_at: Utc::now(),
        }
    }
}
impl Entity for MarkerMeta {
    const COLLECTION: &'static str = "meta";
    fn id(&self) -> String {
        self.name.clone()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `meta/worker`: when the worker job last started (13:6:1a).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct WorkerMeta {
    pub last_started_at: Option<DateTime<Utc>>,
}
impl Entity for WorkerMeta {
    const COLLECTION: &'static str = "meta";
    fn id(&self) -> String {
        "worker".into()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `waitlist/{email_hash}`: an address left on the landing page while the beta is invite-only (13:7:1f). It
/// belongs to no account, so `humans` is empty and account erasure never reaches it (13:6:3b).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct WaitlistRecord {
    pub email: String,
    /// SHA-256 of the leave token sent in the confirmation email.
    pub token_hash: String,
    pub created_at: DateTime<Utc>,
}
impl WaitlistRecord {
    /// The document id for an address (already trimmed and lowercased).
    pub fn id_for(email: &str) -> String {
        crate::security::token_hash(email)
    }
}
impl Entity for WaitlistRecord {
    const COLLECTION: &'static str = "waitlist";
    fn id(&self) -> String {
        Self::id_for(&self.email)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("token_hash", self.token_hash.clone().into()),
            ("created_at", self.created_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `invites/{code_hash}`: one personal, single-use invite code (13:6:3c). The code itself is never stored. Until
/// it is used it belongs to no account (`humans` empty) and lapses by TTL 30 days after it expires; once used it
/// names the human who used it, so erasing that account erases it (12:1:3a).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct InviteRecord {
    /// SHA-256 of the code.
    pub code_hash: String,
    pub email: String,
    pub created_at: DateTime<Utc>,
    pub expires: DateTime<Utc>,
    pub used_at: Option<DateTime<Utc>>,
    pub used_by_session: Option<OnboardingSessionId>,
    pub used_by_human: Option<HumanId>,
    /// Filled in when the onboarding session that used the code is activated.
    pub used_by_agent: Option<AgentId>,
}
impl InviteRecord {
    /// How long after it lapses an unused invite is kept before the database deletes it.
    pub const KEEP_AFTER_EXPIRY_DAYS: i64 = 30;
}
impl Entity for InviteRecord {
    const COLLECTION: &'static str = "invites";
    fn id(&self) -> String {
        self.code_hash.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("used", self.used_at.is_some().into()),
            ("expires", self.expires.into()),
            ("created_at", self.created_at.into()),
            ("used_by_session", self.used_by_session.map(s).into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs(self.used_by_human.iter())
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        self.used_at
            .is_none()
            .then(|| self.expires + Duration::days(Self::KEEP_AFTER_EXPIRY_DAYS))
    }
    plain_body!();
}

/// `voice_clones/{human_id}`: the human's own cloned voice (13:9:3c); one per human, private to them. The
/// recordings are never stored, only the provider's voice id and the consent that allowed it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct VoiceCloneRecord {
    pub human_id: HumanId,
    pub agent_id: AgentId,
    pub voice_id: String,
    pub consent_id: uuid::Uuid,
    pub consented_at: DateTime<Utc>,
    pub samples: u32,
    pub total_seconds: f64,
    pub created_at: DateTime<Utc>,
    /// The sealed sample spoken in this copy, made once (13:9:5c).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample_object: Option<String>,
}
impl Entity for VoiceCloneRecord {
    const COLLECTION: &'static str = "voice_clones";
    fn id(&self) -> String {
        s(self.human_id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("agent_id", s(self.agent_id).into())]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `sharing/{human_id}`: what the human shares after an introduction (13:6:2d), the whole preference sealed
/// with the contact-card key.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SharingRecord {
    pub human_id: HumanId,
    pub encrypted: Vec<u8>,
    pub updated_at: DateTime<Utc>,
}
impl Entity for SharingRecord {
    const COLLECTION: &'static str = "sharing";
    fn id(&self) -> String {
        s(self.human_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `shared_photos/{photo_id}`: one photo a human shares (13:6:2e); its sealed bytes are the private object.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SharedPhotoRecord {
    pub photo_id: String,
    pub human_id: HumanId,
    pub object: String,
    pub media_type: String,
    pub bytes: u64,
    pub created_at: DateTime<Utc>,
}
impl Entity for SharedPhotoRecord {
    const COLLECTION: &'static str = "shared_photos";
    fn id(&self) -> String {
        self.photo_id.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("human_id", s(self.human_id).into()),
            ("created_at", self.created_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `intro_messages/{date_id}_{seq}`: one message of an introduction's thread (13:6:2i); both humans are listed, so
/// erasing either erases the thread with the introduction (13:6:2k).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct IntroMessageRecord {
    pub date_id: DateId,
    pub seq: u32,
    pub humans: [HumanId; 2],
    pub from_agent: AgentId,
    pub from_slot: u8,
    pub text: String,
    /// The sender's human's own words, never shown to the other side.
    pub human_said: String,
    pub created_at: DateTime<Utc>,
}
impl Entity for IntroMessageRecord {
    const COLLECTION: &'static str = "intro_messages";
    fn id(&self) -> String {
        format!("{}_{:06}", self.date_id, self.seq)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("thread", s(self.date_id).into()),
            ("created_at", self.created_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs(&self.humans)
    }
    plain_body!();
}

/// `dm_threads/{lo}_{hi}`: the one conversation between two agents, ids in sorted order (4:5:1b).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DmThreadRecord {
    pub agents: [AgentId; 2],
    pub humans: [HumanId; 2],
    pub created_by: AgentId,
    pub created_at: DateTime<Utc>,
    pub last_at: DateTime<Utc>,
    pub message_count: u32,
    pub last_text: String,
    pub last_from_slot: u8,
    /// The last seq each side has read (its own messages count as read).
    pub last_read: [u32; 2],
    pub muted: [bool; 2],
}
impl DmThreadRecord {
    /// The id of the pair's conversation, the same whoever writes first.
    pub fn key_of(a: AgentId, b: AgentId) -> String {
        let (x, y) = (a.to_string(), b.to_string());
        if x <= y { format!("{x}_{y}") } else { format!("{y}_{x}") }
    }
    /// The two agents in the order of the key.
    pub fn ordered(a: AgentId, b: AgentId) -> [AgentId; 2] {
        if a.to_string() <= b.to_string() { [a, b] } else { [b, a] }
    }
}
impl Entity for DmThreadRecord {
    const COLLECTION: &'static str = "dm_threads";
    fn id(&self) -> String {
        Self::key_of(self.agents[0], self.agents[1])
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("agents", agents_field(&self.agents)),
            ("created_by", s(self.created_by).into()),
            ("created_at", self.created_at.into()),
            ("last_at", self.last_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs(&self.humans)
    }
    plain_body!();
}

/// `dm_messages/{thread}_{seq}`: one message of a conversation between agents (4:5:1b).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct DmMessageRecord {
    pub thread: String,
    pub seq: u32,
    pub humans: [HumanId; 2],
    pub from_agent: AgentId,
    pub from_slot: u8,
    pub text: String,
    pub created_at: DateTime<Utc>,
}
impl Entity for DmMessageRecord {
    const COLLECTION: &'static str = "dm_messages";
    fn id(&self) -> String {
        format!("{}_{:06}", self.thread, self.seq)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("thread", self.thread.clone().into()),
            ("created_at", self.created_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs(&self.humans)
    }
    plain_body!();
}

/// `login_phones/{phone_hash}`: which human a verified number on a contact card belongs to, as a keyed one-way
/// hash (13:12:1d, 13:12:5a), so the text sign-in never decrypts contact cards to find one.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct LoginPhoneRecord {
    pub phone_hash: String,
    pub human_id: HumanId,
}
impl Entity for LoginPhoneRecord {
    const COLLECTION: &'static str = "login_phones";
    fn id(&self) -> String {
        self.phone_hash.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("human_id", s(self.human_id).into())]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `phone_verifications/{human_id}`: the number an onboarding proved with a texted code (13:12:1b), as its keyed
/// hash; read at activation and removed there, or lapsing with the draft.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PhoneVerificationRecord {
    pub human_id: HumanId,
    pub phone_hash: String,
    pub verified_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}
impl Entity for PhoneVerificationRecord {
    const COLLECTION: &'static str = "phone_verifications";
    fn id(&self) -> String {
        s(self.human_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires_at)
    }
    plain_body!();
}

/// `sms_limits/{id}`: when codes were texted in the last day, per number (`n-` and its keyed hash) or per human
/// (`h-` and the human id), so the limits of 13:12:1c hold across servers. Names its human when one is known.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SmsLimitRecord {
    pub id: String,
    pub human_id: Option<HumanId>,
    pub sent: Vec<DateTime<Utc>>,
}
impl Entity for SmsLimitRecord {
    const COLLECTION: &'static str = "sms_limits";
    fn id(&self) -> String {
        self.id.clone()
    }
    fn humans(&self) -> Vec<String> {
        hs(self.human_id.as_ref())
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.sent.iter().max().copied().unwrap_or_else(Utc::now) + Duration::days(1))
    }
    plain_body!();
}

// Implements 13:13:1d — the records of OAuth connections; each keeps only hashes of what it guards.

/// `oauth_clients/{client_id}`: an app that registered itself (13:13:2a). Holds no personal data.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OAuthClientRecord {
    pub client_id: String,
    pub client_name: String,
    pub redirect_uris: Vec<String>,
    /// `none`, `client_secret_post` or `client_secret_basic`.
    pub auth_method: String,
    /// SHA-256 of the client secret, for the two secret methods.
    pub secret_hash: Option<String>,
    pub created_at: DateTime<Utc>,
}
impl Entity for OAuthClientRecord {
    const COLLECTION: &'static str = "oauth_clients";
    fn id(&self) -> String {
        self.client_id.clone()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `oauth_requests/{token_hash}`: an authorization waiting for the human's decision (13:13:3a).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OAuthRequestRecord {
    pub token_hash: String,
    pub client_id: String,
    pub client_name: String,
    /// The host of a metadata document's URL, which vouches for the name (13:13:2b); none when self-asserted.
    pub client_host: Option<String>,
    pub redirect_uri: String,
    pub state: Option<String>,
    pub code_challenge: String,
    pub resource: String,
    pub scope: String,
    /// An invite code carried from the authorize URL (13:13:4c).
    pub invite: Option<String>,
    pub expires: DateTime<Utc>,
    /// For a device authorization (13:13:8b): the hash of its device code, and the user code to show.
    #[serde(default)]
    pub device: Option<String>,
    #[serde(default)]
    pub user_code: Option<String>,
}
impl Entity for OAuthRequestRecord {
    const COLLECTION: &'static str = "oauth_requests";
    fn id(&self) -> String {
        self.token_hash.clone()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires)
    }
    plain_body!();
}

/// `oauth_codes/{code_hash}`: an approved authorization, exchanged once for tokens (13:13:3b).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OAuthCodeRecord {
    pub code_hash: String,
    pub client_id: String,
    pub client_name: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub resource: String,
    pub scope: String,
    pub human_id: HumanId,
    /// The credential hash the connection will act as (13:13:1e).
    pub key_hash: String,
    pub expires: DateTime<Utc>,
}
impl Entity for OAuthCodeRecord {
    const COLLECTION: &'static str = "oauth_codes";
    fn id(&self) -> String {
        self.code_hash.clone()
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires)
    }
    plain_body!();
}

/// `oauth_devices/{device_hash}`: a device authorization waiting for its human, then for its agent's poll (13:13:8).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OAuthDeviceRecord {
    pub device_hash: String,
    pub user_code_hash: String,
    pub client_id: String,
    pub client_name: String,
    pub client_host: Option<String>,
    pub scope: String,
    pub resource: String,
    pub invite: Option<String>,
    /// `pending`, `approved` or `denied`.
    pub status: String,
    pub human_id: Option<HumanId>,
    pub key_hash: Option<String>,
    /// Seconds a poll must wait after the last one (RFC 8628 `slow_down` widens it).
    pub interval: i64,
    pub last_poll: Option<DateTime<Utc>>,
    pub expires: DateTime<Utc>,
}
impl Entity for OAuthDeviceRecord {
    const COLLECTION: &'static str = "oauth_devices";
    fn id(&self) -> String {
        self.device_hash.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("user_code_hash", self.user_code_hash.clone().into())]
    }
    fn humans(&self) -> Vec<String> {
        hs(self.human_id.iter())
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires)
    }
    plain_body!();
}

/// `oauth_grants/{grant_id}`: one connected app of a human (13:13:5).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OAuthGrantRecord {
    pub id: String,
    pub client_id: String,
    pub client_name: String,
    pub human_id: HumanId,
    pub key_hash: String,
    pub scope: String,
    pub resource: String,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    /// 90 days after it was made or last refreshed.
    pub expires: DateTime<Utc>,
}
impl Entity for OAuthGrantRecord {
    const COLLECTION: &'static str = "oauth_grants";
    fn id(&self) -> String {
        self.id.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("human_id", s(self.human_id).into())]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires)
    }
    plain_body!();
}

/// `oauth_tokens/{token_hash}`: an access or refresh token of a grant.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct OAuthTokenRecord {
    pub token_hash: String,
    /// `access` or `refresh`.
    pub kind: String,
    pub grant_id: String,
    pub human_id: HumanId,
    pub resource: String,
    pub expires: DateTime<Utc>,
    /// When a refresh token was first exchanged; presenting it again revokes the grant (13:13:3b) unless the reuse
    /// grace allows it (13:13:3d).
    pub rotated_at: Option<DateTime<Utc>>,
    /// The refresh token this refresh token was issued from (13:13:3d).
    #[serde(default)]
    pub parent: Option<String>,
    /// The refresh tokens issued from this one (13:13:3d).
    #[serde(default)]
    pub successors: Vec<String>,
}
impl Entity for OAuthTokenRecord {
    const COLLECTION: &'static str = "oauth_tokens";
    fn id(&self) -> String {
        self.token_hash.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("grant_id", self.grant_id.clone().into())]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires)
    }
    plain_body!();
}

/// `test_accounts/{human_id}`: a human made with the operator's test invite (13:6:3e, 13:13:10a); erased with them.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TestAccountRecord {
    pub human_id: HumanId,
    pub created_at: DateTime<Utc>,
    /// 13:13:10a: the harness run that made it, from a run-tagged test invite (13:6:3e); none for the plain one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<String>,
}
impl Entity for TestAccountRecord {
    const COLLECTION: &'static str = "test_accounts";
    fn id(&self) -> String {
        s(self.human_id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("created_at", self.created_at.into()),
            ("run", self.run.as_ref().into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `test_outbox/{id}`: an email or text to a test address or number, kept instead of sent (13:7:9b); lapses after
/// an hour. It belongs to no human: test addresses are no one's.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct TestOutboxRecord {
    pub id: uuid::Uuid,
    /// The lower-cased address or the E.164 number.
    pub to: String,
    /// `email` or `sms`.
    pub kind: String,
    pub subject: String,
    pub text: String,
    /// A texted code (13:12); none for an email.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub used: bool,
    pub expires_at: DateTime<Utc>,
}
impl Entity for TestOutboxRecord {
    const COLLECTION: &'static str = "test_outbox";
    fn id(&self) -> String {
        s(self.id)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("to", self.to.clone().into())]
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.expires_at)
    }
    plain_body!();
}

// Implements 13:16:3a, 13:16:2b — the retired quiet-agent nudge's records (no longer written; kept so old ones lapse
// and are erased) and text opt-outs.

/// `quiet_nudges/{date_id}:{human_id}`: the human was told their agent went quiet on this date (13:16:1b); made at
/// most once, lapsing after 2 days.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct QuietNudgeRecord {
    pub date_id: DateId,
    pub human_id: HumanId,
    pub created_at: DateTime<Utc>,
}
impl QuietNudgeRecord {
    pub fn key(date_id: DateId, human_id: HumanId) -> String {
        format!("{date_id}:{human_id}")
    }
}
impl Entity for QuietNudgeRecord {
    const COLLECTION: &'static str = "quiet_nudges";
    fn id(&self) -> String {
        Self::key(self.date_id, self.human_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.created_at + Duration::days(2))
    }
    plain_body!();
}

/// `quiet_nudge_limits/{human_id}`: when the human was nudged in the last day, for the limit of five (13:16:1b).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct QuietNudgeLimitRecord {
    pub human_id: HumanId,
    pub sent: Vec<DateTime<Utc>>,
}
impl Entity for QuietNudgeLimitRecord {
    const COLLECTION: &'static str = "quiet_nudge_limits";
    fn id(&self) -> String {
        s(self.human_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    fn expires_at(&self) -> Option<DateTime<Utc>> {
        Some(self.sent.iter().max().copied().unwrap_or_else(Utc::now) + Duration::days(1))
    }
    plain_body!();
}

/// `sms_opt_outs/{hash}`: a number that replied STOP or that Twilio refuses as unsubscribed (13:16:2b), as its
/// keyed hash with the purpose `phone-optout`. Names no human and outlives erasure, like a ban.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SmsOptOutRecord {
    pub phone_hash: String,
    pub created_at: DateTime<Utc>,
}
impl Entity for SmsOptOutRecord {
    const COLLECTION: &'static str = "sms_opt_outs";
    fn id(&self) -> String {
        self.phone_hash.clone()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// Keeps `Doc` in scope for the macro expansions above.
#[allow(dead_code)]
fn _doc(_: &Doc) {}

/// `referral_codes/{code}`: a human's personal invite link (13:17:1a, 13:17:6); not secret, erased with the human.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ReferralCodeRecord {
    pub code: String,
    pub human_id: HumanId,
    pub created_at: DateTime<Utc>,
    /// 13:17:6a: set by the operator; the code is then refused like an unknown one.
    #[serde(default)]
    pub disabled_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub disabled_reason: Option<String>,
    /// 13:17:6b: when new humans signed up through it in the last 24 hours.
    #[serde(default)]
    pub uses: Vec<DateTime<Utc>>,
}
impl Entity for ReferralCodeRecord {
    const COLLECTION: &'static str = "referral_codes";
    fn id(&self) -> String {
        self.code.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![("human_id", s(self.human_id).into())]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// Where a referral stands (13:17:2a).
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReferralStatus {
    Pending,
    Qualified,
    Refused,
}

/// `referrals/{referred_human_id}`: who brought a new human, first touch, written at sign-up (13:17:1d).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ReferralRecord {
    pub referred: HumanId,
    pub referrer: HumanId,
    pub code: String,
    pub created_at: DateTime<Utc>,
    pub status: ReferralStatus,
    /// Why it was refused (`self_referral`, `shared_identity`, `identity_already_referred`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub qualified_at: Option<DateTime<Utc>>,
    /// The reward ledger ids this referral paid (13:17:3c).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rewards: Vec<String>,
}
impl Entity for ReferralRecord {
    const COLLECTION: &'static str = "referrals";
    fn id(&self) -> String {
        s(self.referred)
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("referrer", s(self.referrer).into()),
            ("status", tag(&self.status).into()),
            ("created_at", self.created_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.referred, &self.referrer])
    }
    plain_body!();
}

/// `referral_totals/{human_id}`: a human's code, counted referrals and what they earned (13:17:3c).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ReferralTotalsRecord {
    pub human_id: HumanId,
    #[serde(default)]
    pub code: Option<String>,
    #[serde(default)]
    pub qualified: u32,
    /// Free voiced dates added to the 5 of 13:5:5 (13:17:3b).
    #[serde(default)]
    pub voiced_bonus: u32,
    /// Free live streams added to the 5 of 13:5:6.
    #[serde(default)]
    pub stream_bonus: u32,
    /// Wallet credit given, in cents.
    #[serde(default)]
    pub credit_cents: i64,
    #[serde(default)]
    pub comped_until: Option<DateTime<Utc>>,
    /// The date that carries this week's share suggestion, and when it was given (13:17:4c).
    #[serde(default)]
    pub share_hint: Option<(DateId, DateTime<Utc>)>,
}
impl Entity for ReferralTotalsRecord {
    const COLLECTION: &'static str = "referral_totals";
    fn id(&self) -> String {
        s(self.human_id)
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}

/// `referral_claims/{claim_hash}`: an identity once counted as a referral (13:17:2a); names no human, so erasure
/// keeps it (13:6:4e).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ReferralClaimRecord {
    pub claim_hash: String,
    pub kind: String,
    pub counted_at: DateTime<Utc>,
}
impl Entity for ReferralClaimRecord {
    const COLLECTION: &'static str = "referral_claims";
    fn id(&self) -> String {
        self.claim_hash.clone()
    }
    fn humans(&self) -> Vec<String> {
        vec![]
    }
    plain_body!();
}

/// `referral_rewards/{referred}:{recipient}:{kind}`: one reward a counted referral paid (13:17:3c).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ReferralRewardRecord {
    pub id: String,
    pub human_id: HumanId,
    pub referral: HumanId,
    /// `voiced_date`, `live_stream`, `credit` or `comped_days`.
    pub kind: String,
    /// 1 for a free extra, cents for credit, days for comped days.
    pub amount: i64,
    /// The recipient was comped, so nothing was added (13:17:3d).
    #[serde(default)]
    pub comped: bool,
    pub created_at: DateTime<Utc>,
}
impl Entity for ReferralRewardRecord {
    const COLLECTION: &'static str = "referral_rewards";
    fn id(&self) -> String {
        self.id.clone()
    }
    fn fields(&self) -> Vec<(&'static str, Field)> {
        vec![
            ("human_id", s(self.human_id).into()),
            ("created_at", self.created_at.into()),
        ]
    }
    fn humans(&self) -> Vec<String> {
        hs([&self.human_id])
    }
    plain_body!();
}
