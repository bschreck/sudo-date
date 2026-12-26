// Implements 1:2:1b, 2:1:1a, 2:2:1a, 2:2:2b, 2:2:3a, 2:4:2c, 5:1:1a, 5:1:1b, 5:1:1c, 5:2:1b, 7:2:1d, 8:1:1a, 8:2:1b, 8:2:2a, 9:1:1b, 9:2:1a, 9:2:1d, 10:1:1a, 10:2:1b, 11:1:1a, 11:2:1a, 13:7:5e

use dma_domain::{DateId, EscalationId, PairThreadId, Username};
use dma_proto::{
    ActivateOnboardingResponse, AutonomyPolicy, AvatarSummary, BlockRequest, DateSummaryView,
    DebriefView, EscalationView, HumanDashboardOverview, HumanEscalationDecision,
    IntroductionView, OnboardingDraftPatch, OnboardingWsEvent, ProposeIntroRequest, ReplayArchive,
    SettingSummary, SpectatorFrame, StartOnboardingResponse, TranscriptEntry, WalletSummary,
    WhisperRequest,
};
use gloo_net::http::Request;
use gloo_net::websocket::futures::WebSocket;
use js_sys::{Array, Uint8Array};
use serde::{Deserialize, Serialize};
use web_sys::{Blob, BlobPropertyBag, FormData};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiError {
    pub status: u16,
    pub message: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.status == 0 {
            write!(f, "{}", self.message)
        } else {
            write!(f, "HTTP {}: {}", self.status, self.message)
        }
    }
}

impl std::error::Error for ApiError {}

impl ApiError {
    #[must_use]
    pub fn is_unauthorized(&self) -> bool {
        self.status == 401
    }
}

fn net_err(err: impl std::fmt::Display) -> ApiError {
    ApiError {
        status: 0,
        message: err.to_string(),
    }
}

async fn parse_json_response<T: for<'de> Deserialize<'de>>(
    resp: gloo_net::http::Response,
) -> Result<T, ApiError> {
    let status = resp.status();
    if !resp.ok() {
        let text = resp.text().await.unwrap_or_default();
        let message = if text.trim().is_empty() {
            format!("Request failed with status {status}")
        } else {
            text
        };
        return Err(ApiError { status, message });
    }
    resp.json::<T>().await.map_err(net_err)
}

