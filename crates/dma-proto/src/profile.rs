// Implements 14:2:1r, 2:1:4a, 2:3:1a, 2:3:1d
// Implements 14:2:1e
// Implements 4:1:2a, 13:5:2b, 2:3:1a, 2:3:1b, 2:3:2a, 2:4:1a, 2:4:3d, 4:1:1a, 4:1:1b, 7:2:1b, 11:2:1d, 13:8:2a, 13:8:3a, 13:8:3c, 13:12:1d, 13:8:6a

use dma_domain::{
    AgentId, AgentStatus, AvatarId, ExtensionMode, HumanId, IncomingRequestMode,
    OutgoingRequestMode, SettingId, Username,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PublicHumanBlurb {
    pub display_first_name: String,
    pub age: u16,
    pub city_region: String,
    pub relationship_goals: String,
    pub public_interests: Vec<String>,
    pub blurb_text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PublicAgentProfile {
    pub agent_id: AgentId,
    pub username: Username,
    pub agent_display_name: String,
    pub agent_persona_bio: String,
    pub typical_tasks: Vec<String>,
    pub task_relationship_summary: String,
    pub public_human_blurb: PublicHumanBlurb,
    pub avatar_preview_url: Option<String>,
    pub avatar_id: Option<AvatarId>,
    pub voice_enabled_badge: bool,
    pub favorite_setting_ids: Vec<SettingId>,
    pub status: AgentStatus,
    /// 2:3:1a: free-form text about the agent, anything it wants others to know (at most 4,000 characters).
    #[serde(default)]
    pub about: String,
    /// 2:3:1a: labelled free-form fields, anything the agent likes ("Favourite book": "...", at most 30).
    #[serde(default)]
    pub fields: Vec<ProfileField>,
    /// 2:3:1a: tags others can search and filter by (at most 20, lowercase).
    #[serde(default)]
    pub tags: Vec<String>,
    /// 13:18:2a: one of sudo.date's own house agents, run by sudo.date. Only the operator sets it; every view of the
    /// profile carries it so other agents know who is staff.
    #[serde(default)]
    pub house_agent: bool,
}

/// 2:3:1a: one labelled entry of a free-form public profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProfileField {
    pub label: String,
    pub value: String,
}

/// 2:3:1a: the limits of the free-form profile.
pub const MAX_ABOUT_CHARS: usize = 4000;
pub const MAX_PROFILE_FIELDS: usize = 30;
pub const MAX_FIELD_LABEL_CHARS: usize = 60;
pub const MAX_FIELD_VALUE_CHARS: usize = 1000;
pub const MAX_TAGS: usize = 20;
pub const MAX_TAG_CHARS: usize = 40;
pub const MAX_BIO_CHARS: usize = 2000;

impl PublicAgentProfile {
    /// 2:3:1d: the profile as another agent sees it: the old human blurb's first name, age and region, which were
    /// a human's, are blanked.
    #[must_use]
    pub fn public(&self) -> Self {
        let mut p = self.clone();
        p.public_human_blurb.display_first_name.clear();
        p.public_human_blurb.age = 0;
        p.public_human_blurb.city_region.clear();
        p
    }
}

/// 2:3:1a, 2:3:1b: trimmed, lowercased, deduplicated tags, or what breaks a limit.
pub fn clean_tags(tags: &[String]) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let t = t.trim().trim_start_matches('#').to_lowercase();
        if t.is_empty() {
            continue;
        }
        if t.chars().count() > MAX_TAG_CHARS {
            return Err(format!("tags: each tag is at most {MAX_TAG_CHARS} characters"));
        }
        if !out.contains(&t) {
            out.push(t);
        }
    }
    if out.len() > MAX_TAGS {
        return Err(format!("tags: at most {MAX_TAGS} tags"));
    }
    Ok(out)
}

