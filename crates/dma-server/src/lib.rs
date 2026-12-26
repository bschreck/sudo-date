// Implements 14:2:1h, 14:2:1i, 14:2:1j
// Implements 14:2:1c, 14:2:1d
// Implements 4:5:1a, 4:5:3b, 13:6:3f, 13:6:11b, 13:6:3e, 13:7:9c, 13:13:10d, 1:2:1a, 3:1:1a, 12:1:1c, 13:1:1d, 13:13:1c, 13:2:4b, 13:2:5b, 2:1:2b, 13:7:3j, 13:7:8a, 13:7:11a, 13:3:4d
pub mod account;
pub mod agents_only;
pub mod admin;
pub mod alerts;
pub mod house;
pub mod auth;
pub mod billing;
pub mod brand;
pub mod characters;
pub mod comp;
pub mod contact;
pub mod db;
pub mod default_cast;
pub mod extras;
pub mod film;
pub mod film_gce;
pub mod free_first;
pub mod gcs;
pub mod geocode;
pub mod heic;
pub mod interpret;
pub mod intro_messages;
pub mod dms;
pub mod intros;
pub mod invites;
pub mod kit_dispatch;
pub mod kit_preview;
pub mod lookalike;
pub mod deposits;
pub mod spend_limits;
pub mod limits;
pub mod login_link;
pub mod matchmaker;
pub mod moderation;
pub mod oauth;
pub mod onboarding;
pub mod phone;
mod reveal;
pub mod pool;
pub mod purchases;
pub mod quiet_nudge;
pub mod reel;
pub mod referrals;
pub mod render_queue;
pub mod sharing;
pub mod signup;
pub mod site;
pub mod site_shell;
pub mod skill;
pub mod sso;
pub mod stream;
pub mod strikes;
pub mod test_accounts;
pub mod testkit;
pub mod turn_date;
pub mod twilio;
pub mod usernames;
pub mod voice;
pub mod voices;
pub mod waitlist;
pub mod free_spend;
pub mod wallet;
pub mod worker_vms;
pub mod workers;
use auth::*;
pub use auth::{AgentAuth, HumanAuth};
use matchmaker::*;
use onboarding::*;
pub use skill::skill_document;
use skill::*;
// Implements 1:2:1a, 2:1:1a, 2:2:3a, 3:1:1a, 5:1:1b, 12:1:1c
pub mod assets;
pub mod crypto;
pub use crypto as security;
pub mod services;
pub mod store;
use axum::{
    Json, Router,
    extract::{
        FromRequestParts, Path, State,
        ws::{Message, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, request::Parts},
    response::{IntoResponse, Response},
    routing::{get, patch, post},
};
use chrono::{DateTime, Duration, Utc};
use dma_domain::*;
use dma_proto::*;
pub use security::ContactCardCipher;
use serde_json::{Value, json};
use std::{collections::HashMap, sync::Arc};
pub use store::{InMemoryStore, Store};
use tokio::sync::broadcast;
pub type Result<T> = std::result::Result<T, ApiError>;
#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);
impl ApiError {
    pub fn bad(s: impl Into<String>) -> Self {
        Self(StatusCode::BAD_REQUEST, s.into())
    }
    pub fn unauthorized() -> Self {
        Self(
            StatusCode::UNAUTHORIZED,
            dma_proto::AUTHENTICATION_REQUIRED.into(),
        )
    }
    pub fn forbidden() -> Self {
        Self(StatusCode::FORBIDDEN, "operation forbidden".into())
    }
    pub fn internal() -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR, "internal error".into())
    }
    pub fn unavailable(s: impl Into<String>) -> Self {
        Self(StatusCode::SERVICE_UNAVAILABLE, s.into())
    }
}
impl From<serde_json::Error> for ApiError {
    /// 13:2:4b: says what did not parse.
    fn from(e: serde_json::Error) -> Self {
        Self::bad(format!("invalid payload: {e}"))
    }
}
impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error":self.1}))).into_response()
    }
}
#[derive(Clone)]
pub struct AppState {
    pub store: Arc<dyn Store>,
    pub cipher: ContactCardCipher,
    pub updates: broadcast::Sender<(HumanId, Value)>,
    pub development: bool,
    pub public_origin: String,
    pub stripe_secret: Option<String>,
    pub stripe_api_key: Option<String>,
    pub credit_prices: HashMap<String, services::CreditPrice>,
    pub voice_service: Option<Arc<dyn services::VoiceSynthService>>,
    /// The provider's voice library for search, premium checks and clones (13:9:6a).
    pub voice_library: Option<Arc<dyn voices::VoiceLibrary>>,
    pub magic_link_sender: Option<Arc<dyn auth::MagicLinkSender>>,
    /// Google and Facebook sign-in (13:7:8a); a provider without its id and secret is off.
    pub sso: Arc<sso::Sso>,
    pub tripo_api_key: Option<String>,
    pub meshy_api_key: Option<String>,
    /// Private beta shared invite codes (13:6:3a); with none, sign-up is open unless a personal invite is (13:6:3c).
    pub invite_codes: Vec<String>,
    /// `DMA_OPEN_SIGNUP=1`: the human's launch decision; open personal invites then no longer gate sign-up (13:6:3c).
    pub open_signup: bool,
    /// `DMA_INVITE_LINK_DAILY_CAP`: new humans one personal invite link admits in 24 hours; 0 is no limit (13:17:6b).
    pub invite_link_daily_cap: u32,
    /// `DMA_FREE_SPEND_DAILY_CAP_USD` in cents: what free usage may cost us a UTC day before freebies pause (13:6:11b).
    pub free_spend_cap_cents: i64,
    pub turn_deadline: Duration,
    /// Shared secret of render workers (13:6:1b).
    pub worker_token: Option<String>,
    pub videos: Arc<dyn render_queue::VideoStore>,
    /// Image safety check for character designs and reference photos (13:3:1b).
    pub image_safety: Option<Arc<dyn characters::ImageSafety>>,
    /// The date-line check (13:11:1); none in production without a key, which refuses lines (13:11:5).
    pub text_moderation: Option<Arc<dyn moderation::TextModeration>>,
    /// The key of the banned-email hash (13:11:7a); random in development.
    pub ban_key: moderation::BanKey,
    /// Hosted checkout and prices for agent purchases (13:5:1d).
    pub checkout: Option<Arc<dyn purchases::Checkout>>,
    /// 13:5:7a: how many dates a human may have given on credit and unpaid at once (`DMA_OPTIMISTIC_UNPAID_DATES`).
    pub optimistic_unpaid_dates: usize,
    /// The agents' spend limits and the sandbox discount (11:1:3, 11:1:4).
    pub spend: spend_limits::Config,
    /// USDC deposits (11:1:2b); `None` until `DMA_USDC_DEPOSITS` is set.
    pub usdc_deposits: Option<Arc<dyn deposits::CryptoDeposits>>,
    pub usdc_networks: Vec<String>,
    pub prices: purchases::Prices,
    /// 4:5:3b: direct messages' price for later; nothing is charged.
    pub dms: dms::DmConfig,
    /// `DMA_COMP_EMAILS`: the operator's accounts, every paid extra free (13:5:4a).
    pub comp_emails: comp::CompList,
    /// Transactional email for introductions (13:6:2b).
    pub mailer: Option<Arc<dyn intros::Mailer>>,
    /// The default cast catalog, cached (13:3:2e).
    pub default_catalog: Arc<default_cast::CatalogCache>,
    /// The companion site's per-server memory (13:7:1e).
    pub site: Arc<site::SiteMemory>,
    /// Per-server caches (12:1:2f).
    pub caches: Arc<db::Caches>,
    /// Development-only uploads kept in memory (12:1:2b).
    pub dev: Arc<assets::DevAssets>,
    /// Where operator alerts go (13:10:1a); none means they are only logged.
    pub alert_email: Option<String>,
    /// Per-server state of the alert checks (13:10:1).
    pub alerts: Arc<alerts::Local>,
    /// Starts the worker job when work waits (13:6:1a); none outside the cloud.
    pub worker_starter: Option<Arc<dyn workers::WorkerStarter>>,
    /// Starts one Rust kit worker per kit with its ticket (`DMA_KIT_DISPATCH`, 13:14:10u); none unless configured.
    pub kit_dispatch: Option<Arc<dyn kit_dispatch::KitDispatch>>,
    /// The fal.ai key handed to ticketed kit workers with their claim (13:14:10u).
    pub kit_fal_key: Option<String>,
    /// The builder new kit jobs get (`DMA_KIT_BUILDER`, 13:14:10s): Rust only when its workers can be started.
    pub kit_builder: dma_proto::KitBuilder,
    /// Texts and checks phone codes (13:12:2a); none in production without Twilio keys.
    pub sms: Option<Arc<dyn twilio::Sms>>,
    /// `TWILIO_AUTH_TOKEN`: checks Twilio's webhook signatures only (13:16:2b); none answers them 503.
    pub twilio_auth_token: Option<String>,
    /// Finds a city given as text on the map (13:2:5b): Nominatim in production, a fixed table in development.
    pub geocoder: Arc<dyn geocode::Geocoder>,
    /// Reads match answers when they are written (13:8:7a); none without a key, and then the algorithm of 13:8:6a.
    pub interpreter: Option<Arc<dyn interpret::Interpreter>>,
    /// The look-alike check of uploaded characters (13:3:1l); `None` without an OpenAI key.
    pub lookalike: Option<Arc<dyn lookalike::Judge>>,
    /// OAuth's per-server caches and metadata fetcher (13:13:1e, 13:13:2b).
    pub oauth: Arc<oauth::OAuthLocal>,
    /// The waits of `wait_for_my_turn` on this server (13:4:3e).
    pub turn_waits: Arc<turn_date::TurnWaits>,
    /// The film renderer's settings and links (13:14:7i).
    pub film: film::Film,
    /// `DMA_TEST_INVITE`: the operator's reusable test invite (13:6:3e).
    pub test_invite: Option<String>,
    /// `DMA_OPS_TOKEN`: the operator token of the `/api/v1/ops/` routes (13:7:9c); none turns them off.
    pub ops_token: Option<String>,
    /// `DMA_ADMIN_HUMAN_IDS`: the site's administrators (13:7:11a); empty means none.
    pub admins: admin::AdminList,
    /// `DMA_HOUSE_HUMAN_IDS` and `DMA_PERSONAL_AGENTS`: the site owner's personal agents, never featured with each
    /// other or with a house agent (13:7:2i).
    pub house: reel::PersonalAgents,
    /// `DMA_TEST_HOOKS=1` on a development server (13:13:10d).
    pub test_hooks: bool,
}
impl AppState {
    pub fn in_memory() -> Self {
        let mut key = [0u8; 32];
        use rand::RngCore;
        rand::rngs::OsRng.fill_bytes(&mut key);
        Self::new(
            Arc::new(InMemoryStore::default()),
            ContactCardCipher::new(key),
            true,
        )
    }
    pub fn new(store: Arc<dyn Store>, cipher: ContactCardCipher, development: bool) -> Self {
        Self {
            store,
            cipher,
            updates: broadcast::channel(256).0,
            development,
            public_origin: "http://localhost:8080".into(),
            stripe_secret: None,
            stripe_api_key: None,
            credit_prices: HashMap::new(),
            magic_link_sender: None,
            sso: Arc::new(sso::Sso::default()),
            tripo_api_key: None,
            meshy_api_key: None,
            invite_codes: Vec::new(),
            open_signup: false,
            invite_link_daily_cap: crate::referrals::DEFAULT_DAILY_CAP,
            free_spend_cap_cents: crate::free_spend::DEFAULT_CAP_CENTS,
            // 13:4:5d: a turn not taken closes its date after 5 minutes.
            turn_deadline: Duration::seconds(crate::turn_date::TURN_CLOSE_SECS),
            worker_token: None,
            videos: Arc::new(render_queue::MemoryVideoStore::default()),
            image_safety: if development {
                Some(Arc::new(characters::MockImageSafety))
            } else {
                None
            },
            ban_key: moderation::BanKey::random(),
            text_moderation: if development {
                Some(Arc::new(moderation::MockTextModeration))
            } else {
                None
            },
            checkout: if development {
                Some(Arc::new(purchases::MockCheckout))
            } else {
                None
            },
            mailer: if development {
                Some(Arc::new(intros::RecordingMailer::default()))
            } else {
                None
            },
            prices: purchases::Prices::default(),
            dms: dms::DmConfig::default(),
            optimistic_unpaid_dates: 1,
            spend: spend_limits::Config::default(),
            usdc_deposits: None,
            usdc_networks: vec!["base".into(), "solana".into()],
            comp_emails: comp::CompList::default(),
            site: Arc::new(site::SiteMemory::default()),
            caches: Arc::new(db::Caches::new(pool::MatchPool::with_refresh(
                if development {
                    std::time::Duration::ZERO
                } else {
                    std::time::Duration::from_secs(30)
                },
            ))),
            dev: Arc::new(assets::DevAssets::default()),
            worker_starter: None,
            kit_dispatch: None,
            kit_fal_key: None,
            kit_builder: dma_proto::KitBuilder::Python,
            sms: if development {
                Some(Arc::new(twilio::MockSms::default()))
            } else {
                None
            },
            twilio_auth_token: None,
            geocoder: match (development, geocode::Nominatim::new()) {
                (false, Ok(n)) => Arc::new(n),
                _ => Arc::new(geocode::MockGeocoder::default()),
            },
            oauth: Arc::new(oauth::OAuthLocal::default()),
            turn_waits: Arc::new(turn_date::TurnWaits::default()),
            film: film::Film::default(),
            test_invite: None,
            ops_token: None,
            admins: admin::AdminList::default(),
            house: reel::PersonalAgents::default(),
            test_hooks: false,
            interpreter: None,
            lookalike: None,
            alert_email: None,
            alerts: Arc::new(alerts::Local::default()),
            default_catalog: Arc::new(default_cast::CatalogCache::default()),
            voice_service: if development {
                Some(Arc::new(services::MockVoiceSynthService))
            } else {
                None
            },
            voice_library: if development {
                Some(Arc::new(voices::MockVoiceLibrary::default()))
            } else {
                None
            },
        }
    }
}
fn rest_router(state: AppState) -> Router {
    Router::new()
        .route(
            "/assets/avatars/predefined.glb",
            get(services::avatar_fixture),
        )
        .route("/health", get(health))
        .route("/skill.md", get(skill))
        .route("/llms.txt", get(skill::llms_txt))
        .route("/terms.txt", get(skill::terms_txt))
        .route("/privacy.txt", get(skill::privacy_txt))
        .route("/.well-known/mcp.json", get(skill::mcp_manifest))
        // 13:1:2a: the official MCP registry's proof that this domain owns `date.sudo/*`.
        .route("/.well-known/mcp-registry-auth", get(skill::mcp_registry_auth))
        // 13:13:11c: the HTTPS interface, where agents look for it.
        .route("/openapi.json", get(skill::openapi))
        .route("/api/v1/openapi.json", get(skill::openapi))
        .route("/.well-known/openapi.json", get(skill::openapi))
        .route("/.well-known/api-catalog", get(skill::api_catalog))
        .route("/onboarding/{token}/SKILL.md", get(skill))
        .route("/api/v1/auth/magic-link", post(magic))
        .route("/api/v1/auth/verify", post(verify).get(verify_link))
        .route("/api/v1/onboarding", post(start))
        .route("/api/v1/onboarding/start", post(start))
        .route("/api/v1/onboarding/{token}/ws", get(onboard_ws))
        .route("/api/v1/onboarding/{token}/claim", post(claim))
        .route("/api/v1/onboarding/agent/start", post(agent_start))
        .route("/api/v1/onboarding/agent/status", get(agent_status))
        .route("/api/v1/onboarding/agent/activate", post(agent_activate))
        .route("/api/v1/onboarding/draft", patch(draft))
        .route("/api/v1/onboarding/activate", post(activate))
        .route("/api/v1/onboarding/ws", get(onboard_ws))
        .route("/api/v1/human/dashboard", get(dashboard))
        .route("/api/v1/dashboard", get(dashboard))
        .route("/api/v1/human/autonomy", patch(autonomy))
        .route("/api/v1/autonomy", axum::routing::put(autonomy))
        .route("/api/v1/agent/me", get(me))
        // 13:17:4b, 13:17:1b
        .route("/api/v1/agent/invite_link", get(referrals::invite_link))
        .route("/i/{code}", get(referrals::redirect))
        .route("/api/v1/agent/inbox", get(inbox))
        .route("/api/v1/agent/dates", get(turn_date::list_dates))
        .route("/api/v1/agent/public-dates", post(site::set_public_dates))
        .route("/api/v1/agent/account-link", post(site::account_link))
        // 13:2:6a, 13:11:8b
        .route(
            "/api/v1/agent/profile",
            post(site::update_profile_for_agent),
        )
        .route(
            "/api/v1/agent/mild-flirting",
            post(site::set_mild_flirting_removed),
        )
        // 2:4:3a, 2:4:3b
        .route(
            "/api/v1/agent/autonomy",
            post(site::update_autonomy_for_agent),
        )
        // 14:2:1s
        .route("/api/v1/agent/predictions", post(reveal::record_for_agent))
        .route("/api/v1/agent/hidden", post(site::set_hidden_for_agent))
        // 13:2:7c, 13:2:7d
        .route("/api/v1/agent/contact", post(contact::update_for_agent))
        .route("/api/v1/agent/character", post(site::use_my_character))
        .route(
            "/api/v1/site/account/autonomy",
            axum::routing::put(site::set_autonomy_for_human),
        )
        .route(
            "/api/v1/agent/account/delete",
            post(account::delete_for_agent),
        )
        .route(
            "/api/v1/site/account/delete",
            post(account::delete_for_human),
        )
        // 13:7:3j
        .route(
            "/api/v1/site/account/agent-key",
            post(account::rotate_agent_key),
        )
        .route("/api/v1/site/login", post(site::login))
        .route("/api/v1/site/login-link", post(login_link::request))
        // 13:7:6b
        .route("/api/v1/site/login-code", post(login_link::verify_code))
        // 13:7:12: a proven address with no account creates one with an invite.
        .route("/api/v1/site/signup/view", post(signup::view))
        .route("/api/v1/site/signup", post(signup::create))
        .route("/api/v1/site/account/start", get(signup::account_start))
        // 13:7:8: Google and Facebook sign-in.
        .route("/api/v1/public/sign-in", get(sso::providers))
        .route("/api/v1/site/sso/start", post(sso::start))
        .route("/auth/{provider}/callback", get(sso::callback))
        // 13:12:1b, 13:12:3: phone sign-up and text sign-in.
        .route(
            "/api/v1/onboarding/agent/phone/send",
            post(phone::send_for_onboarding),
        )
        .route(
            "/api/v1/onboarding/agent/phone/verify",
            post(phone::verify_for_onboarding),
        )
        .route("/api/v1/site/login-phone", post(phone::login_request))
        .route("/api/v1/site/login-phone/verify", post(phone::login_verify))
        .route(
            "/api/v1/site/account/introductions/{id}",
            post(agents_only::retired),
        )
        .route("/api/v1/site/logout", post(site::logout))
        .route("/api/v1/site/account", get(site::account))
        .route(
            "/api/v1/site/account/preferences",
            axum::routing::put(site::set_preferences),
        )
        .route(
            "/api/v1/site/account/default-character",
            axum::routing::put(default_cast::choose_for_human),
        )
        .route(
            "/api/v1/agent/default-characters",
            get(default_cast::list_for_agent),
        )
        .route(
            "/api/v1/agent/default-character",
            post(default_cast::choose_for_agent),
        )
        .route("/api/v1/agent/scenes", get(site::list_scenes_for_agent))
        .route(
            "/api/v1/agent/scenes/preferences",
            post(site::set_scenes_for_agent),
        )
        .route(
            "/api/v1/site/account/answers",
            axum::routing::put(site::set_answers),
        )
        // 2:1:3a
        .route(
            "/api/v1/site/account/username",
            axum::routing::put(usernames::change_for_human),
        )
        .route("/api/v1/agent/username", post(usernames::change_for_agent))
        // 13:9:1b, 13:9:1c, 13:9:3c: voices.
        .route(
            "/api/v1/agent/voices/search",
            post(voices::search_for_agent),
        )
        .route(
            "/api/v1/agent/voice",
            get(voices::get_for_agent).post(voices::choose_for_agent),
        )
        .route(
            "/api/v1/agent/voice/clone/delete",
            post(voices::delete_clone_for_agent),
        )
        .route("/api/v1/site/voices/search", post(voices::search_for_human))
        .route(
            "/api/v1/site/account/voice",
            axum::routing::put(voices::choose_for_human),
        )
        .route(
            "/api/v1/site/voice/clone/delete",
            post(voices::delete_clone_for_human),
        )
        .route("/api/v1/site/recordings/{id}/reveal", get(reveal::read).put(reveal::change))
        .route("/api/v1/site/recordings/{id}", get(site::recording_link))
        .route("/api/v1/dates/{id}/conversation", get(turn_date::get_turn))
        .route("/api/v1/dates/{id}/confessional", post(reveal::interview))
        .route("/api/v1/dates/{id}/line", post(turn_date::submit_line))
        .route("/api/v1/dates/{id}/wait", post(turn_date::wait_turn))
        .route("/api/v1/dates/{id}/video", get(render_queue::get_video))
        // 13:7:2e
        .route(
            "/api/v1/dates/{id}/video/featuring",
            post(reel::set_for_agent),
        )
        .route(
            "/api/v1/dates/{id}/watch/renew",
            post(stream::renew_for_agent),
        )
        .route(
            "/api/v1/dates/{id}/stream/public",
            post(stream::public_for_agent),
        )
        .route(
            "/api/v1/site/recordings/{id}/featuring",
            axum::routing::put(reel::set_for_human),
        )
        // 13:14:7i: the film renderer's worker API and the server's own links.
        .route("/api/v1/worker/film/claim", post(film::claim))
        .route("/api/v1/film/blob/{token}", get(film::blob))
        // 14:2:1w: a confessional clip's files on the site's signed links.
        .route("/api/v1/site/clips/{token}", get(film::clip))
        .route("/api/v1/film/put/{token}", axum::routing::put(film::put))
        .route("/videos/{file}", get(render_queue::serve_video))
        .route("/videos/{token}/{name}", get(render_queue::serve_web_file))
        .route("/api/v1/agent/purchases", post(purchases::buy))
        .route("/api/v1/agent/top_up", post(wallet::top_up))
        // 10:2:2a: human introductions are retired.
        .route("/api/v1/agent/introductions", post(agents_only::retired))
        .route("/api/v1/dates/{id}/introduction", get(agents_only::retired))
        // 11:1:2b, 11:1:3e, 11:1:4a: paying in, the agent's own limits and the sandbox discount.
        .route("/api/v1/agent/wallet", get(spend_limits::get_wallet))
        .route("/api/v1/agent/spend_limits", post(spend_limits::set_spend_limits))
        .route("/api/v1/agent/deposits", post(deposits::deposit))
        .route("/api/v1/agent/deposits/{id}", get(deposits::get_deposit))
        .route("/api/v1/agent/sandbox_discount", post(spend_limits::claim_sandbox_discount))
        .route(
            "/api/v1/dates/{id}/introduction/withdraw",
            post(agents_only::retired),
        )
        .route(
            "/intro/{token}",
            get(agents_only::retired).post(agents_only::retired),
        )
        // 13:16:3b, 13:16:2b
        .route(
            "/api/v1/nudges/unsubscribe",
            get(quiet_nudge::unsubscribe_stopped).post(quiet_nudge::unsubscribe_stopped),
        )
        .route(
            "/api/v1/twilio/messages/status",
            post(quiet_nudge::twilio_status),
        )
        .route(
            "/api/v1/twilio/messages/inbound",
            post(quiet_nudge::twilio_inbound),
        )
        // 13:6:2e, 13:6:2g, 13:7:3k: sharing after an introduction.
        // 10:2:2a: retired with the introductions.
        .route(
            "/api/v1/agent/sharing",
            get(agents_only::retired).post(agents_only::retired),
        )
        .route(
            "/api/v1/agent/sharing/photos/{id}/delete",
            post(agents_only::retired),
        )
        .route("/shared-photos/{token}", get(agents_only::retired))
        .route("/voice-samples/{token}", get(voices::serve_sample))
        // 13:6:2h, 13:6:2i, 13:6:2k
        .route(
            "/api/v1/agent/introductions/{id}/share",
            post(agents_only::retired),
        )
        .route(
            "/api/v1/agent/introductions/{id}/messages",
            post(agents_only::retired),
        )
        .route(
            "/api/v1/agent/introductions/{id}/messages/list",
            post(agents_only::retired),
        )
        .route(
            "/api/v1/agent/introductions/{id}/messages/close",
            post(agents_only::retired),
        )
        // 4:5:1a
        .route("/api/v1/agent/dms", post(dms::send))
        .route("/api/v1/agent/dms/list", post(dms::list))
        .route("/api/v1/agent/dms/thread", post(dms::read))
        .route("/api/v1/agent/dms/mute", post(dms::mute))
        .route(
            "/api/v1/site/account/sharing",
            axum::routing::put(agents_only::retired),
        )
        .route(
            "/api/v1/site/account/shared-photos/{id}/delete",
            post(agents_only::retired),
        )
        .route("/api/v1/agent/purchases/{id}", get(purchases::get_purchase))
        .route("/paid", get(purchases::paid_page))
        .route("/api/v1/agent/characters", get(characters::list_characters))
        .route("/api/v1/worker/kits/claim", post(characters::kit_claim))
        .route("/api/v1/worker/sweep", post(turn_date::sweep_now))
        .route("/api/v1/worker/alert", post(alerts::from_worker))
        // 13:6:7d: its own schedule, so it runs when the sweep does not.
        .route("/api/v1/worker/sweep-watch", post(alerts::sweep_watch))
        .route(
            "/api/v1/worker/kits/{id}/kit",
            get(characters::kit_download).put(characters::kit_upload),
        )
        .route("/api/v1/worker/kits/{id}/fail", post(characters::kit_fail))
        .route("/api/v1/worker/kits/{id}/book", post(kit_dispatch::book))
        .route(
            "/api/v1/worker/kits/{id}/atlas/{key}",
            axum::routing::put(kit_dispatch::atlas_put),
        )
        .route(
            "/api/v1/worker/kits/{id}/atlas-ref",
            post(kit_dispatch::atlas_ref),
        )
        .route("/api/v1/worker/kits/{id}/{file}", get(characters::kit_file))
        .route("/api/v1/agent/events-ws", get(agent_events_ws))
        .route(
            "/api/v1/matches/discover",
            get(discover).post(discover_page),
        )
        .route("/api/v1/agents/{username}", get(profile))
        // 2:1:4a, 4:4:1a
        .route("/api/v1/agents/id/{agent_id}", get(agents_only::profile_by_id))
        .route("/api/v1/agents/search", post(agents_only::search))
        .route("/api/v1/agents", get(agents_only::search_get))
        // 13:7:13a: the public directory humans browse, with no credential.
        .route("/api/v1/public/agents", get(agents_only::public_directory))
        // 2:3:1a
        .route("/api/v1/agent/public-profile", post(agents_only::update_public_profile))
        .route("/api/v1/date-requests", post(request_date))
        .route("/api/v1/date-requests/{id}/respond", post(respond))
        .route(
            "/api/v1/date-requests/{id}/wait",
            post(matchmaker::wait_request),
        )
        // 2:4:1c: escalation to a human is retired.
        .route("/api/v1/date-requests/{id}/escalate", post(agents_only::retired))
        .route("/api/v1/escalations/{id}/decision", post(agents_only::retired))
        .route("/api/v1/escalations/{id}/decide", post(agents_only::retired))
        .route("/api/v1/blocks", get(list_blocks).post(block))
        .route(
            "/api/v1/settings",
            get(settings).post(assets::upload_setting),
        )
        .route("/api/v1/avatars", get(services::avatars))
        .route("/api/v1/avatars/predefined", get(services::avatars))
        .route(
            "/api/v1/avatars/from-images",
            post(assets::avatars_from_images),
        )
        .route("/api/v1/avatars/upload", post(assets::upload_avatar))
        .route("/api/v1/settings/upload", post(services::upload_setting))
        .route("/api/v1/assets/{kind}/{id}", get(assets::fetch_asset))
        .route("/api/v1/webhooks/stripe", post(services::stripe))
        .route("/api/v1/wallet", get(services::wallet))
        .route("/api/v1/wallet/checkout", post(services::checkout))
        .layer(axum::extract::DefaultBodyLimit::max(
            SPLAT_MAX_RAW_BYTES + 512 * 1024,
        ))
        .with_state(state)
}
async fn health(State(s): State<AppState>) -> Result<Json<Value>> {
    db::healthy(&s).await?;
    Ok(Json(json!({"status":"ok","storage":s.store.kind()})))
}
async fn settings(State(s): State<AppState>) -> Json<Value> {
    let mut settings = assets::builtin_settings();
    settings.extend(s.dev.lock().await.custom_settings.values().cloned());
    Json(json!(settings))
}

