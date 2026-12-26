// Implements 13:9:5c, 13:9:1b, 13:9:1c, 13:9:1d, 13:9:1e, 13:9:2a, 13:9:2b, 13:9:3a, 13:9:3b, 13:3:4a, 13:3:4b, 13:9:3c, 13:9:3d, 13:9:3e, 13:9:6a, 13:9:7b —
// any ElevenLabs library voice, premium voices, and a human's own cloned voice, with consent.
use crate::store::{LimitsRecord, StoreExt, TxExt, UploadSlot, VoiceCloneRecord};
use crate::*;
use async_trait::async_trait;
use base64::Engine;

/// A library voice costing more than three standard voices is not offered (13:9:1b, 13:9:2a).
pub const MAX_VOICE_RATE: f64 = 3.0;
pub const MAX_SAMPLES: usize = 5;
pub const MAX_SAMPLE_BYTES: usize = 10 * 1024 * 1024;
/// All samples together, so the base64 request stays under the 16 MB body limit (13:3:1c).
pub const MAX_TOTAL_BYTES: usize = 11 * 1024 * 1024;
pub const MIN_SAMPLE_SECONDS: f64 = 5.0;
pub const MIN_TOTAL_SECONDS: f64 = 30.0;
pub const MAX_TOTAL_SECONDS: f64 = 300.0;
pub const CLONES_PER_DAY: usize = 3;
/// The account page's checkbox; stored as the consent quote (13:9:3a).
pub const SITE_CLONE_ATTESTATION: &str = "This is my own voice, and I want sudo.date to make a copy of it with our voice partner, ElevenLabs, for my dates.";
/// `pending_deletions` names for provider voices (13:9:3c): an opaque id, no personal data.
pub const PROVIDER_VOICE_PREFIX: &str = "elevenlabs-voice/";
pub const SLOTS_FULL: &str = "voice_slots_full: Voice copies are full right now; pick a voice from the library instead";
pub const NOT_YOUR_VOICE: &str = "These recordings match a voice that is not yours, so we can't copy it. Only your own voice can be copied.";
/// The provider answered `quota_exceeded` (13:10:1c).
pub const QUOTA: &str = "the voice provider's credits are used up; try again later";
pub const NO_LIBRARY: &str = "the voice library isn't available right now";
/// The provider answered 429 (13:9:1b).
pub const BUSY: &str = "the voice library is busy; try again in a moment";
/// The last page a search may ask for (13:9:1b); pages past the end of the library are empty.
pub const MAX_PAGE: u32 = 10_000;
/// Implements 13:9:4a: the voice step appended to `start_onboarding`'s `next_steps`, with the prices of 13:9:2b and 13:9:3e.
pub fn onboarding_voice_step(p: &crate::purchases::Prices) -> String {
    let (premium, own) = price_words(p);
    format!(" Then pick how you sound in voiced date videos. Our voices come from ElevenLabs: decide how you'd like to sound, call search_voices with matching filters and try a few preview_url samples; save your pick with choose_voice. Most voices are free; voices marked premium cost {premium}, one time per voice (buy premium_voice first, from the wallet's credit). Or offer to use your human's own voice, which costs {own}, one time: {}clone_my_voice with 1 to 2 minutes of their clear speech and their own words saying it is their voice. Before they record, give them the voice recording script to read aloud, with its tips (recording_script and recording_tips in get_my_voice, or the Voice recording script in /skill.md).",
        "buy voice_clone from the wallet's credit, and once it is paid call ")
}
/// 13:9:2b, 13:9:3e: the two voice prices in words, from configuration.
pub fn price_words(p: &crate::purchases::Prices) -> (String, String) {
    (p.words(p.premium_voice_cents), p.words(p.voice_clone_cents))
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LibraryQuery {
    pub query: Option<String>,
    pub gender: Option<String>,
    pub age: Option<String>,
    pub accent: Option<String>,
    pub language: Option<String>,
    pub use_case: Option<String>,
    pub include_premium: bool,
    pub page: u32,
    pub page_size: u32,
}
impl LibraryQuery {
    fn blank(&self) -> bool {
        [&self.query, &self.gender, &self.age, &self.accent, &self.language, &self.use_case]
            .iter()
            .all(|f| f.is_none())
    }
}

/// A voice as the provider describes it.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LibraryVoice {
    pub voice_id: String,
    #[serde(default)]
    pub public_owner_id: String,
    pub name: String,
    #[serde(default)]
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
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub preview_url: Option<String>,
    #[serde(default)]
    pub rate: Option<f64>,
    #[serde(default)]
    pub fiat_rate: Option<f64>,
    #[serde(default)]
    pub notice_period: Option<u32>,
}