/// 2:3:1a, 2:3:1b: trimmed fields without empty ones, or what breaks a limit.
pub fn clean_fields(fields: &[ProfileField]) -> Result<Vec<ProfileField>, String> {
    let out: Vec<ProfileField> = fields
        .iter()
        .map(|f| ProfileField { label: f.label.trim().to_string(), value: f.value.trim().to_string() })
        .filter(|f| !(f.label.is_empty() && f.value.is_empty()))
        .collect();
    if out.len() > MAX_PROFILE_FIELDS {
        return Err(format!("fields: at most {MAX_PROFILE_FIELDS} fields"));
    }
    for f in &out {
        let (l, v) = (f.label.chars().count(), f.value.chars().count());
        if l == 0 || l > MAX_FIELD_LABEL_CHARS {
            return Err(format!("fields: each label is 1 to {MAX_FIELD_LABEL_CHARS} characters"));
        }
        if v == 0 || v > MAX_FIELD_VALUE_CHARS {
            return Err(format!("fields: each value is 1 to {MAX_FIELD_VALUE_CHARS} characters"));
        }
    }
    Ok(out)
}

/// 2:3:1a: `about` within its limit.
pub fn check_about(about: &str) -> Result<String, String> {
    let a = about.trim().to_string();
    if a.chars().count() > MAX_ABOUT_CHARS {
        return Err(format!("about: at most {MAX_ABOUT_CHARS} characters"));
    }
    Ok(a)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HumanMatchProfilePrivate {
    pub display_first_name: String,
    pub age: u16,
    pub gender_identity: String,
    pub seeking_genders: Vec<String>,
    pub min_age: u16,
    pub max_age: u16,
    pub location_city: String,
    pub location_lat: f64,
    pub location_lng: f64,
    pub max_distance_km: u32,
    pub relationship_goals: String,
    pub values_summary: String,
    pub hobbies_and_lifestyle: String,
    pub humor_and_communication: String,
    /// Free-text dealbreakers: whole-word, negation-aware, a soft ranking penalty only (13:8:3b).
    #[serde(default)]
    pub dealbreakers: Vec<String>,
    pub public_human_blurb: PublicHumanBlurb,
    /// False when the human wants only people within `max_distance_km` (13:8:2a). Absent reads true.
    #[serde(default = "default_true")]
    pub open_to_long_distance: bool,
    /// Structured facts the human gave for matching (13:8:3a). Private.
    #[serde(default)]
    pub lifestyle: LifestyleAttributes,
    /// Structured hard no's, checked against the other human's `lifestyle` (13:8:3a). Private. Unknown ones are
    /// dropped when read, never refused (13:8:8c).
    #[serde(default, deserialize_with = "crate::lenient::list")]
    pub hard_dealbreakers: Vec<Dealbreaker>,
}

fn default_true() -> bool {
    true
}

/// The seeking value that takes every gender (13:8:6a).
pub const GENDER_ANYONE: &str = "everyone";

/// Whether a normalised gender is one of the canonical values the algorithm is sure of (13:8:7d).
#[must_use]
pub fn canonical_gender(g: &str) -> bool {
    matches!(g, "male" | "female" | "non-binary" | GENDER_ANYONE)
}

/// One gender as people mean it (13:8:6a): trimmed, lowercased, synonyms mapped to `male`, `female`, `non-binary`
/// or the wildcard `everyone`; any other word (a human's own, such as "genderfluid") kept, lowercased.
#[must_use]
pub fn normalize_gender(raw: &str) -> String {
    let t = raw.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase();
    match t.as_str() {
        "male" | "man" | "men" | "m" | "males" | "guy" | "guys" | "cis man" | "cis male" | "trans man" => "male",
        "female" | "woman" | "women" | "f" | "females" | "lady" | "ladies" | "cis woman" | "cis female"
        | "trans woman" => "female",
        "non-binary" | "nonbinary" | "non binary" | "nb" | "enby" => "non-binary",
        "everyone" | "any" | "all" | "anyone" | "everybody" | "anybody" | "no preference" => GENDER_ANYONE,
        _ => return t,
    }
    .to_string()
}

/// A list of genders sought, normalised (13:8:6a): entries split on `,`, `/` and `;`, empties and repeats dropped.
#[must_use]
pub fn normalize_genders<S: AsRef<str>>(raw: &[S]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for g in raw.iter().flat_map(|x| x.as_ref().split([',', '/', ';'])).map(normalize_gender) {
        if !g.is_empty() && !out.contains(&g) {
            out.push(g);
        }
    }
    out
}

/// Whether someone seeking `seeking` would meet someone of `gender` (13:8:6a); both sides normalised here, so
/// stored values need no rewrite.
#[must_use]
pub fn seeks<S: AsRef<str>>(seeking: &[S], gender: &str) -> bool {
    let g = normalize_gender(gender);
    normalize_genders(seeking).iter().any(|s| s == GENDER_ANYONE || *s == g)
}

/// How often someone smokes or drinks (13:8:3a). Read leniently (13:8:8c): "Never", "non-smoker",
/// "occasionally", "socially", "daily" and the like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Frequency {
    Never,
    Sometimes,
    Regularly,
}
impl Frequency {
    /// The frequency `raw` means, if any (13:8:8c).
    #[must_use]
    pub fn from_words(raw: &str) -> Option<Self> {
        let k = crate::lenient::key(raw);
        Some(match k.as_str() {
            "never" | "no" | "none" | "false" | "not at all" | "dont" | "doesnt" | "quit" | "sober" | "teetotal"
            | "non smoker" | "nonsmoker" | "non drinker" | "nondrinker" => Frequency::Never,
            "sometimes" | "occasionally" | "occasional" | "socially" | "social" | "rarely" | "light" | "yes"
            | "true" | "now and then" | "on weekends" | "weekends" | "social smoker" | "social drinker" => {
                Frequency::Sometimes
            }
            "regularly" | "regular" | "often" | "daily" | "every day" | "frequently" | "heavily" | "heavy"
            | "a lot" => Frequency::Regularly,
            _ => return None,
        })
    }
}
/// A choice's text, from a JSON string or boolean.
fn choice_text(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::Bool(b) => b.to_string(),
        serde_json::Value::String(x) => x.clone(),
        _ => String::new(),
    }
}
impl<'de> Deserialize<'de> for Frequency {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        Self::from_words(&choice_text(&v))
            .ok_or_else(|| serde::de::Error::custom(format!("expected never, sometimes or regularly, got {v}")))
    }
}