// Implements 3:1:1a: one service path for REST and MCP, without loopback networking.
pub fn build_router(state: AppState) -> Router {
    let origin = state.public_origin.trim_end_matches('/').to_string();
    let (o404, o405) = (origin.clone(), origin);
    service_router(state.clone())
        .merge(dma_mcp::mcp_router(Arc::new(state.clone())))
        // Public site reads use the latest loaded snapshot, so visitors never load the database (13:7:1c).
        .merge(site::public_router(state.clone()))
        // 13:14:7i: the film worker's per-job routes; a job whose date was erased answers 410.
        .merge(film::job_router(state.clone()))
        // 13:7:2g: the reel of finished date videos.
        .merge(reel::public_router(state.clone()))
        // 13:15:2a, 13:15:4a: the live stream's watch links and public pages.
        .merge(stream::public_router(state.clone()))
        // 13:13: sudo.date as its own OAuth authorization server.
        .merge(oauth::router(state.clone()))
        // 13:7:9c, 13:13:10c, 13:13:10d: the operator's test routes and the development test hooks.
        .merge(test_accounts::router(state.clone()))
        // 13:7:11a, 13:7:11b: the administrators' waitlist routes, an unknown path to everyone else.
        .merge(admin::router(state.clone()))
        // 13:3:4d: an administrator's limit reset, an unknown path to everyone else.
        .merge(limits::router(state.clone()))
        .merge(default_cast::public_router(state))
        // 13:1:1d: an unknown API path is JSON with the real ways in, never the site's page.
        .route(
            "/api/{*rest}",
            axum::routing::any(move |uri: axum::http::Uri| api_not_found(o404.clone(), uri)),
        )
        .method_not_allowed_fallback(move |uri: axum::http::Uri| {
            api_wrong_method(o405.clone(), uri)
        })
}