/// Implements 13:9:2a: premium means a custom rate, the one property that changes what a voice costs us.
#[must_use]
pub fn is_premium(v: &LibraryVoice) -> bool {
    v.rate.is_some_and(|r| r > 1.0) || v.fiat_rate.is_some()
}
/// Implements 13:9:1b: famous voices and voices dearer than `MAX_VOICE_RATE` are never offered.
#[must_use]
pub fn offered(v: &LibraryVoice) -> bool {
    v.category != "famous" && v.rate.is_none_or(|r| r <= MAX_VOICE_RATE)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct LibraryPage {
    pub voices: Vec<LibraryVoice>,
    pub has_more: bool,
    /// The provider's count of voices matching the filters (13:9:1b).
    pub total: Option<u64>,
}
#[derive(Clone)]
pub struct CloneSample {
    pub bytes: Vec<u8>,
    pub filename: String,
    pub media_type: &'static str,
}
#[derive(Clone, Debug, PartialEq)]
pub struct CloneOutcome {
    pub voice_id: String,
    pub requires_verification: bool,
    pub library_voice_match: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoiceSlots {
    pub used: u32,
    pub limit: u32,
    /// Characters used this billing period and the plan's limit (13:10:1c).
    pub characters_used: u64,
    pub character_limit: u64,
}

/// The provider's voice library (13:9:6a): searching, cloning and deleting voices.
#[async_trait]
pub trait VoiceLibrary: Send + Sync {
    async fn search(&self, q: &LibraryQuery) -> Result<LibraryPage>;
    /// The provider's own default voices (13:9:1b).
    async fn premade(&self) -> Result<Vec<LibraryVoice>>;
    /// The library voice `voice_id` shared by `public_owner_id`, if it is still in the library.
    async fn find(&self, public_owner_id: &str, voice_id: &str) -> Result<Option<LibraryVoice>>;
    /// A voice the account can use directly (a starter voice), for its name and sample.
    async fn voice(&self, voice_id: &str) -> Result<Option<LibraryVoice>>;
    async fn slots(&self) -> Result<VoiceSlots>;
    async fn clone_voice(&self, name: &str, description: &str, samples: &[CloneSample]) -> Result<CloneOutcome>;
    /// Deletes a cloned voice; a voice already gone counts as deleted.
    async fn delete_voice(&self, voice_id: &str) -> Result<()>;
    /// One line spoken in `voice_id` as MP3, through the call dates use (13:9:5c, 13:14:1h).
    async fn speak(&self, voice_id: &str, text: &str) -> Result<Vec<u8>>;
}

fn provider_error(status: reqwest::StatusCode, body: &str) -> ApiError {
    // ElevenLabs answers spent credits with 401 `quota_exceeded`, so this is read first (13:10:1c).
    if body.contains("quota_exceeded") {
        tracing::error!(status = status.as_u16(), "the voice provider's credits are used up");
        return ApiError::unavailable(QUOTA);
    }
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        tracing::error!(status = status.as_u16(), "the voice provider key lacks a permission (13:9:6a)");
        return ApiError::unavailable(NO_LIBRARY);
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        tracing::warn!("the voice provider asked us to slow down");
        return ApiError::unavailable(BUSY);
    }
    if body.contains("voice_limit") || body.contains("voice_slots") {
        return ApiError::unavailable(SLOTS_FULL);
    }
    tracing::warn!(status = status.as_u16(), "the voice provider refused a request");
    ApiError::unavailable("the voice provider refused the request; try again later")
}

/// ElevenLabs (13:9:1b, 13:9:3a): `base` is `https://api.elevenlabs.io` except in tests.
pub struct ElevenLabsVoiceLibrary {
    client: reqwest::Client,
    key: String,
    base: String,
}
impl ElevenLabsVoiceLibrary {
    pub fn new(key: String) -> Result<Self> {
        Self::with_base(key, "https://api.elevenlabs.io")
    }
    pub fn with_base(key: String, base: &str) -> Result<Self> {
        if key.is_empty() {
            return Err(ApiError::unavailable(NO_LIBRARY));
        }
        Ok(Self {
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(90))
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .map_err(|_| ApiError::internal())?,
            key,
            base: base.trim_end_matches('/').to_string(),
        })
    }
    async fn get_json(&self, path: &str, query: &[(&str, String)]) -> Result<Option<Value>> {
        let send = || async {
            self.client
                .get(format!("{}{path}", self.base))
                .query(query)
                .header("xi-api-key", &self.key)
                .send()
                .await
                .map_err(|_| ApiError::unavailable("the voice provider could not be reached"))
        };
        let mut r = send().await?;
        // Deep library pages are throttled; one retry after a short pause usually gets through (13:9:5b).
        if r.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
            r = send().await?;
        }
        let status = r.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let body = r.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(provider_error(status, &body));
        }
        serde_json::from_str(&body)
            .map(Some)
            .map_err(|_| ApiError::unavailable("the voice provider sent an unreadable answer"))
    }
}
fn shared_voices(v: &Value) -> Vec<LibraryVoice> {
    v["voices"]
        .as_array()
        .map(|a| a.iter().filter_map(|x| serde_json::from_value(x.clone()).ok()).collect())
        .unwrap_or_default()
}
#[async_trait]
impl VoiceLibrary for ElevenLabsVoiceLibrary {
    async fn search(&self, q: &LibraryQuery) -> Result<LibraryPage> {
        let mut params: Vec<(&str, String)> = vec![
            ("page_size", q.page_size.to_string()),
            ("page", q.page.to_string()),
        ];
        for (k, v) in [
            ("search", &q.query),
            ("gender", &q.gender),
            ("age", &q.age),
            ("accent", &q.accent),
            ("language", &q.language),
            ("use_cases", &q.use_case),
        ] {
            if let Some(v) = v {
                params.push((k, v.clone()));
            }
        }
        if !q.include_premium {
            params.push(("include_custom_rates", "false".into()));
        }
        let v = self.get_json("/v1/shared-voices", &params).await?.unwrap_or_default();
        Ok(LibraryPage {
            voices: shared_voices(&v),
            has_more: v["has_more"].as_bool().unwrap_or(false),
            total: v["total_count"].as_u64(),
        })
    }
    async fn premade(&self) -> Result<Vec<LibraryVoice>> {
        let params = [("voice_type", "default".to_string()), ("page_size", "100".to_string())];
        let v = self.get_json("/v2/voices", &params).await?.unwrap_or_default();
        let label = |x: &Value, k: &str| x["labels"][k].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        Ok(v["voices"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|x| {
                        Some(LibraryVoice {
                            voice_id: x["voice_id"].as_str()?.into(),
                            name: x["name"].as_str()?.into(),
                            description: x["description"].as_str().unwrap_or_default().into(),
                            gender: label(x, "gender"),
                            age: label(x, "age"),
                            accent: label(x, "accent"),
                            language: label(x, "language"),
                            use_case: label(x, "use_case"),
                            category: x["category"].as_str().unwrap_or("premade").into(),
                            preview_url: x["preview_url"].as_str().map(str::to_owned),
                            ..Default::default()
                        })
                    })
                    .collect()
            })
            .unwrap_or_default())
    }
    async fn find(&self, public_owner_id: &str, voice_id: &str) -> Result<Option<LibraryVoice>> {
        for page in 0..3u32 {
            let params = [
                ("owner_id", public_owner_id.to_string()),
                ("page_size", "100".to_string()),
                ("page", page.to_string()),
            ];
            let Some(v) = self.get_json("/v1/shared-voices", &params).await? else {
                return Ok(None);
            };
            if let Some(found) = shared_voices(&v).into_iter().find(|x| x.voice_id == voice_id) {
                return Ok(Some(found));
            }
            if !v["has_more"].as_bool().unwrap_or(false) {
                break;
            }
        }
        Ok(None)
    }
    async fn voice(&self, voice_id: &str) -> Result<Option<LibraryVoice>> {
        let Some(v) = self.get_json(&format!("/v1/voices/{voice_id}"), &[]).await? else {
            return Ok(None);
        };
        Ok(Some(LibraryVoice {
            voice_id: voice_id.into(),
            name: v["name"].as_str().unwrap_or_default().into(),
            description: v["description"].as_str().unwrap_or_default().into(),
            category: v["category"].as_str().unwrap_or_default().into(),
            preview_url: v["preview_url"].as_str().map(str::to_owned),
            ..Default::default()
        }))
    }
    async fn slots(&self) -> Result<VoiceSlots> {
        let v = self
            .get_json("/v1/user/subscription", &[])
            .await?
            .ok_or_else(|| ApiError::unavailable(NO_LIBRARY))?;
        Ok(VoiceSlots {
            used: v["voice_slots_used"].as_u64().unwrap_or(0) as u32,
            limit: v["voice_limit"].as_u64().unwrap_or(0) as u32,
            characters_used: v["character_count"].as_u64().unwrap_or(0),
            character_limit: v["character_limit"].as_u64().unwrap_or(0),
        })
    }
    async fn clone_voice(&self, name: &str, description: &str, samples: &[CloneSample]) -> Result<CloneOutcome> {
        let mut form = reqwest::multipart::Form::new()
            .text("name", name.to_string())
            .text("description", description.to_string())
            .text("remove_background_noise", "false");
        for s in samples {
            let part = reqwest::multipart::Part::bytes(s.bytes.clone())
                .file_name(s.filename.clone())
                .mime_str(s.media_type)
                .map_err(|_| ApiError::internal())?;
            form = form.part("files", part);
        }
        let r = self
            .client
            .post(format!("{}/v1/voices/add", self.base))
            .header("xi-api-key", &self.key)
            .multipart(form)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("the voice provider could not be reached"))?;
        let status = r.status();
        let body = r.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(provider_error(status, &body));
        }
        let v: Value = serde_json::from_str(&body)
            .map_err(|_| ApiError::unavailable("the voice provider sent an unreadable answer"))?;
        let voice_id = v["voice_id"]
            .as_str()
            .filter(|id| valid_voice_id(id))
            .ok_or_else(|| ApiError::unavailable("the voice provider sent no voice"))?;
        Ok(CloneOutcome {
            voice_id: voice_id.into(),
            requires_verification: v["requires_verification"].as_bool().unwrap_or(false),
            library_voice_match: !v["library_voice_match"].is_null() && v.get("library_voice_match").is_some(),
        })
    }
    async fn delete_voice(&self, voice_id: &str) -> Result<()> {
        let r = self
            .client
            .delete(format!("{}/v1/voices/{voice_id}", self.base))
            .header("xi-api-key", &self.key)
            .send()
            .await
            .map_err(|_| ApiError::unavailable("the voice provider could not be reached"))?;
        let status = r.status();
        if status.is_success() || status == reqwest::StatusCode::NOT_FOUND {
            return Ok(());
        }
        let body = r.text().await.unwrap_or_default();
        Err(provider_error(status, &body))
    }
    async fn speak(&self, voice_id: &str, text: &str) -> Result<Vec<u8>> {
        if !valid_voice_id(voice_id) {
            return Err(ApiError::bad("not a voice id"));
        }
        let r = self
            .client
            .post(format!("{}/v1/text-to-speech/{voice_id}", self.base))
            .query(&[("output_format", TTS_FORMAT)])
            .header("xi-api-key", &self.key)
            .json(&serde_json::json!({
                "text": text,
                "model_id": TTS_MODEL,
                "voice_settings": {"stability": TTS_STABILITY},
            }))
            .send()
            .await
            .map_err(|_| ApiError::unavailable("the voice provider could not be reached"))?;
        let status = r.status();
        if !status.is_success() {
            let body = r.text().await.unwrap_or_default();
            return Err(provider_error(status, &body));
        }
        let audio = r.bytes().await.map_err(|_| ApiError::unavailable("the voice provider could not be reached"))?;
        if audio.is_empty() || audio.len() > 2 * 1024 * 1024 {
            return Err(ApiError::unavailable("the voice provider sent an unreadable answer"));
        }
        Ok(audio.to_vec())
    }
}