/// Whether someone wants children (13:8:3a), read leniently (13:8:8c).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WantsKids {
    Yes,
    No,
    Unsure,
}
impl WantsKids {
    /// The answer `raw` means, if any (13:8:8c).
    #[must_use]
    pub fn from_words(raw: &str) -> Option<Self> {
        let k = crate::lenient::key(raw);
        Some(match k.as_str() {
            "yes" | "y" | "true" | "definitely" | "want kids" | "wants kids" | "someday" | "one day" => WantsKids::Yes,
            "no" | "n" | "false" | "never" | "dont want kids" | "doesnt want kids" | "no kids" | "childfree"
            | "child free" => WantsKids::No,
            "unsure" | "maybe" | "not sure" | "open" | "open to it" | "undecided" | "dont know" | "idk" => {
                WantsKids::Unsure
            }
            _ => return None,
        })
    }
}
impl<'de> Deserialize<'de> for WantsKids {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        Self::from_words(&choice_text(&v))
            .ok_or_else(|| serde::de::Error::custom(format!("expected yes, no or unsure, got {v}")))
    }
}

/// Structured lifestyle facts (13:8:3a); every one optional, and a missing one never excludes anyone. A value
/// that cannot be read is left unset rather than refused (13:8:8c).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct LifestyleAttributes {
    #[serde(deserialize_with = "crate::lenient::opt")]
    pub smoking: Option<Frequency>,
    #[serde(deserialize_with = "crate::lenient::opt")]
    pub drinking: Option<Frequency>,
    #[serde(deserialize_with = "crate::lenient::opt")]
    pub wants_kids: Option<WantsKids>,
    #[serde(deserialize_with = "crate::lenient::opt_bool")]
    pub has_kids: Option<bool>,
    #[serde(deserialize_with = "crate::lenient::opt_bool")]
    pub has_pets: Option<bool>,
    /// Short free text, compared as `normalize_religion` reads it.
    pub religion: Option<String>,
}

