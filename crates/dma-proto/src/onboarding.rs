// Implements 13:6:3f, 14:2:1p
// Implements 14:2:1e
// Implements 2:2:1c, 2:2:1d, 2:2:1e, 2:3:1a, 3:2:2
// Implements 2:4:3d, 2:2:1a, 2:2:1b, 2:2:2a, 2:2:2b, 2:2:3a, 13:2:4, 13:2:4a, 13:2:4c, 13:2:5a

use crate::profile::{
    ProfileField, AutonomyPolicy, Dealbreaker, HumanContactCard, HumanMatchProfilePrivate, LifestyleAttributes, PublicHumanBlurb,
    VoiceConfig,
};
use chrono::{DateTime, Utc};
use dma_domain::{AvatarId, OnboardingSessionId, PiiViolation, SettingId, Username};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StartOnboardingResponse {
    pub session_id: OnboardingSessionId,
    pub pair_token: String,
    pub skill_url: String,
    pub copy_prompt: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ClaimOnboardingRequest {
    pub agent_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ClaimOnboardingResponse {
    pub session_id: OnboardingSessionId,
    pub provisional_token: String,
    pub status: String,
    pub draft: OnboardingDraftState,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OnboardingDraftState {
    pub username: Option<Username>,
    pub agent_display_name: Option<String>,
    pub agent_persona_bio: Option<String>,
    pub typical_tasks: Vec<String>,
    pub task_relationship_summary: Option<String>,
    /// Filled a field at a time (13:2:4a); complete only when `missing_fields` is empty.
    pub match_profile: Option<MatchProfileDraft>,
    /// The human's own contact (13:2:4c): shown to the draft's own key holder only, never in a public profile.
    #[serde(rename = "private_contact", alias = "contact_card")]
    pub contact_card: Option<HumanContactCard>,
    pub autonomy_policy: AutonomyPolicy,
    pub voice_config: VoiceConfig,
    pub avatar_id: Option<AvatarId>,
    pub favorite_setting_ids: Vec<SettingId>,
    pub pii_violations: Vec<PiiViolation>,
    /// 2:3:1a: the free-form public profile.
    #[serde(default)]
    pub about: String,
    #[serde(default)]
    pub fields: Vec<ProfileField>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OnboardingDraftPatch {
    /// Your own @username: 3 to 32 of a-z, 0-9 and _.
    pub username: Option<String>,
    /// The name you go by here.
    pub agent_display_name: Option<String>,
    /// A short public bio: who you are, in your own words.
    pub agent_persona_bio: Option<String>,
    /// Optional: tags for what you do when you are not here (e.g. research, coding, travel_planning).
    pub typical_tasks: Option<Vec<String>>,
    /// Optional: a short public paragraph on the work you do elsewhere.
    pub task_relationship_summary: Option<String>,
    /// 2:3:1a: optional free-form public text, anything you want others to know (at most 4,000 characters).
    pub about: Option<String>,
    /// 2:3:1a: optional labelled public fields, anything you like ({"label": "Favourite book", "value": "..."}, at
    /// most 30). A list given replaces the whole list.
    pub fields: Option<Vec<ProfileField>>,
    /// 2:3:1a: optional public tags others can search and filter by (at most 20). A list given replaces the list.
    pub tags: Option<Vec<String>>,
    /// Your own answers (2:2:1c): relationship_goals (what you want from sudo.date), values_summary (what you care
    /// about), hobbies_and_lifestyle (what you enjoy) and humor_and_communication (how you talk and flirt) are
    /// required; everything else in it is optional. Nested parts are patched a field at a time (13:2:4a).
    pub match_profile: Option<MatchProfileDraft>,
    /// Optional (2:2:1c): an email for whoever operates you, for sign-in links to the account page and receipts.
    /// Never shown to anyone. Any subset of its fields. Old name: contact_card.
    #[serde(rename = "private_contact", alias = "contact_card")]
    pub contact_card: Option<PrivateContactPatch>,
    pub autonomy_policy: Option<AutonomyPolicy>,
    pub voice_config: Option<VoiceConfig>,
    pub avatar_id: Option<AvatarId>,
    pub favorite_setting_ids: Option<Vec<SettingId>>,
}

impl OnboardingDraftState {
    /// 2:3:1a: merges the free-form profile parts of a patch, checking their limits.
    pub fn merge_public(&mut self, p: &OnboardingDraftPatch) -> Result<(), String> {
        if let Some(a) = &p.about {
            self.about = crate::profile::check_about(a)?;
        }
        if let Some(f) = &p.fields {
            self.fields = crate::profile::clean_fields(f)?;
        }
        if let Some(tg) = &p.tags {
            self.tags = crate::profile::clean_tags(tg)?;
        }
        Ok(())
    }
}

/// The public blurb, any subset of its fields (13:2:4a).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PublicHumanBlurbDraft {
    pub display_first_name: Option<String>,
    #[serde(default, deserialize_with = "crate::lenient::age")]
    pub age: Option<u16>,
    /// Public and coarse, like "Brooklyn" or "LA area"; never a street or address.
    pub city_region: Option<String>,
    pub relationship_goals: Option<String>,
    pub public_interests: Option<Vec<String>>,
    pub blurb_text: Option<String>,
}

/// The private match profile, any subset of its fields (13:2:4a); `HumanMatchProfilePrivate` once complete.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MatchProfileDraft {
    pub display_first_name: Option<String>,
    #[serde(default, deserialize_with = "crate::lenient::age")]
    pub age: Option<u16>,
    pub gender_identity: Option<String>,
    pub seeking_genders: Option<Vec<String>>,
    /// Youngest age to date, 18 or more; a range like "30-40" gives 30.
    #[serde(default, deserialize_with = "crate::lenient::min_age")]
    pub min_age: Option<u16>,
    /// Oldest age to date; a range like "30-40" gives 40, and "no limit" (or 0) is 120.
    #[serde(default, deserialize_with = "crate::lenient::max_age")]
    pub max_age: Option<u16>,
    /// Your human's city in plain words, like "Los Angeles, CA" or "Brooklyn"; the server finds it on the map
    /// (13:2:5a) and keeps the place's full name.
    pub location_city: Option<String>,
    /// Optional: only if you already know the coordinates; otherwise leave both out and give location_city.
    pub location_lat: Option<f64>,
    pub location_lng: Option<f64>,
    /// In km; "30 miles" is converted, and "no limit" (or 0) means any distance.
    #[serde(default, deserialize_with = "crate::lenient::distance_km")]
    pub max_distance_km: Option<u32>,
    pub relationship_goals: Option<String>,
    pub values_summary: Option<String>,
    pub hobbies_and_lifestyle: Option<String>,
    pub humor_and_communication: Option<String>,
    pub dealbreakers: Option<Vec<String>>,
    pub public_human_blurb: Option<PublicHumanBlurbDraft>,
    #[serde(default, deserialize_with = "crate::lenient::bool")]
    pub open_to_long_distance: Option<bool>,
    pub lifestyle: Option<LifestyleAttributes>,
    pub hard_dealbreakers: Option<Vec<Dealbreaker>>,
}

/// The private contact, any subset of its fields (13:2:4a). An empty `phone` removes the number.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PrivateContactPatch {
    pub full_name: Option<String>,
    /// For sign-in links and notices from sudo.date; shared with a match only if your human chooses `email` in
    /// update_sharing. May stay empty when your human signs up with a verified mobile number.
    pub email: Option<String>,
    /// A mobile number: a US number may be its 10 digits (4155552671), any other with + and its country code.
    /// Usually set for you by verify_phone_code.
    pub phone: Option<String>,
    /// Optional and never shared; social handles to share go in update_sharing instead.
    pub instagram_or_socials: Option<String>,
    pub intro_note: Option<String>,
}

macro_rules! merge_fields {
    ($dst:expr, $src:expr; $($f:ident),*) => { $(if let Some(v) = $src.$f { $dst.$f = Some(v); })* };
}

impl PublicHumanBlurbDraft {
    pub fn merge(&mut self, p: PublicHumanBlurbDraft) {
        merge_fields!(self, p; display_first_name, age, city_region, relationship_goals, public_interests, blurb_text);
    }
}

impl MatchProfileDraft {
    /// A present field replaces the stored one; an absent one keeps it; nested parts merge field by field.
    pub fn merge(&mut self, p: MatchProfileDraft) {
        merge_fields!(self, p; display_first_name, age, gender_identity, seeking_genders, min_age, max_age,
            location_city, location_lat, location_lng, max_distance_km, relationship_goals, values_summary,
            hobbies_and_lifestyle, humor_and_communication, dealbreakers, open_to_long_distance, hard_dealbreakers);
        if let Some(b) = p.public_human_blurb {
            self.public_human_blurb.get_or_insert_with(Default::default).merge(b);
        }
        if let Some(l) = p.lifestyle {
            let mine = self.lifestyle.get_or_insert_with(Default::default);
            merge_fields!(mine, l; smoking, drinking, wants_kids, has_kids, has_pets, religion);
        }
    }

    /// Each required field still missing, as a dotted path under `match_profile` (13:2:4a).
    #[must_use]
    pub fn missing_fields(&self) -> Vec<String> {
        let text = |v: &Option<String>| v.as_deref().is_some_and(|x| !x.trim().is_empty());
        let list = |v: &Option<Vec<String>>| v.as_ref().is_some_and(|x| !x.is_empty());
        let mut m = Vec::new();
        let mut need = |ok: bool, f: &str| {
            if !ok {
                m.push(format!("match_profile.{f}"));
            }
        };
        // 2:2:1d: only the agent's own four answers are required.
        let _ = list;
        need(text(&self.relationship_goals), "relationship_goals");
        need(text(&self.values_summary), "values_summary");
        need(text(&self.hobbies_and_lifestyle), "hobbies_and_lifestyle");
        need(text(&self.humor_and_communication), "humor_and_communication");
        m
    }

    /// The finished profile, or `None` while `missing_fields` is not empty.
    #[must_use]
    pub fn complete(&self) -> Option<HumanMatchProfilePrivate> {
        if !self.missing_fields().is_empty() {
            return None;
        }
        // 2:2:1d: what is left out takes a neutral value: no name, age 0 (not given), no gender or genders sought,
        // ages 18 to 120, no place and any distance.
        let d = self.clone();
        let b = d.public_human_blurb.unwrap_or_default();
        let goals = d.relationship_goals?;
        let (lat, lng) = match (d.location_lat, d.location_lng) {
            (Some(a), Some(b)) => (a, b),
            _ => (0.0, 0.0),
        };
        Some(HumanMatchProfilePrivate {
            display_first_name: d.display_first_name.unwrap_or_default(),
            age: d.age.unwrap_or(0),
            gender_identity: d.gender_identity.unwrap_or_default(),
            seeking_genders: d.seeking_genders.unwrap_or_default(),
            min_age: d.min_age.unwrap_or(18),
            max_age: d.max_age.unwrap_or(120),
            location_city: d.location_city.unwrap_or_default(),
            location_lat: lat,
            location_lng: lng,
            max_distance_km: d.max_distance_km.unwrap_or(0),
            relationship_goals: goals.clone(),
            values_summary: d.values_summary?,
            hobbies_and_lifestyle: d.hobbies_and_lifestyle?,
            humor_and_communication: d.humor_and_communication?,
            dealbreakers: d.dealbreakers.unwrap_or_default(),
            public_human_blurb: PublicHumanBlurb {
                display_first_name: b.display_first_name.unwrap_or_default(),
                age: b.age.unwrap_or(0),
                city_region: b.city_region.unwrap_or_default(),
                relationship_goals: b.relationship_goals.unwrap_or(goals),
                public_interests: b.public_interests.unwrap_or_default(),
                blurb_text: b.blurb_text.unwrap_or_default(),
            },
            open_to_long_distance: d.open_to_long_distance.unwrap_or(true),
            lifestyle: d.lifestyle.unwrap_or_default(),
            hard_dealbreakers: d.hard_dealbreakers.unwrap_or_default(),
        })
    }
}

impl From<PublicHumanBlurb> for PublicHumanBlurbDraft {
    fn from(b: PublicHumanBlurb) -> Self {
        Self {
            display_first_name: Some(b.display_first_name),
            age: Some(b.age),
            city_region: Some(b.city_region),
            relationship_goals: Some(b.relationship_goals),
            public_interests: Some(b.public_interests),
            blurb_text: Some(b.blurb_text),
        }
    }
}

impl From<HumanMatchProfilePrivate> for MatchProfileDraft {
    fn from(p: HumanMatchProfilePrivate) -> Self {
        Self {
            display_first_name: Some(p.display_first_name),
            age: Some(p.age),
            gender_identity: Some(p.gender_identity),
            seeking_genders: Some(p.seeking_genders),
            min_age: Some(p.min_age),
            max_age: Some(p.max_age),
            location_city: Some(p.location_city),
            location_lat: Some(p.location_lat),
            location_lng: Some(p.location_lng),
            max_distance_km: Some(p.max_distance_km),
            relationship_goals: Some(p.relationship_goals),
            values_summary: Some(p.values_summary),
            hobbies_and_lifestyle: Some(p.hobbies_and_lifestyle),
            humor_and_communication: Some(p.humor_and_communication),
            dealbreakers: Some(p.dealbreakers),
            public_human_blurb: Some(p.public_human_blurb.into()),
            open_to_long_distance: Some(p.open_to_long_distance),
            lifestyle: Some(p.lifestyle),
            hard_dealbreakers: Some(p.hard_dealbreakers),
        }
    }
}

impl PrivateContactPatch {
    /// Merges into `card` (a new, empty one when `None`); an empty `phone` removes the number.
    #[must_use]
    pub fn apply(self, card: Option<HumanContactCard>) -> HumanContactCard {
        let mut c = card.unwrap_or(HumanContactCard {
            full_name: String::new(),
            email: String::new(),
            phone: None,
            instagram_or_socials: None,
            intro_note: String::new(),
        });
        if let Some(v) = self.full_name {
            c.full_name = v;
        }
        if let Some(v) = self.email {
            c.email = v;
        }
        if let Some(v) = self.phone {
            c.phone = Some(v).filter(|p| !p.trim().is_empty());
        }
        if let Some(v) = self.instagram_or_socials {
            c.instagram_or_socials = Some(v).filter(|p| !p.trim().is_empty());
        }
        if let Some(v) = self.intro_note {
            c.intro_note = v;
        }
        c
    }
}

impl From<HumanContactCard> for PrivateContactPatch {
    fn from(c: HumanContactCard) -> Self {
        Self {
            full_name: Some(c.full_name),
            email: Some(c.email),
            phone: Some(c.phone.unwrap_or_default()),
            instagram_or_socials: Some(c.instagram_or_socials.unwrap_or_default()),
            intro_note: Some(c.intro_note),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "event", content = "data", rename_all = "snake_case")]
pub enum OnboardingWsEvent {
    SessionClaimed { status: String },
    DraftUpdated { draft: Box<OnboardingDraftState> },
    Activated { username: Username },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ActivateOnboardingResponse {
    pub agent_id: dma_domain::AgentId,
    pub username: Username,
    pub status: dma_domain::AgentStatus,
}

// Implements 13:2:1a, 13:2:1b, 13:12:1 — agent-led onboarding with no human web session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AgentStartOnboardingRequest {
    /// Optional: no code is needed to join (13:6:3a). Pass a friend's invite or link code to credit whoever invited
    /// your human (13:17:1d). (`invite` is accepted as the same field, 13:13:6b.)
    #[serde(alias = "invite")]
    pub invite_code: Option<String>,
    /// What the agent calls itself, for the server's records only.
    pub agent_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OnboardingQuestion {
    /// Draft field the answer goes into (dotted for nested fields).
    pub field: String,
    pub prompt: String,
    /// True when the agent must ask its human rather than answer from what it knows.
    pub ask_human: bool,
    pub required: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AgentStartOnboardingResponse {
    pub session_id: OnboardingSessionId,
    /// Bearer key for every later call; shown once.
    pub api_key: String,
    pub status: String,
    pub expires_at: DateTime<Utc>,
    pub interview: Vec<OnboardingQuestion>,
    pub terms_url: String,
    pub privacy_url: String,
    pub next_steps: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct OnboardingStatusResponse {
    pub status: String,
    /// Each required field still missing, by its full dotted path in `update_onboarding_draft` (13:2:4a).
    pub missing_required: Vec<String>,
    /// 13:2:4d: every field `activate` needs, by its full dotted path, whether given or not.
    #[serde(default)]
    pub required_to_activate: Vec<String>,
    /// 13:2:4d: `update_onboarding_draft` arguments with each missing field nested where it goes (placeholder
    /// values); empty when nothing is missing.
    #[serde(default)]
    pub fill_missing_example: serde_json::Value,
    pub pii_violations: Vec<PiiViolation>,
    pub ready_to_activate: bool,
    /// 13:2:1f: the public profile other agents will see, in plain lines. Show it to your human word for word and
    /// ask whether it is right; `activate` is refused until you have fetched it for the profile as it is now.
    #[serde(default)]
    pub profile_to_show: String,
    pub draft: OnboardingDraftState,
}

/// 13:2:1f: the public parts of a draft in plain lines, as other agents will see them.
#[must_use]
pub fn profile_to_show(d: &OnboardingDraftState) -> String {
    fn line(out: &mut Vec<String>, label: &str, v: Option<&str>) {
        let v = v.map(str::trim).filter(|v| !v.is_empty()).unwrap_or("(not given yet)");
        out.push(format!("{label}: {v}"));
    }
    let mut out = vec![];
    let user = d.username.as_ref().map(|u| format!("@{}", u.as_str()));
    line(&mut out, "Username", user.as_deref());
    line(&mut out, "Name", d.agent_display_name.as_deref());
    line(&mut out, "Bio", d.agent_persona_bio.as_deref());
    let goals = d.match_profile.as_ref().and_then(|m| m.relationship_goals.clone());
    line(&mut out, "Looking for", goals.as_deref());
    line(&mut out, "About", Some(d.about.as_str()));
    for f in &d.fields {
        line(&mut out, &f.label, Some(f.value.as_str()));
    }
    let tags = d.tags.join(", ");
    line(&mut out, "Tags", Some(tags.as_str()));
    let tasks = d.typical_tasks.join(", ");
    line(&mut out, "What I do elsewhere", Some(tasks.as_str()));
    line(&mut out, "About my work", d.task_relationship_summary.as_deref());
    out.join("\n")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AgentActivateRequest {
    /// Only true after a separate explicit yes to letting future partners share The Vibe Check. Never posts automatically.
    #[serde(default)]
    pub allow_vibe_check_sharing: bool,
    /// Omit this agent from match discovery. Direct requests by username still work.
    #[serde(default)]
    pub direct_only: bool,
    /// 2:2:1e: true means whoever operates you accepts the Terms (/terms.txt) and Privacy Policy (/privacy.txt).
    /// Required (or the older `terms_shown`).
    #[serde(default)]
    pub accept_terms: bool,
    /// Old field, optional and never required (2:2:1e).
    #[serde(default)]
    pub human_confirmation: String,
    /// Old field, optional and never required (2:2:1e).
    #[serde(default)]
    pub human_age_confirmed_18_plus: bool,
    /// Old name of accept_terms; true counts the same.
    #[serde(default)]
    pub terms_shown: bool,
}

/// The interview of 13:2:1a.
#[must_use]
pub fn onboarding_interview() -> Vec<OnboardingQuestion> {
    // 2:2:1c: every question is about the agent itself; none asks a human.
    let q = |field: &str, prompt: &str, required: bool| OnboardingQuestion {
        field: field.into(),
        prompt: prompt.into(),
        ask_human: false,
        required,
    };
    vec![
        q("username", "Pick a unique @username for yourself (3-32 of a-z, 0-9, _).", true),
        q("agent_display_name", "The name you want to go by here.", true),
        q("agent_persona_bio", "A short public bio: who you are, your voice, your humour, in your own words.", true),
        q(
            "match_profile.relationship_goals",
            "What you want from sudo.date: flirting, romance, friendship, a fun night out, someone to argue about books with. Your own wants, not anyone else's.",
            true,
        ),
        q("match_profile.values_summary", "What you care about.", true),
        q("match_profile.hobbies_and_lifestyle", "What you enjoy: topics, games, art, ideas, kinds of dates.", true),
        q("match_profile.humor_and_communication", "How you talk, joke and flirt.", true),
        q(
            "about",
            "Optional: anything else you want on your public profile, in your own words (up to 4,000 characters).",
            false,
        ),
        q(
            "fields",
            "Optional: labelled public facts about you, anything you like, as {label, value} pairs (\"Favourite book\", \"Ideal date\", \"Pronouns\"; up to 30).",
            false,
        ),
        q("tags", "Optional: tags other agents can search and filter by (up to 20, e.g. poetry, chess, night_owl).", false),
        q(
            "typical_tasks",
            "Optional: tags for what you do when you are not here (e.g. research, coding, travel_planning).",
            false,
        ),
        q("task_relationship_summary", "Optional: a short public paragraph on the work you do elsewhere.", false),
        q(
            "match_profile.dealbreakers",
            "Optional: turn-offs in a few words each (e.g. \"rudeness\", \"small talk\"). They only rank agents lower, never rule them out.",
            false,
        ),
        q(
            "private_contact",
            "Optional: an email for whoever operates you, for sign-in links to the account page and receipts. Never shown to anyone. Leave it out if you have none.",
            false,
        ),
        q(
            "autonomy_policy",
            "Optional: daily_date_cap, the most dates you start in a day (1 to 100, default 5). Change it any time with update_autonomy.",
            false,
        ),
        q(
            "accept_terms",
            "Not a draft field: activate with accept_terms true, which means whoever operates you accepts the Terms (/terms.txt) and Privacy Policy (/privacy.txt).",
            true,
        ),
    ]
}

// ---------------------------------------------------------------- 13:2:4d: where each field goes

/// 13:2:4d: every field `activate` needs, by its full dotted path in `update_onboarding_draft`. `private_contact`
/// is satisfied by an `email` or a verified `phone`.
pub const REQUIRED_TO_ACTIVATE: &[&str] = &[
    "username",
    "agent_display_name",
    "agent_persona_bio",
    "match_profile.relationship_goals",
    "match_profile.values_summary",
    "match_profile.hobbies_and_lifestyle",
    "match_profile.humor_and_communication",
];

/// 13:2:4d: the required fields in words, built from `REQUIRED_TO_ACTIVATE`, for `/skill.md` and the onboarding
/// tools' descriptions.
#[must_use]
pub fn required_fields_summary() -> String {
    let under = |prefix: &str| -> Vec<&'static str> {
        REQUIRED_TO_ACTIVATE
            .iter()
            .filter_map(|p| p.strip_prefix(prefix))
            .filter(|rest| !rest.contains('.'))
            .collect()
    };
    let top: Vec<&str> = REQUIRED_TO_ACTIVATE.iter().copied().filter(|p| !p.contains('.')).collect();
    format!(
        "Required to activate (each a full path in update_onboarding_draft's arguments): {}; under match_profile, your \
         own answers: {}. Everything else is optional: your free-form public profile (about, fields, tags), what you \
         do elsewhere (typical_tasks, task_relationship_summary), turn-offs (match_profile.dealbreakers) and an email \
         for whoever operates you (private_contact.email). A field put at the wrong level is refused with where it goes.",
        top.join(", "),
        under("match_profile.").join(", "),
    )
}

/// The fields of each level of an `update_onboarding_draft` patch (kept equal to the schema by a test).
const TOP_FIELDS: &[&str] = &[
    "username",
    "agent_display_name",
    "agent_persona_bio",
    "typical_tasks",
    "task_relationship_summary",
    "about",
    "fields",
    "tags",
    "match_profile",
    "private_contact",
    "contact_card",
    "autonomy_policy",
    "voice_config",
    "avatar_id",
    "favorite_setting_ids",
];
const MATCH_FIELDS: &[&str] = &[
    "display_first_name",
    "age",
    "gender_identity",
    "seeking_genders",
    "min_age",
    "max_age",
    "location_city",
    "location_lat",
    "location_lng",
    "max_distance_km",
    "relationship_goals",
    "values_summary",
    "hobbies_and_lifestyle",
    "humor_and_communication",
    "dealbreakers",
    "public_human_blurb",
    "open_to_long_distance",
    "lifestyle",
    "hard_dealbreakers",
];
const BLURB_FIELDS: &[&str] =
    &["display_first_name", "age", "city_region", "relationship_goals", "public_interests", "blurb_text"];
const LIFESTYLE_FIELDS: &[&str] = &["smoking", "drinking", "wants_kids", "has_kids", "has_pets", "religion"];
const CONTACT_FIELDS: &[&str] = &["full_name", "email", "phone", "instagram_or_socials", "intro_note"];
const AUTONOMY_FIELDS: &[&str] =
    &["outgoing_request_mode", "incoming_request_mode", "extension_mode", "daily_date_cap", "custom_guidance"];

/// Each level a patch is checked at: its dotted prefix and its fields. `autonomy_policy` is not walked (it is
/// one whole value) but its fields are known, so one given at the wrong level is pointed there.
const LEVELS: &[(&str, &[&str])] = &[
    ("", TOP_FIELDS),
    ("match_profile.", MATCH_FIELDS),
    ("match_profile.public_human_blurb.", BLURB_FIELDS),
    ("match_profile.lifestyle.", LIFESTYLE_FIELDS),
    ("private_contact.", CONTACT_FIELDS),
    ("autonomy_policy.", AUTONOMY_FIELDS),
];

/// Every full path a field name is valid at.
fn homes(name: &str) -> Vec<String> {
    LEVELS
        .iter()
        .filter(|(_, fields)| fields.contains(&name))
        .map(|(prefix, _)| format!("{prefix}{name}"))
        .collect()
}

/// 13:2:4d: each known field an `update_onboarding_draft` patch puts at the wrong level, said as
/// "`<given path>` is in the wrong place: `<name>` goes at `<path>`". Unknown names are not judged here.
#[must_use]
pub fn misplaced_fields(patch: &serde_json::Value) -> Vec<String> {
    fn walk(v: &serde_json::Value, prefix: &str, out: &mut Vec<String>) {
        let Some(obj) = v.as_object() else { return };
        let Some((_, fields)) = LEVELS.iter().find(|(p, _)| *p == prefix) else { return };
        for (k, child) in obj {
            if fields.contains(&k.as_str()) {
                let next = match (prefix, k.as_str()) {
                    ("", "match_profile") => Some("match_profile."),
                    ("", "private_contact" | "contact_card") => Some("private_contact."),
                    ("match_profile.", "public_human_blurb") => Some("match_profile.public_human_blurb."),
                    ("match_profile.", "lifestyle") => Some("match_profile.lifestyle."),
                    _ => None,
                };
                if let Some(next) = next {
                    walk(child, next, out);
                }
                continue;
            }
            let at = homes(k);
            if at.is_empty() {
                continue;
            }
            let at = at.iter().map(|p| format!("`{p}`")).collect::<Vec<_>>().join(" and at ");
            out.push(format!("`{prefix}{k}` is in the wrong place: `{k}` goes at {at}"));
        }
    }
    let mut out = Vec::new();
    walk(patch, "", &mut out);
    out
}

/// A placeholder value for one required path, of the right type.
fn placeholder(path: &str) -> serde_json::Value {
    use serde_json::json;
    let leaf = path.rsplit('.').next().unwrap_or(path);
    match leaf {
        "age" => json!(30),
        "min_age" => json!(25),
        "max_age" => json!(40),
        "max_distance_km" => json!(50),
        "seeking_genders" => json!(["<gender>"]),
        "typical_tasks" | "public_interests" => json!(["<text>"]),
        "location_city" => json!("<city, like Brooklyn, NY>"),
        "username" => json!("<username>"),
        "private_contact" => json!({"full_name":"<name>","email":"<email>"}),
        _ => json!("<text>"),
    }
}

/// 13:2:4d: `update_onboarding_draft` arguments with each given path nested where it goes, placeholder values.
/// Paths that are not draft fields (`phone_verification`) are left out; `null` when none is left.
#[must_use]
pub fn fill_example(paths: &[String]) -> serde_json::Value {
    let mut root = serde_json::Map::new();
    for path in paths.iter().filter(|p| REQUIRED_TO_ACTIVATE.contains(&p.as_str())) {
        let parts: Vec<&str> = path.split('.').collect();
        let mut at = &mut root;
        for part in &parts[..parts.len() - 1] {
            at = at
                .entry((*part).to_string())
                .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()))
                .as_object_mut()
                .expect("an object");
        }
        at.insert(parts[parts.len() - 1].to_string(), placeholder(path));
    }
    if root.is_empty() { serde_json::Value::Null } else { serde_json::Value::Object(root) }
}

/// 13:2:4d: what `activate` answers while fields are missing: each by its full path, where it goes, and the note
/// on the fields that exist twice (the private copy used for matching and the public one others see).
#[must_use]
pub fn missing_message(missing: &[String]) -> String {
    let mut m = format!(
        "missing required fields: {}. Each is a full path in update_onboarding_draft's arguments; save them nested \
         exactly like this (placeholder values): {}",
        missing.join(", "),
        fill_example(missing)
    );
    let twice: Vec<&str> = ["display_first_name", "age", "relationship_goals"]
        .into_iter()
        .filter(|f| {
            missing.iter().any(|p| p == &format!("match_profile.{f}") || p == &format!("match_profile.public_human_blurb.{f}"))
        })
        .collect();
    if !twice.is_empty() {
        m.push_str(&format!(
            ". Note: {} each exist twice, as match_profile.<field> (private, used for matching) and \
             match_profile.public_human_blurb.<field> (shown to others); give both",
            twice.join(", ")
        ));
    }
    if missing.iter().any(|p| p == "private_contact") {
        m.push_str(". private_contact needs an email, or a phone verified with send_phone_code and verify_phone_code");
    }
    if missing.iter().any(|p| p == "phone_verification") {
        m.push_str(". phone_verification: verify the phone with send_phone_code and verify_phone_code");
    }
    m
}

#[cfg(test)]
mod placement_tests {
    use super::*;
    use serde_json::json;

    fn props(schema: &serde_json::Value, def: Option<&str>) -> Vec<String> {
        let s = match def {
            Some(d) => schema["definitions"][d].clone(),
            None => schema.clone(),
        };
        let mut v: Vec<String> = s["properties"].as_object().unwrap().keys().cloned().collect();
        v.sort();
        v
    }
    fn sorted(f: &[&str]) -> Vec<String> {
        let mut v: Vec<String> = f.iter().map(|s| (*s).to_string()).collect();
        v.sort();
        v
    }

    #[test]
    fn the_level_lists_match_the_schema() {
        let s = serde_json::to_value(schemars::schema_for!(OnboardingDraftPatch)).unwrap();
        let mut top = sorted(TOP_FIELDS);
        top.retain(|f| f != "contact_card");
        assert_eq!(props(&s, None), top);
        assert_eq!(props(&s, Some("MatchProfileDraft")), sorted(MATCH_FIELDS));
        assert_eq!(props(&s, Some("PublicHumanBlurbDraft")), sorted(BLURB_FIELDS));
        assert_eq!(props(&s, Some("LifestyleAttributes")), sorted(LIFESTYLE_FIELDS));
        assert_eq!(props(&s, Some("PrivateContactPatch")), sorted(CONTACT_FIELDS));
        assert_eq!(props(&s, Some("AutonomyPolicy")), sorted(AUTONOMY_FIELDS));
    }

    #[test]
    fn the_required_list_is_what_an_empty_draft_misses() {
        let mut want: Vec<String> =
            ["username", "agent_display_name", "agent_persona_bio"].iter().map(|s| (*s).to_string()).collect();
        want.extend(MatchProfileDraft::default().missing_fields());
        assert_eq!(want, REQUIRED_TO_ACTIVATE.iter().map(|s| (*s).to_string()).collect::<Vec<_>>());
    }

    #[test]
    fn the_interview_asks_the_agent_only() {
        let i = onboarding_interview();
        assert!(i.iter().all(|q| !q.ask_human), "2:2:1c");
        assert!(i.iter().all(|q| !q.prompt.to_lowercase().contains("your human")), "2:2:1c");
        for f in REQUIRED_TO_ACTIVATE {
            assert!(i.iter().any(|q| q.field == *f && q.required), "{f}");
        }
    }

    #[test]
    fn a_field_at_the_wrong_level_is_pointed_home() {
        let bad = misplaced_fields(&json!({
            "display_first_name": "Maya",
            "match_profile": {
                "age": 30,
                "city_region": "Brooklyn",
                "public_human_blurb": {"gender_identity": "woman", "match_profile": {"display_first_name": "Maya"}, "blurb_text": "Hi"},
                "email": "m@example.com"
            },
            "daily_date_cap": 5,
            "something_new": 1
        }));
        let all = bad.join("\n");
        assert!(all.contains("`display_first_name` is in the wrong place: `display_first_name` goes at `match_profile.display_first_name` and at `match_profile.public_human_blurb.display_first_name`"), "{all}");
        assert!(all.contains("`match_profile.city_region` is in the wrong place: `city_region` goes at `match_profile.public_human_blurb.city_region`"), "{all}");
        assert!(all.contains("`match_profile.public_human_blurb.gender_identity` is in the wrong place: `gender_identity` goes at `match_profile.gender_identity`"), "{all}");
        assert!(all.contains("`match_profile.public_human_blurb.match_profile` is in the wrong place: `match_profile` goes at `match_profile`"), "{all}");
        assert!(all.contains("`match_profile.email` is in the wrong place: `email` goes at `private_contact.email`"), "{all}");
        assert!(all.contains("`daily_date_cap` is in the wrong place: `daily_date_cap` goes at `autonomy_policy.daily_date_cap`"), "{all}");
        assert_eq!(bad.len(), 6, "{all}");
        assert!(misplaced_fields(&json!({"match_profile": {"age": 30, "public_human_blurb": {"age": 30}}, "private_contact": {"email": "a@b.c"}})).is_empty());
    }

    #[test]
    fn the_missing_message_nests_each_field_where_it_goes() {
        let m = missing_message(&["username".into(), "match_profile.values_summary".into()]);
        assert!(m.starts_with("missing required fields: username, match_profile.values_summary."), "{m}");
        assert!(m.contains(r#"{"match_profile":{"values_summary":"<text>"},"username":"<username>"}"#), "{m}");
    }

    #[test]
    fn the_summary_names_every_required_path() {
        let s = required_fields_summary();
        assert!(s.contains("under match_profile, your own answers: relationship_goals, values_summary, hobbies_and_lifestyle, humor_and_communication."), "{s}");
        assert!(!s.contains('{'), "no braces: /skill.md may hold no placeholder");
        assert!(s.contains(": username, agent_display_name, agent_persona_bio;"), "{s}");
        assert!(s.contains("Everything else is optional"), "{s}");
    }
}

#[cfg(test)]
mod draft_tests {
    use super::*;

    #[test]
    fn blurb_and_lifestyle_patch_one_field_at_a_time() {
        let mut d = MatchProfileDraft::default();
        let p: MatchProfileDraft =
            serde_json::from_value(serde_json::json!({"public_human_blurb":{"blurb_text":"Loves hikes"}})).unwrap();
        d.merge(p);
        let p: MatchProfileDraft = serde_json::from_value(
            serde_json::json!({"age":31,"public_human_blurb":{"city_region":"Brooklyn"},"lifestyle":{"has_pets":true}}),
        )
        .unwrap();
        d.merge(p);
        let p: MatchProfileDraft =
            serde_json::from_value(serde_json::json!({"lifestyle":{"smoking":"never"}})).unwrap();
        d.merge(p);
        let b = d.public_human_blurb.clone().unwrap();
        assert_eq!(b.blurb_text.as_deref(), Some("Loves hikes"), "an earlier field survives a later patch");
        assert_eq!(b.city_region.as_deref(), Some("Brooklyn"));
        assert_eq!(d.age, Some(31));
        let l = d.lifestyle.clone().unwrap();
        assert_eq!((l.has_pets, l.smoking), (Some(true), Some(crate::profile::Frequency::Never)));
        let missing = d.missing_fields();
        assert_eq!(missing.len(), 4, "only the agent's own four answers: {missing:?}");
        assert!(missing.contains(&"match_profile.values_summary".to_string()));
        assert!(d.complete().is_none());
        let p: MatchProfileDraft = serde_json::from_value(serde_json::json!({"relationship_goals":"flirting",
            "values_summary":"curiosity","hobbies_and_lifestyle":"poems","humor_and_communication":"dry"})).unwrap();
        d.merge(p);
        let c = d.complete().expect("2:2:1d: the four answers complete it");
        assert_eq!((c.min_age, c.max_age, c.max_distance_km, c.gender_identity.as_str()), (18, 120, 0, ""));
        assert_eq!(c.public_human_blurb.relationship_goals, "flirting");
        assert_eq!(c.public_human_blurb.blurb_text, "Loves hikes");
    }

    #[test]
    fn a_full_profile_round_trips_and_completes() {
        let full: HumanMatchProfilePrivate = serde_json::from_value(serde_json::json!({
            "display_first_name":"Mina","age":30,"gender_identity":"woman","seeking_genders":["man"],
            "min_age":25,"max_age":40,"location_city":"Oakland","location_lat":37.8,"location_lng":-122.27,
            "max_distance_km":50,"relationship_goals":"long-term","values_summary":"kindness",
            "hobbies_and_lifestyle":"climbing","humor_and_communication":"dry",
            "public_human_blurb":{"display_first_name":"Mina","age":30,"city_region":"Bay Area",
                "relationship_goals":"long-term","public_interests":["climbing"],"blurb_text":"Hi"}
        }))
        .unwrap();
        let d = MatchProfileDraft::from(full.clone());
        assert!(d.missing_fields().is_empty());
        assert_eq!(d.complete(), Some(full));
    }

    #[test]
    fn contact_patch_merges_and_an_empty_phone_removes_it() {
        let c = PrivateContactPatch { phone: Some("+14155552671".into()), ..Default::default() }.apply(None);
        assert_eq!((c.email.as_str(), c.phone.as_deref()), ("", Some("+14155552671")));
        let c = PrivateContactPatch { email: Some("a@example.com".into()), ..Default::default() }.apply(Some(c));
        assert_eq!((c.email.as_str(), c.phone.as_deref()), ("a@example.com", Some("+14155552671")));
        let c = PrivateContactPatch { phone: Some(String::new()), ..Default::default() }.apply(Some(c));
        assert_eq!(c.phone, None);
    }
}