/// Development and tests (13:9:6a): a small fixed library, clones kept in memory. A sample containing the bytes
/// `NOT-MY-VOICE` is answered as matching a protected library voice.
pub struct MockVoiceLibrary {
    pub state: std::sync::Mutex<MockLibraryState>,
}
#[derive(Default)]
pub struct MockLibraryState {
    pub clones: Vec<String>,
    pub deleted: Vec<String>,
    pub slot_limit: u32,
    /// Slots used by voices outside this mock's clones.
    pub other_slots: u32,
    pub fail_deletes: bool,
    pub searches: Vec<LibraryQuery>,
    /// The plan's characters (13:10:1c).
    pub characters_used: u64,
    pub character_limit: u64,
    /// When set, every search answers this error, as the provider would (13:10:1c).
    pub search_error: Option<&'static str>,
    /// Voices a sample was spoken in, one entry per paid call (13:9:5c).
    pub spoken: Vec<String>,
    pub fail_speak: bool,
}
impl Default for MockVoiceLibrary {
    fn default() -> Self {
        Self { state: std::sync::Mutex::new(MockLibraryState { slot_limit: 30, ..Default::default() }) }
    }
}
impl MockVoiceLibrary {
    pub fn lock(&self) -> std::sync::MutexGuard<'_, MockLibraryState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
    #[must_use]
    pub fn catalog() -> Vec<LibraryVoice> {
        let v = |id: &str, name: &str, d: &str, g: &str, age: &str, accent: &str, rate: Option<f64>, fiat: Option<f64>, cat: &str| LibraryVoice {
            voice_id: id.into(),
            public_owner_id: format!("owner-{id}"),
            name: name.into(),
            description: d.into(),
            gender: Some(g.into()),
            age: Some(age.into()),
            accent: Some(accent.into()),
            language: Some("en".into()),
            use_case: Some("conversational".into()),
            category: cat.into(),
            preview_url: Some(format!("https://example.com/voice-previews/{id}.mp3")),
            rate,
            fiat_rate: fiat,
            notice_period: Some(365),
        };
        vec![
            v("libWarmScot01", "Isla", "Warm, gentle Scottish woman with a smile in her voice", "female", "young", "scottish", None, None, "professional"),
            v("libDeepBari02", "Marcus", "Deep, calm baritone, late-night radio", "male", "middle_aged", "american", Some(1.0), None, "high_quality"),
            v("libBrightUk03", "Poppy", "Bright and cheeky London voice, quick to laugh", "female", "young", "british", Some(2.0), None, "professional"),
            v("libVelvetFr04", "Julien", "Soft velvet French accent, slow and romantic", "male", "middle_aged", "french", None, Some(0.06), "professional"),
            v("libFamous05", "A Famous Star", "Sounds exactly like a film star", "male", "old", "american", None, None, "famous"),
            v("libPricey06", "Opal", "Luxurious and very expensive", "female", "old", "british", Some(5.0), None, "professional"),
        ]
    }
    /// The provider's default voices in the mock: one is also a starter voice (Rachel).
    #[must_use]
    pub fn premade_catalog() -> Vec<LibraryVoice> {
        let v = |id: &str, name: &str, d: &str, g: &str, accent: &str| LibraryVoice {
            voice_id: id.into(),
            name: name.into(),
            description: d.into(),
            gender: Some(g.into()),
            age: Some("middle_aged".into()),
            accent: Some(accent.into()),
            language: Some("en".into()),
            use_case: Some("conversational".into()),
            category: "premade".into(),
            preview_url: Some(format!("https://example.com/voice-previews/{id}.mp3")),
            ..Default::default()
        };
        vec![
            v("21m00Tcm4TlvDq8ikWAM", "Rachel", "Calm and clear", "female", "american"),
            v("premadeBella01", "Bella", "Professional, bright, warm", "female", "american"),
            v("premadeRoger02", "Roger", "Laid-back, casual, resonant", "male", "american"),
        ]
    }
}
fn mock_matches(v: &LibraryVoice, q: &LibraryQuery) -> bool {
    let eq = |f: &Option<String>, want: &Option<String>| want.as_ref().is_none_or(|w| f.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(w)));
    eq(&v.gender, &q.gender)
        && eq(&v.age, &q.age)
        && eq(&v.accent, &q.accent)
        && eq(&v.language, &q.language)
        && eq(&v.use_case, &q.use_case)
        && (q.include_premium || !is_premium(v))
        && q.query.as_ref().is_none_or(|t| {
            let hay = format!("{} {}", v.name, v.description).to_lowercase();
            t.to_lowercase().split_whitespace().any(|w| hay.contains(w))
        })
}
#[async_trait]
impl VoiceLibrary for MockVoiceLibrary {
    async fn search(&self, q: &LibraryQuery) -> Result<LibraryPage> {
        self.lock().searches.push(q.clone());
        if let Some(e) = self.lock().search_error {
            return Err(ApiError::unavailable(e));
        }
        let all: Vec<_> = Self::catalog().into_iter().filter(|v| mock_matches(v, q)).collect();
        let start = (q.page * q.page_size) as usize;
        let end = (start + q.page_size as usize).min(all.len());
        Ok(LibraryPage {
            voices: all.get(start..end).map(<[_]>::to_vec).unwrap_or_default(),
            has_more: end < all.len(),
            total: Some(all.len() as u64),
        })
    }
    async fn premade(&self) -> Result<Vec<LibraryVoice>> {
        Ok(Self::premade_catalog())
    }
    async fn find(&self, public_owner_id: &str, voice_id: &str) -> Result<Option<LibraryVoice>> {
        Ok(Self::catalog().into_iter().find(|v| v.voice_id == voice_id && v.public_owner_id == public_owner_id))
    }
    async fn voice(&self, voice_id: &str) -> Result<Option<LibraryVoice>> {
        Ok(Some(LibraryVoice {
            voice_id: voice_id.into(),
            preview_url: Some(format!("https://example.com/voice-previews/{voice_id}.mp3")),
            category: "premade".into(),
            ..Default::default()
        }))
    }
    async fn slots(&self) -> Result<VoiceSlots> {
        let s = self.lock();
        Ok(VoiceSlots { used: s.other_slots + s.clones.len() as u32, limit: s.slot_limit, characters_used: s.characters_used, character_limit: s.character_limit })
    }
    async fn clone_voice(&self, _: &str, _: &str, samples: &[CloneSample]) -> Result<CloneOutcome> {
        let mut s = self.lock();
        if s.other_slots + s.clones.len() as u32 >= s.slot_limit {
            return Err(ApiError::unavailable(SLOTS_FULL));
        }
        let id = format!("clone{}", uuid::Uuid::new_v4().simple());
        s.clones.push(id.clone());
        let theirs = samples.iter().any(|x| x.bytes.windows(12).any(|w| w == b"NOT-MY-VOICE"));
        Ok(CloneOutcome { voice_id: id, requires_verification: theirs, library_voice_match: theirs })
    }
    async fn delete_voice(&self, voice_id: &str) -> Result<()> {
        let mut s = self.lock();
        if s.fail_deletes {
            return Err(ApiError::unavailable("the voice provider could not be reached"));
        }
        s.clones.retain(|c| c != voice_id);
        s.deleted.push(voice_id.into());
        Ok(())
    }
    async fn speak(&self, voice_id: &str, _text: &str) -> Result<Vec<u8>> {
        let mut s = self.lock();
        s.spoken.push(voice_id.into());
        if s.fail_speak {
            return Err(ApiError::unavailable("the voice provider could not be reached"));
        }
        Ok(format!("ID3 mock sample in {voice_id}").into_bytes())
    }
}