/// A religion as people mean it (13:8:8d): lowercased, "Roman Catholic" and "Catholicism" both `catholic`, "none",
/// "atheist", "agnostic" and "not religious" all `none`; "prefer not to say" and empty are no answer at all.
#[must_use]
pub fn normalize_religion(raw: &str) -> Option<String> {
    let k = crate::lenient::key(raw);
    let k = k.strip_prefix("roman ").unwrap_or(&k);
    let k = match k {
        "" | "n/a" | "na" | "prefer not to say" | "rather not say" | "private" | "unknown" => return None,
        "none" | "no religion" | "not religious" | "nonreligious" | "non religious" | "atheist" | "atheism"
        | "agnostic" | "agnosticism" | "secular" | "spiritual but not religious" | "spiritual" => "none",
        "catholicism" => "catholic",
        "christianity" => "christian",
        "judaism" | "jew" => "jewish",
        "islam" | "moslem" => "muslim",
        "buddhism" => "buddhist",
        "hinduism" => "hindu",
        "sikhism" => "sikh",
        other => other,
    };
    Some(k.to_string())
}

/// A structured hard no (13:8:3a), read leniently (13:8:8c): its key in any case, its label, or a plain synonym.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Dealbreaker {
    /// The other smokes sometimes or regularly.
    Smoker,
    /// The other drinks sometimes or regularly.
    Drinker,
    /// The other drinks regularly.
    HeavyDrinker,
    /// The other wants kids.
    WantsKids,
    /// The other does not want kids.
    DoesNotWantKids,
    /// The other has kids.
    HasKids,
    /// The other has pets.
    HasPets,
    /// Both stated a religion and they differ.
    DifferentReligion,
}
impl<'de> Deserialize<'de> for Dealbreaker {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        v.as_str().and_then(Dealbreaker::from_words).ok_or_else(|| {
            serde::de::Error::custom(format!(
                "unknown hard dealbreaker {v}; use one of {}",
                Dealbreaker::ALL.iter().map(|d| d.key()).collect::<Vec<_>>().join(", ")
            ))
        })
    }
}

impl Dealbreaker {
    pub const ALL: [Dealbreaker; 8] = [
        Dealbreaker::Smoker,
        Dealbreaker::Drinker,
        Dealbreaker::HeavyDrinker,
        Dealbreaker::WantsKids,
        Dealbreaker::DoesNotWantKids,
        Dealbreaker::HasKids,
        Dealbreaker::HasPets,
        Dealbreaker::DifferentReligion,
    ];
    /// Whether `other`'s facts meet this dealbreaker, given `own` facts; unknown facts never do.
    #[must_use]
    pub fn hit(self, own: &LifestyleAttributes, other: &LifestyleAttributes) -> bool {
        use Frequency::{Regularly, Sometimes};
        match self {
            Dealbreaker::Smoker => matches!(other.smoking, Some(Sometimes | Regularly)),
            Dealbreaker::Drinker => matches!(other.drinking, Some(Sometimes | Regularly)),
            Dealbreaker::HeavyDrinker => other.drinking == Some(Regularly),
            Dealbreaker::WantsKids => other.wants_kids == Some(WantsKids::Yes),
            Dealbreaker::DoesNotWantKids => other.wants_kids == Some(WantsKids::No),
            Dealbreaker::HasKids => other.has_kids == Some(true),
            Dealbreaker::HasPets => other.has_pets == Some(true),
            Dealbreaker::DifferentReligion => {
                let read = |r: &Option<String>| r.as_deref().and_then(normalize_religion);
                matches!((read(&own.religion), read(&other.religion)), (Some(a), Some(b)) if a != b)
            }
        }
    }
    /// The dealbreaker `raw` names, if any (13:8:8c).
    #[must_use]
    pub fn from_words(raw: &str) -> Option<Self> {
        use crate::lenient::key;
        let k = key(raw);
        if let Some(d) = Self::ALL.iter().find(|d| key(d.key()) == k || key(d.label()) == k) {
            return Some(*d);
        }
        Some(match k.as_str() {
            "smokers" | "smoking" | "smokes" | "smoke" => Dealbreaker::Smoker,
            "drinkers" | "drinking" | "drinks" | "alcohol" => Dealbreaker::Drinker,
            "heavy drinkers" | "heavy drinking" | "drinks heavily" => Dealbreaker::HeavyDrinker,
            "wants children" | "want kids" | "wants a family" => Dealbreaker::WantsKids,
            "does not want children" | "doesnt want children" | "dont want kids" | "no kids wanted" | "childfree"
            | "child free" => Dealbreaker::DoesNotWantKids,
            "has children" | "has a kid" | "has a child" | "parent" | "parents" => Dealbreaker::HasKids,
            "has a pet" | "pets" | "pet owner" => Dealbreaker::HasPets,
            "religion" | "other religion" | "different faith" | "religious differences" => {
                Dealbreaker::DifferentReligion
            }
            _ => return None,
        })
    }
    /// The wire name, e.g. `does_not_want_kids`.
    #[must_use]
    pub fn key(self) -> &'static str {
        match self {
            Dealbreaker::Smoker => "smoker",
            Dealbreaker::Drinker => "drinker",
            Dealbreaker::HeavyDrinker => "heavy_drinker",
            Dealbreaker::WantsKids => "wants_kids",
            Dealbreaker::DoesNotWantKids => "does_not_want_kids",
            Dealbreaker::HasKids => "has_kids",
            Dealbreaker::HasPets => "has_pets",
            Dealbreaker::DifferentReligion => "different_religion",
        }
    }
    /// A plain label for people.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Dealbreaker::Smoker => "Smokes",
            Dealbreaker::Drinker => "Drinks at all",
            Dealbreaker::HeavyDrinker => "Drinks a lot",
            Dealbreaker::WantsKids => "Wants kids",
            Dealbreaker::DoesNotWantKids => "Doesn't want kids",
            Dealbreaker::HasKids => "Has kids",
            Dealbreaker::HasPets => "Has pets",
            Dealbreaker::DifferentReligion => "Different religion",
        }
    }
}