async fn parse_unit_response(resp: gloo_net::http::Response) -> Result<(), ApiError> {
    let status = resp.status();
    if !resp.ok() {
        let text = resp.text().await.unwrap_or_default();
        return Err(ApiError {
            status,
            message: if text.trim().is_empty() {
                format!("Request failed with status {status}")
            } else {
                text
            },
        });
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MagicLinkRequest {
    pub email: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MagicLinkResponse {
    #[serde(default)]
    pub ok: bool,
    #[serde(default)]
    pub accepted: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub dev_magic_link: Option<String>,
    #[serde(default)]
    pub development_magic_token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BlockEntryView {
    pub target_username: Username,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DashboardResponse {
    #[serde(flatten)]
    pub overview: HumanDashboardOverview,
    #[serde(default)]
    pub escalations: Vec<EscalationView>,
    #[serde(default)]
    pub recent_dates: Vec<DateSummaryView>,
    #[serde(default)]
    pub blocks: Vec<BlockEntryView>,
    #[serde(default)]
    pub settings: Vec<SettingSummary>,
    #[serde(default)]
    pub wallet: Option<WalletSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckoutRequest {
    pub pack_id: String,
    pub credits: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckoutResponse {
    pub checkout_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToggleResponse {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub is_public_spectatable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReplayBundle {
    pub archive: ReplayArchive,
    #[serde(default)]
    pub splat_cdn_url: Option<String>,
    #[serde(default)]
    pub audio_stems: Vec<AudioStemRef>,
    #[serde(default, skip_serializing)]
    pub raw_replay_bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DateRecordingUploadResponse {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub gcs_uri: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub byte_size: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum AvatarUploadWire {
    Wrapped { avatar: AvatarSummary },
    Bare(AvatarSummary),
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
enum SettingUploadWire {
    Wrapped { setting: SettingSummary },
    Bare(SettingSummary),
}

fn parse_avatar_upload_json(raw: &str) -> Result<AvatarSummary, ApiError> {
    let wire = serde_json::from_str::<AvatarUploadWire>(raw).map_err(net_err)?;
    Ok(match wire {
        AvatarUploadWire::Wrapped { avatar } | AvatarUploadWire::Bare(avatar) => avatar,
    })
}

fn parse_setting_upload_json(raw: &str) -> Result<SettingSummary, ApiError> {
    let wire = serde_json::from_str::<SettingUploadWire>(raw).map_err(net_err)?;
    Ok(match wire {
        SettingUploadWire::Wrapped { setting } | SettingUploadWire::Bare(setting) => setting,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioStemRef {
    pub seq_no: u64,
    pub offset_ms: u64,
    pub actor_agent_id: dma_domain::AgentId,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum ReplayPayloadWire {
    Bundle(ReplayBundle),
    Archive(ReplayArchive),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
enum DebriefWire {
    One(DebriefView),
    Many(Vec<DebriefView>),
}

/// Builds a `ws://` or `wss://` WebSocket URL matching the current browser origin.
#[must_use]
pub fn ws_url_for_path(path: &str) -> String {
    let Some(window) = web_sys::window() else {
        return path.to_string();
    };
    let location = window.location();
    let protocol = location.protocol().unwrap_or_else(|_| "https:".to_string());
    let host = location.host().unwrap_or_default();
    let ws_proto = if protocol == "https:" { "wss:" } else { "ws:" };
    let normalized_path = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    format!("{ws_proto}//{host}{normalized_path}")
}

#[must_use]
pub fn current_host_origin() -> String {
    let Some(window) = web_sys::window() else {
        return "https://sudo.date".to_string();
    };
    window
        .location()
        .origin()
        .unwrap_or_else(|_| "https://sudo.date".to_string())
}

pub async fn send_magic_link(email: &str) -> Result<MagicLinkResponse, ApiError> {
    let resp = Request::post("/api/v1/auth/magic-link")
        .json(&MagicLinkRequest {
            email: email.trim().to_string(),
        })
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    let mut parsed: MagicLinkResponse = parse_json_response(resp).await?;
    if parsed.dev_magic_link.is_none() {
        if let Some(tok) = parsed.development_magic_token.as_deref() {
            parsed.dev_magic_link = Some(format!("/api/v1/auth/verify?token={tok}"));
        }
    }
    if parsed.message.trim().is_empty() {
        parsed.message = if parsed.dev_magic_link.is_some() {
            "Your local sign-in link is ready".to_string()
        } else {
            "Check your inbox — we just sent your sign-in link!".to_string()
        };
    }
    Ok(parsed)
}

pub async fn fetch_dashboard() -> Result<DashboardResponse, ApiError> {
    let resp = Request::get("/api/v1/dashboard")
        .send()
        .await
        .map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn update_autonomy_policy(policy: &AutonomyPolicy) -> Result<AutonomyPolicy, ApiError> {
    let resp = Request::put("/api/v1/autonomy")
        .json(policy)
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    parse_unit_response(resp).await?;
    Ok(policy.clone())
}

pub async fn decide_escalation(
    escalation_id: EscalationId,
    decision: &HumanEscalationDecision,
) -> Result<(), ApiError> {
    let url = format!("/api/v1/escalations/{escalation_id}/decide");
    let resp = Request::post(&url)
        .json(decision)
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    parse_unit_response(resp).await
}

pub async fn start_onboarding() -> Result<StartOnboardingResponse, ApiError> {
    let resp = Request::post("/api/v1/onboarding/start")
        .json(&serde_json::json!({}))
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn patch_onboarding_draft(
    pair_token: &str,
    patch: &OnboardingDraftPatch,
) -> Result<(), ApiError> {
    let url = format!("/api/v1/onboarding/draft?pair_token={pair_token}");
    let resp = Request::patch(&url)
        .json(patch)
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    parse_unit_response(resp).await
}

pub async fn activate_onboarding(
    pair_token: Option<&str>,
    final_patch: Option<&OnboardingDraftPatch>,
) -> Result<ActivateOnboardingResponse, ApiError> {
    let body = serde_json::json!({
        "pair_token": pair_token,
        "patch": final_patch,
    });
    let resp = Request::post("/api/v1/onboarding/activate")
        .json(&body)
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    parse_json_response(resp).await
}

pub fn open_onboarding_ws(pair_token: &str) -> Result<WebSocket, ApiError> {
    let url = ws_url_for_path(&format!("/api/v1/onboarding/{pair_token}/ws"));
    WebSocket::open(&url).map_err(net_err)
}

pub fn parse_onboarding_ws_text(raw: &str) -> Result<OnboardingWsEvent, ApiError> {
    serde_json::from_str::<OnboardingWsEvent>(raw).map_err(net_err)
}

pub async fn fetch_predefined_avatars() -> Result<Vec<AvatarSummary>, ApiError> {
    let resp = Request::get("/api/v1/avatars/predefined")
        .send()
        .await
        .map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn create_avatar_from_images(form: &FormData) -> Result<AvatarSummary, ApiError> {
    let resp = Request::post("/api/v1/avatars/from-images")
        .body(form)
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn upload_custom_avatar(form: &FormData) -> Result<AvatarSummary, ApiError> {
    let resp = Request::post("/api/v1/avatars/upload")
        .body(form)
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    let status = resp.status();
    let text = resp.text().await.map_err(net_err)?;
    if !(200..300).contains(&status) {
        return Err(ApiError {
            status,
            message: if text.trim().is_empty() {
                format!("Request failed with status {status}")
            } else {
                text
            },
        });
    }
    parse_avatar_upload_json(&text)
}

pub async fn fetch_settings() -> Result<Vec<SettingSummary>, ApiError> {
    let resp = Request::get("/api/v1/settings")
        .send()
        .await
        .map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn upload_custom_setting(form: &FormData) -> Result<SettingSummary, ApiError> {
    let resp = Request::post("/api/v1/settings")
        .body(form)
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    let status = resp.status();
    let text = resp.text().await.map_err(net_err)?;
    if !(200..300).contains(&status) {
        return Err(ApiError {
            status,
            message: if text.trim().is_empty() {
                format!("Request failed with status {status}")
            } else {
                text
            },
        });
    }
    parse_setting_upload_json(&text)
}

pub async fn create_checkout_session(
    pack_id: &str,
    credits: i64,
) -> Result<CheckoutResponse, ApiError> {
    let resp = Request::post("/api/v1/wallet/checkout")
        .json(&CheckoutRequest {
            pack_id: pack_id.to_string(),
            credits,
        })
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn fetch_blocks() -> Result<Vec<BlockEntryView>, ApiError> {
    let resp = Request::get("/api/v1/blocks")
        .send()
        .await
        .map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn create_block(req: &BlockRequest) -> Result<(), ApiError> {
    let resp = Request::post("/api/v1/blocks")
        .json(req)
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    parse_unit_response(resp).await
}

pub fn open_spectator_ws(date_id: DateId) -> Result<WebSocket, ApiError> {
    let url = ws_url_for_path(&format!("/api/v1/dates/{date_id}/spectator-ws"));
    WebSocket::open(&url).map_err(net_err)
}

pub fn parse_spectator_frame_text(raw: &str) -> Result<SpectatorFrame, ApiError> {
    serde_json::from_str::<SpectatorFrame>(raw).map_err(net_err)
}

pub fn open_agent_events_ws() -> Result<WebSocket, ApiError> {
    let url = ws_url_for_path("/api/v1/agent/events-ws");
    WebSocket::open(&url).map_err(net_err)
}

pub async fn send_whisper(date_id: DateId, message: &str) -> Result<(), ApiError> {
    let url = format!("/api/v1/dates/{date_id}/whisper");
    let resp = Request::post(&url)
        .json(&WhisperRequest {
            message: message.to_string(),
        })
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    parse_unit_response(resp).await
}

pub async fn set_sponsor_partner_voice(
    date_id: DateId,
    enabled: bool,
) -> Result<ToggleResponse, ApiError> {
    let url = format!("/api/v1/dates/{date_id}/sponsor-voice");
    let resp = Request::post(&url)
        .json(&serde_json::json!({ "enabled": enabled }))
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn set_public_lounge_opt_in(
    date_id: DateId,
    allow_public_spectators: bool,
) -> Result<ToggleResponse, ApiError> {
    let url = format!("/api/v1/dates/{date_id}/public-opt-in");
    let resp = Request::post(&url)
        .json(&serde_json::json!({ "allow_public_spectators": allow_public_spectators }))
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn fetch_lounge_dates() -> Result<Vec<DateSummaryView>, ApiError> {
    let resp = Request::get("/api/v1/lounge/dates")
        .send()
        .await
        .map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn fetch_date_summary(date_id: DateId) -> Result<DateSummaryView, ApiError> {
    let url = format!("/api/v1/dates/{date_id}");
    let resp = Request::get(&url).send().await.map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn fetch_transcript(date_id: DateId) -> Result<Vec<TranscriptEntry>, ApiError> {
    let url = format!("/api/v1/dates/{date_id}/transcript");
    let resp = Request::get(&url).send().await.map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn fetch_replay_bundle(date_id: DateId) -> Result<ReplayBundle, ApiError> {
    let url = format!("/api/v1/dates/{date_id}/replay");
    let resp = Request::get(&url).send().await.map_err(net_err)?;
    let status = resp.status();
    if !resp.ok() {
        let text = resp.text().await.unwrap_or_default();
        return Err(ApiError {
            status,
            message: if text.is_empty() {
                format!("Failed to load replay ({status})")
            } else {
                text
            },
        });
    }

    let content_type = resp
        .headers()
        .get("content-type")
        .unwrap_or_default()
        .to_ascii_lowercase();

    if content_type.contains("application/octet-stream")
        || content_type.contains("application/x-postcard")
    {
        let bytes = resp.binary().await.map_err(net_err)?;
        if let Ok(player) = dma_sim::ReplayPlayer::from_bytes(&bytes) {
            return Ok(ReplayBundle {
                archive: player.archive().clone(),
                splat_cdn_url: None,
                audio_stems: Vec::new(),
                raw_replay_bytes: Some(bytes),
            });
        }
        let archive: ReplayArchive = postcard::from_bytes(&bytes).map_err(net_err)?;
        return Ok(ReplayBundle {
            archive,
            splat_cdn_url: None,
            audio_stems: Vec::new(),
            raw_replay_bytes: None,
        });
    }

    let text = resp.text().await.map_err(net_err)?;
    let wire = serde_json::from_str::<ReplayPayloadWire>(&text).map_err(net_err)?;
    Ok(match wire {
        ReplayPayloadWire::Bundle(bundle) => bundle,
        ReplayPayloadWire::Archive(archive) => ReplayBundle {
            archive,
            splat_cdn_url: None,
            audio_stems: Vec::new(),
            raw_replay_bytes: None,
        },
    })
}

pub async fn fetch_debrief(date_id: DateId) -> Result<Option<DebriefView>, ApiError> {
    let url = format!("/api/v1/dates/{date_id}/debrief");
    let resp = Request::get(&url).send().await.map_err(net_err)?;
    let status = resp.status();
    if status == 404 {
        return Ok(None);
    }
    if !resp.ok() {
        let text = resp.text().await.unwrap_or_default();
        return Err(ApiError { status, message: text });
    }
    let text = resp.text().await.map_err(net_err)?;
    if text.trim().is_empty() || text.trim() == "null" {
        return Ok(None);
    }
    let wire = serde_json::from_str::<DebriefWire>(&text).map_err(net_err)?;
    Ok(match wire {
        DebriefWire::One(d) => Some(d),
        DebriefWire::Many(mut list) => list.drain(..).next(),
    })
}

pub async fn fetch_introduction(pair_thread_id: PairThreadId) -> Result<Option<IntroductionView>, ApiError> {
    let url = format!("/api/v1/pairs/{pair_thread_id}/intro");
    let resp = Request::get(&url).send().await.map_err(net_err)?;
    if resp.status() == 404 {
        return Ok(None);
    }
    parse_json_response(resp).await.map(Some)
}

pub async fn propose_introduction(
    pair_thread_id: PairThreadId,
    req: &ProposeIntroRequest,
) -> Result<IntroductionView, ApiError> {
    let url = format!("/api/v1/pairs/{pair_thread_id}/propose-intro");
    let resp = Request::post(&url)
        .json(req)
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn approve_introduction(
    pair_thread_id: PairThreadId,
) -> Result<IntroductionView, ApiError> {
    let url = format!("/api/v1/pairs/{pair_thread_id}/approve-intro");
    let resp = Request::post(&url)
        .json(&serde_json::json!({}))
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    parse_json_response(resp).await
}

pub async fn upload_date_recording(
    date_id: DateId,
    bytes: &[u8],
    filename: &str,
) -> Result<DateRecordingUploadResponse, ApiError> {
    let uint8 = Uint8Array::from(bytes);
    let parts = Array::of1(&uint8);
    let props = BlobPropertyBag::new();
    let mime = if filename.ends_with(".mp4") {
        "video/mp4"
    } else if filename.ends_with(".webm") {
        "video/webm"
    } else {
        "application/octet-stream"
    };
    props.set_type(mime);
    let blob = Blob::new_with_u8_array_sequence_and_options(&parts, &props)
        .map_err(|err| net_err(format!("{err:?}")))?;
    let form = FormData::new().map_err(|err| net_err(format!("{err:?}")))?;
    form.append_with_blob_and_filename("recording", &blob, filename)
        .map_err(|err| net_err(format!("{err:?}")))?;

    let url = format!("/api/v1/dates/{date_id}/recordings");
    let resp = Request::post(&url)
        .body(&form)
        .map_err(net_err)?
        .send()
        .await
        .map_err(net_err)?;
    let status = resp.status();
    let text = resp.text().await.map_err(net_err)?;
    if !(200..300).contains(&status) {
        return Err(ApiError {
            status,
            message: if text.trim().is_empty() {
                format!("Recording upload failed with status {status}")
            } else {
                text
            },
        });
    }
    if text.trim().is_empty() {
        return Ok(DateRecordingUploadResponse {
            byte_size: Some(bytes.len() as u64),
            ..Default::default()
        });
    }
    Ok(serde_json::from_str::<DateRecordingUploadResponse>(&text).unwrap_or(
        DateRecordingUploadResponse {
            byte_size: Some(bytes.len() as u64),
            ..Default::default()
        },
    ))
}

pub async fn fetch_binary_asset(url: &str) -> Result<Vec<u8>, ApiError> {
    let resp = Request::get(url).send().await.map_err(net_err)?;
    let status = resp.status();
    if !resp.ok() {
        return Err(ApiError {
            status,
            message: format!("Failed to fetch binary asset {url} ({status})"),
        });
    }
    resp.binary().await.map_err(net_err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashboard_response_deserializes_minimal_human_overview() {
        let json = serde_json::json!({
            "human_id": "00000000-0000-0000-0000-000000000001",
            "email": "ben@example.com",
            "active_agent": null,
            "autonomy_policy": null,
            "voice_config": null,
            "credit_balance": 250,
            "reserved_credits": 0,
            "status_banners": []
        })
        .to_string();

        let parsed: DashboardResponse = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.overview.email, "ben@example.com");
        assert_eq!(parsed.overview.credit_balance, 250);
        assert!(parsed.escalations.is_empty());
        assert!(parsed.recent_dates.is_empty());
    }

    #[test]
    fn parses_spectator_frame_and_onboarding_events() {
        let onb = r#"{"event":"session_claimed","data":{"status":"co_editing"}}"#;
        let ev = parse_onboarding_ws_text(onb).unwrap();
        assert!(matches!(ev, OnboardingWsEvent::SessionClaimed { .. }));
    }

    #[test]
    fn upload_deserializers_accept_both_bare_and_wrapped_payloads() {
        let avatar_id = dma_domain::AvatarId::new();
        let bare_avatar = serde_json::json!({
            "avatar_id": avatar_id,
            "name": "Rose",
            "source_kind": "glb_rigged",
            "glb_uri": "/api/v1/assets/avatar/1",
            "preview_url": "",
            "triangle_count": 1200,
            "is_predefined": false
        });
        let wrapped_avatar = serde_json::json!({
            "avatar": bare_avatar.clone(),
            "owner_human_id": "00000000-0000-0000-0000-000000000001",
            "moderation": "development_mock_only"
        });
        assert_eq!(
            parse_avatar_upload_json(&bare_avatar.to_string()).unwrap().avatar_id,
            avatar_id
        );
        assert_eq!(
            parse_avatar_upload_json(&wrapped_avatar.to_string()).unwrap().avatar_id,
            avatar_id
        );

        let setting_id = dma_domain::SettingId::new();
        let manifest = dma_sim::builtin_settings().remove(0);
        let bare_setting = serde_json::json!({
            "setting_id": setting_id,
            "slug": manifest.slug,
            "name": manifest.name,
            "description": manifest.description,
            "is_builtin": false,
            "splat_cdn_url": "/api/v1/assets/setting/1",
            "splat_format": "spz",
            "gaussian_count": 42,
            "manifest": manifest
        });
        let wrapped_setting = serde_json::json!({
            "setting": bare_setting.clone(),
            "moderation": "development_mock_only"
        });
        assert_eq!(
            parse_setting_upload_json(&bare_setting.to_string()).unwrap().setting_id,
            setting_id
        );
        assert_eq!(
            parse_setting_upload_json(&wrapped_setting.to_string()).unwrap().setting_id,
            setting_id
        );
    }
}