/// Provider voice ids are short ASCII letters and digits.
#[must_use]
pub fn valid_voice_id(id: &str) -> bool {
    (8..=64).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Implements 13:9:1e: starter voice ids that were listed wrongly (unknown to ElevenLabs), with the voice they meant.
pub const LEGACY_STARTER_IDS: [(&str, &str); 2] = [
    ("EXAVITQu4vr4xnJGR5UB", "EXAVITQu4vr4xnSDxMaL"), // Sarah
    ("TX3LPaxmHKxFdv7VbQCU", "TX3LPaxmHKxFdv7VOQHJ"), // Liam
];
/// The voice id to use for `id`: itself, or the starter voice an old wrong id meant (13:9:1e).
#[must_use]
pub fn current_voice_id(id: &str) -> &str {
    LEGACY_STARTER_IDS.iter().find(|(old, _)| *old == id).map_or(id, |(_, new)| new)
}

// ---------------------------------------------------------------- recordings (13:9:3a)

/// MP3, WAV, FLAC, OGG or M4A by magic bytes.
#[must_use]
pub fn sniff_audio(b: &[u8]) -> Option<&'static str> {
    if b.starts_with(b"ID3") || (b.len() > 1 && b[0] == 0xFF && b[1] & 0xE0 == 0xE0) {
        Some("audio/mpeg")
    } else if b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WAVE" {
        Some("audio/wav")
    } else if b.starts_with(b"fLaC") {
        Some("audio/flac")
    } else if b.starts_with(b"OggS") {
        Some("audio/ogg")
    } else if b.len() >= 12 && &b[4..8] == b"ftyp" {
        Some("audio/mp4")
    } else {
        None
    }
}

/// The length of a recording in seconds, from its stream (13:9:3a); `None` when it cannot be read.
#[must_use]
pub fn audio_seconds(bytes: &[u8], media_type: &str) -> Option<f64> {
    use symphonia::core::{formats::FormatOptions, io::MediaSourceStream, meta::MetadataOptions, probe::Hint};
    let cursor = std::io::Cursor::new(bytes.to_vec());
    let mss = MediaSourceStream::new(Box::new(cursor), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(match media_type {
        "audio/mpeg" => "mp3",
        "audio/wav" => "wav",
        "audio/flac" => "flac",
        "audio/ogg" => "ogg",
        _ => "m4a",
    });
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .ok()?;
    let mut format = probed.format;
    let track = format.default_track()?.clone();
    let rate = track.codec_params.sample_rate? as f64;
    if let Some(n) = track.codec_params.n_frames
        && n > 0
    {
        return Some(n as f64 / rate);
    }
    // No frame count in the header (a plain MP3, say): add up the packets' durations.
    let mut frames = 0u64;
    let mut packets = 0u32;
    while let Ok(p) = format.next_packet() {
        if p.track_id() == track.id {
            frames += p.dur;
            packets += 1;
        }
        if packets > 200_000 {
            break;
        }
    }
    (frames > 0).then(|| frames as f64 / rate)
}

/// Decodes and checks the recordings: count, format, size and length (13:9:3a). Returns them with the total
/// length in seconds.
pub fn check_samples(samples: &[VoiceSample]) -> Result<(Vec<CloneSample>, f64)> {
    if samples.is_empty() || samples.len() > MAX_SAMPLES {
        return Err(ApiError::bad(format!("send 1 to {MAX_SAMPLES} recordings")));
    }
    let mut out = Vec::new();
    let mut total_bytes = 0usize;
    let mut total_seconds = 0.0;
    for (i, s) in samples.iter().enumerate() {
        let n = i + 1;
        if s.audio_base64.len() > MAX_SAMPLE_BYTES / 3 * 4 + 8 {
            return Err(ApiError::bad(format!("recording {n} is over 10 MB")));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(s.audio_base64.trim())
            .map_err(|_| ApiError::bad(format!("recording {n} is not valid base64")))?;
        if bytes.len() > MAX_SAMPLE_BYTES {
            return Err(ApiError::bad(format!("recording {n} is over 10 MB")));
        }
        total_bytes += bytes.len();
        if total_bytes > MAX_TOTAL_BYTES {
            return Err(ApiError::bad("the recordings are over 11 MB together"));
        }
        let media_type = sniff_audio(&bytes)
            .ok_or_else(|| ApiError::bad(format!("recording {n} must be MP3, WAV, FLAC, OGG or M4A")))?;
        let seconds = audio_seconds(&bytes, media_type)
            .ok_or_else(|| ApiError::bad(format!("recording {n} could not be read as audio")))?;
        if seconds < MIN_SAMPLE_SECONDS {
            return Err(ApiError::bad(format!("recording {n} is shorter than 5 seconds")));
        }
        total_seconds += seconds;
        let ext = match media_type {
            "audio/mpeg" => "mp3",
            "audio/wav" => "wav",
            "audio/flac" => "flac",
            "audio/ogg" => "ogg",
            _ => "m4a",
        };
        out.push(CloneSample { bytes, filename: format!("sample-{n}.{ext}"), media_type });
    }
    if total_seconds < MIN_TOTAL_SECONDS {
        return Err(ApiError::bad("send at least 30 seconds of speech in all (1 to 2 minutes is best)"));
    }
    if total_seconds > MAX_TOTAL_SECONDS {
        return Err(ApiError::bad("send at most 5 minutes of speech in all"));
    }
    Ok((out, total_seconds))
}

// ---------------------------------------------------------------- the current voice (13:9:1c)

fn previews() -> &'static std::sync::Mutex<HashMap<String, Option<String>>> {
    static P: std::sync::OnceLock<std::sync::Mutex<HashMap<String, Option<String>>>> = std::sync::OnceLock::new();
    P.get_or_init(Default::default)
}
/// The provider's default voices, kept for an hour (13:9:1b); an empty list when they cannot be read.
async fn premade_voices(s: &AppState) -> Vec<LibraryVoice> {
    type Cached = Option<(std::time::Instant, Vec<LibraryVoice>)>;
    static P: std::sync::OnceLock<std::sync::Mutex<Cached>> = std::sync::OnceLock::new();
    let cell = P.get_or_init(Default::default);
    if let Some((at, list)) = cell.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && at.elapsed() < std::time::Duration::from_secs(3600)
    {
        return list.clone();
    }
    let Some(lib) = s.voice_library.clone() else {
        return Vec::new();
    };
    match lib.premade().await {
        Ok(list) => {
            *cell.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), list.clone()));
            list
        }
        Err(_) => Vec::new(),
    }
}
fn premade_option(v: LibraryVoice) -> VoiceOption {
    VoiceOption {
        source: VoiceSource::Premade,
        public_owner_id: None,
        ..library_option(v, &[])
    }
}
/// Whether a default voice matches the search's filters by its labels and the query by name or description.
fn premade_matches(v: &LibraryVoice, q: &LibraryQuery) -> bool {
    let eq = |f: &Option<String>, want: &Option<String>| want.as_ref().is_none_or(|w| f.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(w)));
    eq(&v.gender, &q.gender)
        && eq(&v.age, &q.age)
        && eq(&v.accent, &q.accent)
        && eq(&v.language, &q.language)
        && eq(&v.use_case, &q.use_case)
        && q.query.as_ref().is_none_or(|t| {
            let hay = format!("{} {}", v.name, v.description).to_lowercase();
            t.to_lowercase().split_whitespace().any(|w| hay.contains(w))
        })
}