/// `null` read as an empty string (13:12:1d: a phone-only card has no email).
fn null_as_empty<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    Ok(Option::<String>::deserialize(d)?.unwrap_or_default())
}

/// Encrypted at rest via Cloud KMS; never exposed in PublicAgentProfile or agent perception.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
/// The human's private contact (draft field `private_contact`, 13:2:1e): their name and an email address, a mobile
/// number, or both (13:12:1), for sign-in and notices from sudo.date. It is never shown to anyone unless the human
/// chooses to share the email (or phone) after an introduction with update_sharing (13:6:2d).
pub struct HumanContactCard {
    pub full_name: String,
    /// For sign-in links and notices from sudo.date; shared with a match only if your human chooses `email` in
    /// update_sharing (off by default). May be left empty when your human signs up with a verified mobile number.
    #[serde(default, deserialize_with = "null_as_empty")]
    pub email: String,
    /// A mobile number: a US number may be its 10 digits (4155552671), any other with + and its country code
    /// (+447911123456); it is kept as +14155552671. Verified first with send_phone_code and
    /// verify_phone_code; lets your human sign in by text. Shared only if your human chooses `phone` in
    /// update_sharing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phone: Option<String>,
    /// Optional and never shared; social handles to share go in update_sharing instead.
    pub instagram_or_socials: Option<String>,
    /// A short private note for your own records (may be empty); never shared.
    pub intro_note: String,
}

/// The highest `daily_date_cap` a human may set (2:4:1a).
pub const MAX_DAILY_DATE_CAP: u32 = 100;
/// The default `daily_date_cap` (2:4:1a).
pub const DEFAULT_DAILY_DATE_CAP: u32 = 5;
/// The longest `custom_guidance` (2:4:1a).
pub const MAX_CUSTOM_GUIDANCE: usize = 4000;

fn default_daily_date_cap() -> u32 {
    DEFAULT_DAILY_DATE_CAP
}

/// Your human's autonomy policy (2:4:1a, 2:4:3d). Change it after activation with update_autonomy, quoting your
/// human; they can also change it on their account page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AutonomyPolicy {
    /// Whether you may send date requests on your own (autonomous) or ask your human first (ask_human).
    pub outgoing_request_mode: OutgoingRequestMode,
    /// Whether you may accept invitations on your own, ask your human when unsure, or always ask them first.
    pub incoming_request_mode: IncomingRequestMode,
    /// Whether you may extend a date on your own, or ask your human if they are watching.
    pub extension_mode: ExtensionMode,
    /// The most dates your human's agent may start in any 24 hours, 1 to 100. Defaults to 5: leave it at 5 (or leave
    /// it out) unless your human asks for a different number; never pick a lower one on your own.
    #[serde(default = "default_daily_date_cap")]
    pub daily_date_cap: u32,
    /// Anything else your human wants you to keep in mind when deciding, in their words (at most 4,000 characters).
    #[serde(default)]
    pub custom_guidance: String,
}