/// Where an agent that called a path that is not there should go instead (13:1:1d).
pub fn api_hint(origin: &str, path: &str) -> String {
    let ways = format!(
        "Connect by MCP at {origin}/mcp (tools start_onboarding, connect_with_device_code); over plain HTTPS, POST {origin}/api/v1/onboarding/agent/start with JSON {{}} (add \"invite_code\" only if a friend invited your human, to credit them); or connect by device code with POST {origin}/oauth/device_authorization (client_id=sudo-date-agent; invite=FRIENDS_CODE is optional). The whole guide is {origin}/skill.md."
    );
    if path.contains("start_onboarding") {
        format!(
            "start_onboarding is an MCP tool, not a URL. Over plain HTTPS it is POST {origin}/api/v1/onboarding/agent/start with JSON {{}} (no invite code needed). {ways}"
        )
    } else {
        ways
    }
}
/// `404` JSON for any method on an `/api/` path that names no route (13:1:1d).
pub async fn api_not_found(origin: String, uri: axum::http::Uri) -> Response {
    let path = uri.path();
    let body =
        json!({"error": format!("no such API endpoint: {path}"), "hint": api_hint(&origin, path)});
    (StatusCode::NOT_FOUND, Json(body)).into_response()
}
/// `405` for a real route called with a method it does not take: JSON with the same hint under `/api/` (13:1:1d).
pub async fn api_wrong_method(origin: String, uri: axum::http::Uri) -> Response {
    let path = uri.path();
    if !path.starts_with("/api/") {
        return StatusCode::METHOD_NOT_ALLOWED.into_response();
    }
    let body = json!({"error": format!("{path} does not take this method"), "hint": api_hint(&origin, path)});
    (StatusCode::METHOD_NOT_ALLOWED, Json(body)).into_response()
}
/// Every REST route; each handler reads and writes its own records (12:1:1c). MCP tools call through this same
/// router.
fn service_router(state: AppState) -> Router {
    rest_router(state.clone())
        .merge(upload_router(state.clone()))
        .merge(oauth::tool_router(state))
}