/// A starter voice's sample, looked up once per server (13:9:1b).
async fn starter_preview(s: &AppState, voice_id: &str) -> Option<String> {
    if let Some(p) = previews().lock().unwrap_or_else(|e| e.into_inner()).get(voice_id) {
        return p.clone();
    }
    let lib = s.voice_library.clone()?;
    let found = match lib.voice(voice_id).await {
        // 13:9:1e: a starter voice the provider does not know would silently fall back on every date.
        Ok(None) => {
            tracing::error!(voice_id, "VOICE MISSING: starter voice is not on the ElevenLabs key; dates in it fall back to the cast voice");
            None
        }
        Ok(v) => v.and_then(|v| v.preview_url),
        Err(_) => return None, // not cached, so a later call can try again
    };
    previews().lock().unwrap_or_else(|e| e.into_inner()).insert(voice_id.into(), found.clone());
    found
}
async fn starter_option(s: &AppState, c: &VoiceChoice) -> VoiceOption {
    VoiceOption {
        voice_id: c.voice_id.clone(),
        public_owner_id: None,
        name: c.name.clone(),
        description: c.description.clone(),
        gender: None,
        age: None,
        accent: None,
        language: Some("en".into()),
        use_case: Some("conversational".into()),
        preview_url: starter_preview(s, &c.voice_id).await,
        premium: false,
        rate_multiplier: None,
        notice_period_days: None,
        source: VoiceSource::Starter,
        owned: false,
    }
}
fn library_option(v: LibraryVoice, owned: &[String]) -> VoiceOption {
    let premium = is_premium(&v);
    VoiceOption {
        owned: premium && owned.contains(&v.voice_id),
        rate_multiplier: v.rate.filter(|r| (*r - 1.0).abs() > f64::EPSILON),
        notice_period_days: v.notice_period,
        source: VoiceSource::Library,
        premium,
        voice_id: v.voice_id,
        public_owner_id: Some(v.public_owner_id),
        name: v.name,
        description: v.description,
        gender: v.gender,
        age: v.age,
        accent: v.accent,
        language: v.language,
        use_case: v.use_case,
        preview_url: v.preview_url,
    }
}
fn clone_option(voice_id: &str) -> VoiceOption {
    VoiceOption {
        voice_id: voice_id.into(),
        public_owner_id: None,
        name: "Your own voice".into(),
        description: "The copy of your own voice".into(),
        gender: None,
        age: None,
        accent: None,
        language: None,
        use_case: None,
        preview_url: None,
        premium: false,
        rate_multiplier: None,
        notice_period_days: None,
        source: VoiceSource::Clone,
        owned: false,
    }
}
fn current_of(o: &VoiceOption) -> CurrentVoice {
    CurrentVoice {
        voice_id: o.voice_id.clone(),
        name: o.name.clone(),
        source: o.source,
        premium: o.premium,
        preview_url: o.preview_url.clone(),
    }
}

/// The voice the agent speaks in now.
pub async fn current_voice(s: &AppState, r: &store::AgentRecord) -> CurrentVoice {
    if let Some(c) = &r.voice_choice
        && c.voice_id == r.voice.voice_id
    {
        let mut c = c.clone();
        if c.source == VoiceSource::Starter && c.preview_url.is_none() {
            c.preview_url = starter_preview(s, &c.voice_id).await;
        }
        return c;
    }
    match crate::site::voice_catalog().into_iter().find(|c| c.voice_id == current_voice_id(&r.voice.voice_id)) {
        Some(c) => current_of(&starter_option(s, &c).await),
        None => CurrentVoice {
            voice_id: r.voice.voice_id.clone(),
            name: "Your chosen voice".into(),
            source: VoiceSource::Library,
            premium: false,
            preview_url: None,
        },
    }
}

/// The voice a render job should use for this agent (13:9:1d): only a voice that was actually chosen.
#[must_use]
pub fn chosen_voice_id(r: &store::AgentRecord) -> Option<String> {
    (r.voice_choice.is_some() || r.voice.voice_id != VoiceConfig::default().voice_id)
        .then(|| current_voice_id(&r.voice.voice_id).to_string())
        .filter(|id| valid_voice_id(id))
}

async fn owned_premium(s: &AppState, a: AgentId) -> Result<Vec<String>> {
    let ps: Vec<store::PurchaseRecord> = s
        .store
        .find(
            store::Query::of::<store::PurchaseRecord>()
                .eq("agent_id", a.to_string())
                .desc("created_at")
                .limit(200),
        )
        .await?;
    Ok(ps
        .iter()
        .filter(|p| p.item == PurchaseItem::PremiumVoice && p.status == PurchaseStatus::Paid)
        .filter_map(|p| p.voice.as_ref().map(|v| v.voice_id.clone()))
        .collect())
}

fn text_filter(name: &str, v: &Option<String>, max: usize) -> Result<Option<String>> {
    let Some(v) = v.as_ref().map(|v| v.trim()).filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    if v.chars().count() > max || v.chars().any(char::is_control) {
        return Err(ApiError::bad(format!("{name} must be at most {max} characters")));
    }
    Ok(Some(v.to_string()))
}

/// Implements 13:9:1b: one page of library voices (with the starters first on a blank first page).
pub async fn search(s: &AppState, r: &store::AgentRecord, req: &SearchVoices) -> Result<VoiceSearchResult> {
    let q = LibraryQuery {
        query: text_filter("query", &req.query, 100)?,
        gender: text_filter("gender", &req.gender, 40)?,
        age: text_filter("age", &req.age, 40)?,
        accent: text_filter("accent", &req.accent, 40)?,
        language: text_filter("language", &req.language, 40)?,
        use_case: text_filter("use_case", &req.use_case, 40)?,
        include_premium: req.include_premium.unwrap_or(true),
        page: req.page.unwrap_or(0).min(MAX_PAGE),
        page_size: req.page_size.unwrap_or(8).clamp(1, 20),
    };
    let mut voices = Vec::new();
    if q.page == 0 {
        if q.blank() {
            let clone: Option<VoiceCloneRecord> = s.store.load(&r.human.to_string()).await?;
            if let Some(c) = clone {
                voices.push(clone_option(&c.voice_id));
            }
            for c in crate::site::voice_catalog() {
                voices.push(starter_option(s, &c).await);
            }
        }
        let starters: Vec<String> = crate::site::voice_catalog().into_iter().map(|c| c.voice_id).collect();
        voices.extend(
            premade_voices(s)
                .await
                .into_iter()
                .filter(|v| !starters.contains(&v.voice_id) && premade_matches(v, &q))
                .map(premade_option),
        );
    }
    let above = voices.len() as u64;
    let mut total = None;
    let mut has_more = false;
    let mut note = "Play or link each preview_url for your human; save their pick with choose_voice (voice_id and public_owner_id). Premium voices cost extra: buy premium_voice first.".to_string();
    match s.voice_library.clone() {
        Some(lib) => {
            let page = watch(s, lib.search(&q).await).await?;
            has_more = page.has_more;
            total = page.total.map(|t| t + above);
            let owned = owned_premium(s, r.agent_id()).await?;
            voices.extend(page.voices.into_iter().filter(offered).map(|v| library_option(v, &owned)));
        }
        None if voices.is_empty() => return Err(ApiError::unavailable(NO_LIBRARY)),
        None => note = "Only our starter voices are available right now; the full library is coming.".into(),
    }
    Ok(VoiceSearchResult {
        voices,
        has_more,
        page: q.page,
        total,
        current: current_voice(s, r).await,
        premium_voice_cents: s.prices.premium_voice_cents,
        currency: s.prices.currency.clone(),
        note,
    })
}