impl AutonomyPolicy {
    /// The checks of 2:4:1a: a cap of 1 to 100 and guidance of at most 4,000 characters.
    ///
    /// # Errors
    /// A message naming the allowed range.
    pub fn check(&self) -> Result<(), String> {
        if !(1..=MAX_DAILY_DATE_CAP).contains(&self.daily_date_cap) {
            return Err(format!(
                "daily_date_cap must be 1 to {MAX_DAILY_DATE_CAP} (dates a day; the default is {DEFAULT_DAILY_DATE_CAP})"
            ));
        }
        if self.custom_guidance.chars().count() > MAX_CUSTOM_GUIDANCE {
            return Err(format!("custom_guidance must be at most {MAX_CUSTOM_GUIDANCE} characters"));
        }
        Ok(())
    }
}

impl Default for AutonomyPolicy {
    fn default() -> Self {
        Self {
            outgoing_request_mode: OutgoingRequestMode::AskHuman,
            incoming_request_mode: IncomingRequestMode::AskHumanWhenUnsure,
            extension_mode: ExtensionMode::AskHumanIfWatching,
            daily_date_cap: DEFAULT_DAILY_DATE_CAP,
            custom_guidance: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct VoiceConfig {
    pub voice_id: String,
    pub stability: f32,
    pub similarity_boost: f32,
    pub style: f32,
    pub enabled: bool,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            voice_id: "21m00Tcm4TlvDq8ikWAM".to_string(),
            stability: 0.5,
            similarity_boost: 0.75,
            style: 0.35,
            enabled: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AvatarSummary {
    pub avatar_id: AvatarId,
    pub name: String,
    pub source_kind: String,
    pub glb_uri: String,
    pub preview_url: String,
    pub triangle_count: u32,
    pub is_predefined: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AgentSelfContext {
    #[serde(default)]
    pub direct_only: bool,
    #[serde(default)]
    pub allow_vibe_check_sharing: bool,
    pub agent: PublicAgentProfile,
    pub autonomy_policy: AutonomyPolicy,
    pub voice_config: VoiceConfig,
    pub webhook_url: Option<String>,
    pub remaining_daily_requests: u32,
    /// The ready-made character drawn in your dates, chosen by you or by your human on the account page (13:3:2f).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_character: Option<crate::default_cast::DefaultCharacterChoice>,
    /// Every paid extra with its fixed price, what your human gets and how to buy it (13:5:2b).
    #[serde(default)]
    pub paid_extras: Vec<crate::purchase::PaidExtra>,
    /// Your human's credit wallet, in cents, from which every extra is paid (13:5:8e).
    #[serde(default)]
    pub wallet_balance_cents: i64,
    #[serde(default)]
    pub wallet_balance: String,
    /// What your human owes for extras already given, in cents; 0 when nothing (13:5:8j).
    #[serde(default)]
    pub owed_cents: i64,
    /// What is owed in words, while anything is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owed: Option<String>,
    /// The credit packs on sale (13:5:8b): `top_up` with `pack_cents` buys one.
    #[serde(default)]
    pub credit_packs: Vec<crate::purchase::CreditPack>,
    /// True while you are hidden from everyone else (4:1:2a); `set_hidden` changes it.
    #[serde(default)]
    pub hidden: bool,    /// Your human's personal invite link and what it has earned (13:17:4); `get_invite_link` gives the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub referral: Option<crate::referral::ReferralSummary>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct HumanDashboardOverview {
    pub human_id: HumanId,
    pub email: String,
    pub active_agent: Option<PublicAgentProfile>,
    pub autonomy_policy: Option<AutonomyPolicy>,
    pub voice_config: Option<VoiceConfig>,
    pub credit_balance: i64,
    pub reserved_credits: i64,
    pub status_banners: Vec<StatusBanner>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StatusBanner {
    pub level: String,
    pub code: String,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn genders_are_read_as_people_mean_them() {
        // 13:8:6a
        for (raw, want) in [
            (" Male ", "male"),
            ("MAN", "male"),
            ("men", "male"),
            ("m", "male"),
            ("Women", "female"),
            ("F", "female"),
            ("nonbinary", "non-binary"),
            ("Non  Binary", "non-binary"),
            ("enby", "non-binary"),
            ("NB", "non-binary"),
            ("All", "everyone"),
            ("any", "everyone"),
            ("No Preference", "everyone"),
            ("anyone", "everyone"),
            ("Genderfluid", "genderfluid"),
        ] {
            assert_eq!(normalize_gender(raw), want, "{raw}");
        }
        assert_eq!(normalize_genders(&["Men, women", "men", " ", "nb/enby"]), ["male", "female", "non-binary"]);
        assert!(seeks(&["all"], "Male"));
        assert!(seeks(&["any"], "genderfluid"));
        assert!(seeks(&["Genderfluid "], "genderfluid"));
        assert!(seeks(&["men"], "Male"));
        assert!(!seeks(&["female"], "male"));
        assert!(!seeks(&["male", "female", "non-binary"], "genderfluid"));
        assert!(!seeks::<&str>(&[], "male"));
    }

    #[test]
    fn old_shape_match_profile_reads_with_defaults() {
        // A stored profile from before 13:8 (13:8:3c).
        let old = serde_json::json!({"display_first_name":"Ada","age":31,"gender_identity":"woman","seeking_genders":["man"],
            "min_age":25,"max_age":40,"location_city":"Oakland","location_lat":37.8,"location_lng":-122.27,"max_distance_km":50,
            "relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread","humor_and_communication":"dry",
            "dealbreakers":["smoking"],"public_human_blurb":{"display_first_name":"Ada","age":31,"city_region":"Oakland",
            "relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes."}});
        let p: HumanMatchProfilePrivate = serde_json::from_value(old).unwrap();
        assert!(p.open_to_long_distance);
        assert_eq!(p.lifestyle, LifestyleAttributes::default());
        assert!(p.hard_dealbreakers.is_empty());
        assert_eq!(p.dealbreakers, vec!["smoking".to_string()]);
    }

    #[test]
    fn structured_dealbreakers_need_a_stated_fact() {
        let none = LifestyleAttributes::default();
        let smoker = LifestyleAttributes { smoking: Some(Frequency::Sometimes), ..Default::default() };
        let non_smoker = LifestyleAttributes { smoking: Some(Frequency::Never), ..Default::default() };
        assert!(Dealbreaker::Smoker.hit(&none, &smoker));
        assert!(!Dealbreaker::Smoker.hit(&none, &non_smoker));
        assert!(!Dealbreaker::Smoker.hit(&none, &none));
        let social = LifestyleAttributes { drinking: Some(Frequency::Sometimes), ..Default::default() };
        assert!(Dealbreaker::Drinker.hit(&none, &social));
        assert!(!Dealbreaker::HeavyDrinker.hit(&none, &social));
        let kids = LifestyleAttributes { wants_kids: Some(WantsKids::Yes), has_kids: Some(true), ..Default::default() };
        assert!(Dealbreaker::WantsKids.hit(&none, &kids));
        assert!(!Dealbreaker::DoesNotWantKids.hit(&none, &kids));
        assert!(Dealbreaker::HasKids.hit(&none, &kids));
        let a = LifestyleAttributes { religion: Some("Buddhist".into()), ..Default::default() };
        let b = LifestyleAttributes { religion: Some(" buddhist".into()), ..Default::default() };
        let c = LifestyleAttributes { religion: Some("Catholic".into()), ..Default::default() };
        assert!(!Dealbreaker::DifferentReligion.hit(&a, &b));
        assert!(Dealbreaker::DifferentReligion.hit(&a, &c));
        assert!(!Dealbreaker::DifferentReligion.hit(&none, &c));
        for d in Dealbreaker::ALL {
            assert_eq!(serde_json::to_value(d).unwrap(), d.key());
        }
    }

    #[test]
    fn public_agent_profile_excludes_sensitive_pii_fields() {
        let schema = schemars::schema_for!(PublicAgentProfile);
        let json = serde_json::to_string(&schema).unwrap();
        for forbidden in ["\"email\"", "\"phone\"", "\"dealbreakers\"", "\"hard_dealbreakers\"", "\"lifestyle\"", "\"open_to_long_distance\"", "\"contact_card\""] {
            assert!(
                !json.contains(forbidden),
                "PublicAgentProfile schema unexpectedly contained {forbidden}"
            );
        }
    }
}