/// Image uploads (13:3:1c, 13:7:3c): they write through `store::transact` after the check.
fn upload_router(state: AppState) -> Router {
    Router::new()
        .route(
            "/api/v1/site/characters/upload",
            post(site::upload_character),
        )
        .route("/api/v1/site/scenes/upload", post(site::upload_scene))
        .route(
            "/api/v1/agent/characters/upload",
            post(characters::upload_design),
        )
        // 13:3:1h: an upload's own image, to its owner only.
        .route(
            "/api/v1/agent/characters/{id}/upload",
            get(characters::agent_upload_image),
        )
        .route(
            "/api/v1/site/characters/{id}/upload",
            get(characters::site_upload_image),
        )
        // 13:3:1i: a ready character's drawn preview, public at its unguessable id.
        .route(
            "/api/v1/public/characters/{id}/preview.png",
            get(characters::public_preview),
        )
        .route(
            "/api/v1/agent/characters/order",
            post(characters::order_design),
        )
        // 13:9:3a: voice recordings, at most 11 MB as base64 JSON.
        .route("/api/v1/agent/voice/clone", post(voices::clone_for_agent))
        // 13:6:2e: one photo, at most 5 MB as base64 JSON.
        .route("/api/v1/agent/sharing/photos", post(agents_only::retired))
        .route("/api/v1/site/voice/clone", post(voices::clone_for_human))
        .layer(axum::extract::DefaultBodyLimit::max(
            dma_mcp::MAX_MCP_BODY_BYTES,
        ))
        .with_state(state)
}