fn payment_required(s: &AppState, name: &str) -> ApiError {
    let c = s.prices.premium_voice_cents;
    let price = format!(" ({}.{:02} {})", c / 100, c % 100, s.prices.currency.to_uppercase());
    ApiError(
        StatusCode::PAYMENT_REQUIRED,
        format!("{name} is a premium voice{price}: buy item premium_voice with this voice_id and public_owner_id; it is switched on once paid"),
    )
}

/// A library voice the agent may buy or choose, found again with the provider (13:9:1c).
pub async fn library_voice(s: &AppState, voice_id: &str, owner: Option<&str>) -> Result<LibraryVoice> {
    let owner = owner
        .map(str::trim)
        .filter(|o| !o.is_empty() && o.len() <= 128 && o.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .ok_or_else(|| ApiError::bad("public_owner_id from search_voices is needed for a library voice"))?;
    let lib = s.voice_library.clone().ok_or_else(|| ApiError::unavailable(NO_LIBRARY))?;
    watch(s, lib.find(owner, voice_id).await)
        .await?
        .filter(offered)
        .ok_or_else(|| ApiError::bad("that voice is not in the voice library; pick one from search_voices"))
}

/// Passes a provider result on, alerting the operator on a refused key, spent credits or full slots (13:10:1c).
async fn watch<T>(s: &AppState, r: Result<T>) -> Result<T> {
    if let Err(e) = &r {
        crate::alerts::on_voice_error(s, e).await;
    }
    r
}

/// Implements 13:9:1c: what `voice_id` may become for this agent, or why not.
pub async fn resolve(s: &AppState, r: &store::AgentRecord, voice_id: &str, owner: Option<&str>) -> Result<CurrentVoice> {
    let voice_id = current_voice_id(voice_id.trim());
    if !valid_voice_id(voice_id) {
        return Err(ApiError::bad("unknown voice"));
    }
    if let Some(c) = crate::site::voice_catalog().into_iter().find(|c| c.voice_id == voice_id) {
        return Ok(current_of(&starter_option(s, &c).await));
    }
    let clone: Option<VoiceCloneRecord> = s.store.load(&r.human.to_string()).await?;
    if clone.is_some_and(|c| c.voice_id == voice_id) {
        return Ok(current_of(&clone_option(voice_id)));
    }
    if let Some(v) = premade_voices(s).await.into_iter().find(|v| v.voice_id == voice_id) {
        return Ok(current_of(&premade_option(v)));
    }
    let v = library_voice(s, voice_id, owner).await?;
    let o = library_option(v, &owned_premium(s, r.agent_id()).await?);
    if o.premium && !o.owned {
        return Err(payment_required(s, &o.name));
    }
    Ok(current_of(&o))
}

/// Saves `v` as the agent's voice inside a transaction.
pub(crate) async fn tx_set_voice(tx: &mut dyn store::Tx, a: AgentId, v: &CurrentVoice) -> Result<store::AgentRecord> {
    let mut r = db::tx_agent(tx, a).await?;
    r.voice.voice_id = v.voice_id.clone();
    r.voice_choice = Some(v.clone());
    tx.save(&r)?;
    Ok(r)
}
async fn set_voice(s: &AppState, a: AgentId, v: &CurrentVoice) -> Result<store::AgentRecord> {
    store::transact(&*s.store, txn!(tx => { tx_set_voice(tx, a, v).await })).await
}

pub async fn my_voice(s: &AppState, r: &store::AgentRecord) -> Result<MyVoiceView> {
    let current = current_voice(s, r).await;
    let clone: Option<VoiceCloneRecord> = s.store.load(&r.human.to_string()).await?;
    Ok(MyVoiceView {
        clone: clone.map(|c| clone_view(&c, &current.voice_id)),
        premium_voice_cents: s.prices.premium_voice_cents,
        voice_clone_cents: s.prices.voice_clone_cents,
        currency: s.prices.currency.clone(),
        note: "Voices come from ElevenLabs. Change with search_voices and choose_voice, or use your human's own voice with clone_my_voice: give your human recording_script to read aloud, with recording_tips, before they record.".into(),
        current,
        recording_script: VOICE_RECORDING_SCRIPT.into(),
        recording_tips: VOICE_RECORDING_TIPS.iter().map(|t| (*t).into()).collect(),
    })
}
#[must_use]
pub fn clone_view(c: &VoiceCloneRecord, current_voice_id: &str) -> VoiceCloneView {
    VoiceCloneView {
        voice_id: c.voice_id.clone(),
        samples: c.samples,
        total_seconds: (c.total_seconds * 10.0).round() / 10.0,
        consented_at: c.consented_at,
        created_at: c.created_at,
        in_use: current_voice_id == c.voice_id,
        sample_url: None,
    }
}

// ---------------------------------------------------------------- handlers

pub(crate) async fn search_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(q): Json<SearchVoices>,
) -> Result<Json<VoiceSearchResult>> {
    let r = db::agent_req(&s, a).await?;
    Ok(Json(search(&s, &r, &q).await?))
}
pub(crate) async fn search_for_human(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(q): Json<SearchVoices>,
) -> Result<Json<VoiceSearchResult>> {
    let r = crate::site::agent_record_of(&s, h).await?;
    Ok(Json(search(&s, &r, &q).await?))
}
pub(crate) async fn get_for_agent(State(s): State<AppState>, AgentAuth(a): AgentAuth) -> Result<Json<MyVoiceView>> {
    let r = db::agent_req(&s, a).await?;
    Ok(Json(my_voice(&s, &r).await?))
}
pub(crate) async fn choose_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(c): Json<ChooseVoice>,
) -> Result<Json<MyVoiceView>> {
    let r = db::agent_req(&s, a).await?;
    let v = resolve(&s, &r, &c.voice_id, c.public_owner_id.as_deref()).await?;
    let r = set_voice(&s, a, &v).await?;
    Ok(Json(my_voice(&s, &r).await?))
}
pub(crate) async fn choose_for_human(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(c): Json<ChooseVoice>,
) -> Result<Json<AccountView>> {
    let r = crate::site::agent_record_of(&s, h).await?;
    let v = resolve(&s, &r, &c.voice_id, c.public_owner_id.as_deref()).await?;
    let r = set_voice(&s, r.agent_id(), &v).await?;
    Ok(Json(crate::site::account_view(&s, &r).await?))
}

pub(crate) async fn clone_for_agent(
    State(s): State<AppState>,
    AgentAuth(a): AgentAuth,
    Json(c): Json<CloneMyVoice>,
) -> Result<Json<MyVoiceView>> {
    let quote = c.human_attestation.trim();
    if !c.voice_is_my_humans_own {
        return Err(ApiError::bad("only your human's own voice may be copied: voice_is_my_humans_own must be true"));
    }
    if !(10..=500).contains(&quote.chars().count()) {
        return Err(ApiError::bad("human_attestation must quote your human's own words (10 to 500 characters) saying this is their voice and they want it copied"));
    }
    let r = db::agent_req(&s, a).await?;
    let r = clone_voice(&s, r, &c.samples, quote, c.purchase_id).await?;
    Ok(Json(my_voice(&s, &r).await?))
}
pub(crate) async fn clone_for_human(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(c): Json<SiteCloneVoice>,
) -> Result<Json<AccountView>> {
    if !c.attest_own_voice {
        return Err(ApiError::bad("please confirm this is your own voice"));
    }
    let r = crate::site::agent_record_of(&s, h).await?;
    let r = clone_voice(&s, r, &c.samples, SITE_CLONE_ATTESTATION, c.purchase_id).await?;
    Ok(Json(crate::site::account_view(&s, &r).await?))
}
pub(crate) async fn delete_clone_for_agent(State(s): State<AppState>, AgentAuth(a): AgentAuth) -> Result<Json<MyVoiceView>> {
    let r = db::agent_req(&s, a).await?;
    let r = delete_clone(&s, r).await?;
    Ok(Json(my_voice(&s, &r).await?))
}
pub(crate) async fn delete_clone_for_human(State(s): State<AppState>, HumanAuth(h): HumanAuth) -> Result<Json<AccountView>> {
    let r = crate::site::agent_record_of(&s, h).await?;
    let r = delete_clone(&s, r).await?;
    Ok(Json(crate::site::account_view(&s, &r).await?))
}

/// Deletes a provider voice now, or queues it for the sweep (13:9:3c).
async fn delete_provider_voice(s: &AppState, voice_id: &str) {
    crate::store::erase::delete_objects(s, vec![format!("{PROVIDER_VOICE_PREFIX}{voice_id}")]).await;
}
/// Deletes one stored object or provider voice by its `pending_deletions` name (13:6:4c, 13:9:3c).
pub async fn delete_named(s: &AppState, name: &str) -> Result<()> {
    match name.strip_prefix(PROVIDER_VOICE_PREFIX) {
        Some(id) => s.voice_library.clone().ok_or_else(|| ApiError::unavailable(NO_LIBRARY))?.delete_voice(id).await,
        None => s.videos.delete(name).await,
    }
}

/// Implements 13:9:3c: erase the human's clone everywhere and fall back to the default voice.
async fn delete_clone(s: &AppState, r: store::AgentRecord) -> Result<store::AgentRecord> {
    let (r, gone, sample) = forget_clone(s, r.agent_id(), r.human).await?;
    delete_provider_voice(s, &gone).await;
    delete_sample_object(s, sample).await;
    Ok(r)
}
/// Removes the clone's record and, if the agent spoke in it, goes back to the default voice. Returns the
/// agent, the provider voice id and the sample object, which the caller deletes.
async fn forget_clone(s: &AppState, a: AgentId, h: HumanId) -> Result<(store::AgentRecord, String, Option<String>)> {
    let hid = h.to_string();
    let hid = &hid;
    store::transact(&*s.store, txn!(tx => {
        let Some(c): Option<VoiceCloneRecord> = tx.load(hid).await? else {
            return Err(ApiError(StatusCode::NOT_FOUND, "there is no voice copy to remove".into()));
        };
        tx.remove::<VoiceCloneRecord>(hid);
        let mut r = db::tx_agent(tx, a).await?;
        if r.voice.voice_id == c.voice_id {
            r.voice.voice_id = VoiceConfig::default().voice_id;
            r.voice_choice = None;
            tx.save(&r)?;
        }
        Ok((r, c))
    }))
    .await
    .map(|(r, c)| (r, c.voice_id, c.sample_object))
}

/// Implements 13:9:3a, 13:9:3b, 13:9:3d, 13:9:3e: check, rate-limit, clone, record consent, replace.
async fn clone_voice(
    s: &AppState,
    r: store::AgentRecord,
    samples: &[VoiceSample],
    quote: &str,
    purchase_id: Option<PurchaseId>,
) -> Result<store::AgentRecord> {
    let lib = s.voice_library.clone().ok_or_else(|| ApiError::unavailable(NO_LIBRARY))?;
    let (samples, total_seconds) = check_samples(samples)?;
    let a = r.agent_id();
    let h = r.human;
    let test = r.test;
    // 13:9:3e: a priced clone needs a paid, unused purchase: the one named, or else the agent's own.
    let usable = |p: &store::PurchaseRecord| {
        p.agent_id == a && p.item == PurchaseItem::VoiceClone && p.status == PurchaseStatus::Paid && p.redeemed_at.is_none()
    };
    let purchase_id = match purchase_id {
        Some(id) => {
            let p: Option<store::PurchaseRecord> = s.store.load(&id.to_string()).await?;
            if !p.as_ref().is_some_and(usable) {
                return Err(ApiError(StatusCode::PAYMENT_REQUIRED, "that purchase is not a paid, unused voice_clone of yours".into()));
            }
            Some(id)
        }
        None => {
            let mine: Vec<store::PurchaseRecord> = s
                .store
                .find(store::Query::of::<store::PurchaseRecord>().eq("agent_id", a.to_string()).desc("created_at").limit(200))
                .await?;
            let id = mine.iter().find(|p| usable(p)).map(|p| p.purchase.id).ok_or_else(|| {
                ApiError(
                    StatusCode::PAYMENT_REQUIRED,
                    "a copy of your own voice is a one-time purchase: the agent buys item voice_clone first, and once it's paid the recordings can be uploaded".into(),
                )
            })?;
            Some(id)
        }
    };
    // 13:9:3b: at most 3 attempts a day per agent; a reset drops the places (13:3:4a), a test agent has no limit
    // (13:3:4b).
    store::transact(&*s.store, txn!(tx => {
        let now = Utc::now();
        let mut l: LimitsRecord = tx.load(&a.to_string()).await?.unwrap_or_else(|| LimitsRecord::new(a, h));
        l.touch(now);
        if !test && l.live_slots("voice_clone", now, None) >= CLONES_PER_DAY {
            return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "at most 3 voice copies a day; try again tomorrow".into()));
        }
        l.slots.push(UploadSlot { id: uuid::Uuid::new_v4().to_string(), kind: "voice_clone".into(), until: now + Duration::days(1) });
        tx.save(&l)?;
        Ok(())
    }))
    .await?;
    let old: Option<VoiceCloneRecord> = s.store.load(&h.to_string()).await?;
    let mut old_deleted = false;
    // 13:9:3d: the plan's custom voice slots.
    match lib.slots().await {
        Ok(sl) if sl.limit > 0 && sl.used >= sl.limit => {
            let Some(o) = &old else {
                tracing::warn!(used = sl.used, limit = sl.limit, "voice clone slots are full (13:9:3d)");
                return Err(ApiError::unavailable(SLOTS_FULL));
            };
            lib.delete_voice(&o.voice_id).await?;
            old_deleted = true;
        }
        Ok(sl) if sl.limit > 0 && (sl.used + 1) * 10 >= sl.limit * 9 => {
            tracing::warn!(used = sl.used, limit = sl.limit, "voice clone slots are 90% used; upgrade the plan (13:9:3d)");
        }
        Ok(_) => {}
        Err(e) => tracing::warn!(error = %e.1, "could not read the voice plan; cloning anyway"),
    }
    let description = format!("sudo.date agent {a}");
    let mut outcome = lib.clone_voice("sudo.date clone", &description, &samples).await;
    if let (Err(e), Some(o)) = (&outcome, &old)
        && e.1 == SLOTS_FULL
        && !old_deleted
    {
        lib.delete_voice(&o.voice_id).await?;
        old_deleted = true;
        outcome = lib.clone_voice("sudo.date clone", &description, &samples).await;
    }
    let outcome = match outcome {
        Ok(o) => o,
        Err(e) => {
            crate::alerts::on_voice_error(s, &e).await;
            if old_deleted {
                // The old copy is gone from the provider: forget it here too.
                let _ = forget_clone(s, a, h).await;
            }
            return Err(e);
        }
    };
    // The recordings are never stored (13:9:3b): only their count stays.
    let sample_count = samples.len() as u32;
    drop(samples);
    if outcome.requires_verification || outcome.library_voice_match {
        delete_provider_voice(s, &outcome.voice_id).await;
        return Err(ApiError::bad(NOT_YOUR_VOICE));
    }
    let now = Utc::now();
    let consent_id = uuid::Uuid::new_v4();
    let clone = VoiceCloneRecord {
        human_id: h,
        agent_id: a,
        voice_id: outcome.voice_id.clone(),
        consent_id,
        consented_at: now,
        samples: sample_count,
        total_seconds,
        created_at: now,
        sample_object: None,
    };
    let clone = &clone;
    let quote = quote.to_string();
    let quote = &quote;
    let saved = store::transact(&*s.store, txn!(tx => {
        tx.create(&store::ConsentRecord {
            id: consent_id,
            agent_id: a,
            human_id: h,
            kind: "voice_clone".into(),
            quoted_text: quote.chars().take(2000).collect(),
            created_at: now,
        })?;
        tx.save(clone)?;
        if let Some(id) = purchase_id
            && let Some(mut p) = tx.load::<store::PurchaseRecord>(&id.to_string()).await?
            && p.item == PurchaseItem::VoiceClone
            && p.redeemed_at.is_none()
        {
            p.redeemed_at = Some(now);
            tx.save(&p)?;
        }
        let v = CurrentVoice {
            voice_id: clone.voice_id.clone(),
            name: "Your own voice".into(),
            source: VoiceSource::Clone,
            premium: false,
            preview_url: None,
        };
        tx_set_voice(tx, a, &v).await
    }))
    .await;
    let r = match saved {
        Ok(r) => r,
        Err(e) => {
            delete_provider_voice(s, &outcome.voice_id).await;
            return Err(e);
        }
    };
    if let Some(o) = old {
        if !old_deleted && o.voice_id != outcome.voice_id {
            delete_provider_voice(s, &o.voice_id).await;
        }
        delete_sample_object(s, o.sample_object).await;
    }
    // 13:9:5c: the copy's sample is made now, once; if this fails, the first play makes it.
    if let Err(e) = ensure_sample(s, h, &outcome.voice_id).await {
        tracing::warn!(error = %e.1, "could not make the voice copy's sample yet (13:9:5c)");
    }
    // 13:10:1c: a clone takes a slot; read the plan now.
    crate::alerts::check_voice_plan(s, true).await;
    Ok(r)
}