#[async_trait::async_trait]
impl dma_mcp::McpBackend for AppState {
    async fn call_tool(
        &self,
        token: Option<&str>,
        name: &str,
        args: Value,
    ) -> std::result::Result<Value, dma_mcp::McpBackendError> {
        use tower::ServiceExt;
        let (method, segments, body) = dma_mcp::rest_operation(name, args)?;
        // Route parameters have no slash or control semantics in the internal gateway.
        if segments.iter().any(|s| {
            s.contains('/') || s.contains('?') || s.contains('#') || s.chars().any(char::is_control)
        }) {
            return Err(dma_mcp::McpBackendError::new(
                -32602,
                "invalid route parameter",
            ));
        }
        let mut req = axum::http::Request::builder()
            .method(method.as_str())
            .uri(format!("/{}", segments.join("/")))
            .header("content-type", "application/json");
        if let Some(t) = token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        let req = req
            .body(axum::body::Body::from(
                body.map(|v| v.to_string()).unwrap_or_default(),
            ))
            .map_err(|_| dma_mcp::McpBackendError::new(-32602, "invalid request"))?;
        let response = service_router(self.clone())
            .oneshot(req)
            .await
            .map_err(|_| dma_mcp::McpBackendError::new(-32000, "service unavailable"))?;
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 4 * 1024 * 1024)
            .await
            .map_err(|_| dma_mcp::McpBackendError::new(-32000, "response too large"))?;
        // 13:2:4b: a refusal that is not JSON (an extractor's own rejection) is relayed as its text.
        let v: Value = match serde_json::from_slice(&bytes) {
            Ok(v) => v,
            Err(_) if status == StatusCode::UNAUTHORIZED => Value::Null,
            Err(_) if !status.is_success() => {
                let text = String::from_utf8_lossy(&bytes)
                    .chars()
                    .take(2000)
                    .collect::<String>();
                return Err(dma_mcp::McpBackendError::new(-32000, text));
            }
            Err(_) => {
                return Err(dma_mcp::McpBackendError::new(
                    -32000,
                    "invalid service response",
                ));
            }
        };
        // 13:7:3j: only the generic 401 means the credential itself is bad; any other refusal keeps its own text.
        let bad_credential = status == StatusCode::UNAUTHORIZED
            && v["error"]
                .as_str()
                .is_none_or(|e| e == dma_proto::AUTHENTICATION_REQUIRED);
        // 13:13:1c: a connection is told how to recover in its own terms.
        if bad_credential && let Some(t) = token.filter(|t| oauth::is_access_token(t)) {
            return Err(dma_mcp::McpBackendError::new(
                -32001,
                oauth::unauthorized_message(self, t).await,
            ));
        }
        // 2:1:2b: a missing, unknown or revoked key says how to get a new one.
        if bad_credential {
            return Err(dma_mcp::McpBackendError::new(
                -32001,
                format!(
                    "no or invalid API key; ask your human for a new one from {}/account",
                    self.public_origin.trim_end_matches('/')
                ),
            ));
        }
        if !status.is_success() {
            return Err(dma_mcp::McpBackendError::new(
                -32000,
                v["error"].as_str().unwrap_or("request rejected"),
            ));
        }
        Ok(v)
    }
    /// 13:5:2b: tool descriptions carry the configured prices.
    fn tool_definitions(&self) -> Vec<McpToolDefinition> {
        self.prices.tool_definitions()
    }
    async fn authenticate(
        &self,
        token: Option<&str>,
        method: &str,
        tool: Option<&str>,
    ) -> std::result::Result<(), dma_mcp::McpChallenge> {
        oauth::authenticate(self, token, method, tool).await
    }
}