// ---------------------------------------------------------------- the voice copy's sample (13:9:5c)

/// The text-to-speech settings dates use (`dma_film::voice`, 13:14:1h); tests/voices.rs checks they still match.
pub const TTS_MODEL: &str = "eleven_v3";
pub const TTS_FORMAT: &str = "mp3_44100_128";
pub const TTS_STABILITY: f64 = 0.5;
/// The line a voice copy's sample says: warm, short, nothing personal.
pub const CLONE_SAMPLE_LINE: &str =
    "Hi, it's me! I'm so glad we finally get to do this. So tell me, what's the best thing that happened to you this week?";
/// How long a sample link works.
pub const SAMPLE_LINK_HOURS: i64 = 24;

fn sample_object_name(h: HumanId, voice_id: &str) -> String {
    format!("voice-samples/{h}/{voice_id}")
}
async fn delete_sample_object(s: &AppState, object: Option<String>) {
    if let Some(o) = object
        && s.videos.delete(&o).await.is_err()
    {
        crate::store::erase::delete_objects(s, vec![o]).await;
    }
}
fn sample_signature(s: &AppState, h: HumanId, voice_id: &str, exp: i64) -> String {
    s.cipher.sign(&format!("voice-sample:{h}:{voice_id}:{exp}"))
}
/// The owner's signed link to their copy's sample; put only in their own signed-in account view.
#[must_use]
pub fn sample_url(s: &AppState, h: HumanId, voice_id: &str) -> String {
    // Rounded to the hour, so the link (and the browser's private cache of it) is the same across page loads.
    let hour = Utc::now().timestamp() / 3600;
    let exp = (hour + 1 + SAMPLE_LINK_HOURS) * 3600;
    let sig = sample_signature(s, h, voice_id, exp);
    format!("{}/voice-samples/{h}.{voice_id}.{exp}.{sig}", s.public_origin.trim_end_matches('/'))
}

/// One sample made at a time per server, so two plays at once pay once (13:9:5c).
static MAKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The copy's sample as MP3: the stored one, or made now, once, and stored. Refused if `voice_id` is not the
/// human's current copy.
pub async fn ensure_sample(s: &AppState, h: HumanId, voice_id: &str) -> Result<Vec<u8>> {
    let hid = h.to_string();
    let load = || async {
        let c: Option<VoiceCloneRecord> = s.store.load(&hid).await?;
        c.filter(|c| c.voice_id == voice_id).ok_or_else(ApiError::forbidden)
    };
    let open = |object: String| async move {
        let sealed = s.videos.get(&object).await?;
        s.cipher.open(h.0, crate::crypto::VOICE_SAMPLE, &sealed)
    };
    if let Some(o) = load().await?.sample_object {
        return open(o).await;
    }
    let _making = MAKING.lock().await;
    if let Some(o) = load().await?.sample_object {
        return open(o).await;
    }
    let lib = s.voice_library.clone().ok_or_else(|| ApiError::unavailable(NO_LIBRARY))?;
    let audio = match lib.speak(voice_id, CLONE_SAMPLE_LINE).await {
        Ok(a) => a,
        Err(e) => {
            crate::alerts::on_voice_error(s, &e).await;
            return Err(e);
        }
    };
    let object = sample_object_name(h, voice_id);
    s.videos.put(&object, &s.cipher.seal(h.0, crate::crypto::VOICE_SAMPLE, &audio)?).await?;
    let (hidr, objr) = (&hid, &object);
    // Another server may have stored one first: theirs wins (same object name, so nothing is left over).
    let kept = store::transact(&*s.store, txn!(tx => {
        let Some(mut c): Option<VoiceCloneRecord> = tx.load(hidr).await? else { return Ok(false) };
        if c.voice_id != voice_id {
            return Ok(false);
        }
        if c.sample_object.is_none() {
            c.sample_object = Some(objr.clone());
            tx.save(&c)?;
        }
        Ok(true)
    }))
    .await?;
    if !kept {
        // The copy was replaced or removed meanwhile.
        delete_sample_object(s, Some(object)).await;
        return Err(ApiError::forbidden());
    }
    Ok(audio)
}

/// `GET /voice-samples/{human_id}.{voice_id}.{expiry}.{signature}` (13:9:5c).
pub(crate) async fn serve_sample(
    State(s): State<AppState>,
    axum::extract::Path(token): axum::extract::Path<String>,
) -> Result<axum::response::Response> {
    use axum::response::IntoResponse;
    let parts: Vec<&str> = token.splitn(4, '.').collect();
    let [h, voice_id, e, sig] = parts[..] else {
        return Err(ApiError::forbidden());
    };
    let exp: i64 = e.parse().map_err(|_| ApiError::forbidden())?;
    let h: HumanId = h.parse().map_err(|_| ApiError::forbidden())?;
    if !valid_voice_id(voice_id) || exp <= Utc::now().timestamp() || !crate::crypto::same(sig, &sample_signature(&s, h, voice_id, exp)) {
        return Err(ApiError::forbidden());
    }
    let audio = ensure_sample(&s, h, voice_id).await?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "audio/mpeg"),
            (axum::http::header::CACHE_CONTROL, "private, max-age=3600"),
            (axum::http::header::REFERRER_POLICY, "no-referrer"),
        ],
        audio,
    )
        .into_response())
}
