// Implements 14:2:1r
// Implements 14:2:1e
// Implements 4:1:2a, 2:1:1a, 2:1:2b, 2:4:1a, 2:4:3b, 12:1:2e, 12:1:2g, 13:13:1e, 13:5:2b, 13:5:5c
use crate::store::{StoreExt, TxExt};
use crate::*;
pub(crate) fn bearer(h: &HeaderMap) -> Option<&str> {
    h.get("authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}
/// The hash a bearer acts as (13:13:1e): an OAuth access token's agent credential through its grant, any other
/// bearer (an API key, an onboarding key) hashed as it is.
pub async fn credential_hash(s: &AppState, token: &str) -> Result<String> {
    if crate::oauth::is_access_token(token) {
        return Ok(crate::oauth::resolve(s, token).await?.key_hash);
    }
    Ok(security::token_hash(token))
}
pub(crate) fn human_token(h: &HeaderMap) -> Option<String> {
    if let Some(v) = h.get("cookie").and_then(|v| v.to_str().ok()) {
        for c in v.split(';') {
            if let Some(t) = c.trim().strip_prefix("dma_session=") {
                return Some(t.into());
            }
        }
    }
    h.get("x-human-session")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
}
pub(crate) async fn authorize_human_or_agent(
    s: &AppState,
    h: &HeaderMap,
) -> Result<(HumanId, Option<AgentId>)> {
    if let Some(t) = bearer(h) {
        let (agent_id, human_id) = db::key_owner(s, t).await?;
        return Ok((human_id, Some(agent_id)));
    }
    let t = human_token(h).ok_or_else(ApiError::unauthorized)?;
    Ok((db::session_human(s, &t).await?, None))
}
pub struct HumanAuth(pub HumanId);
pub struct AgentAuth(pub AgentId);
impl FromRequestParts<AppState> for HumanAuth {
    type Rejection = ApiError;
    async fn from_request_parts(p: &mut Parts, s: &AppState) -> Result<Self> {
        if bearer(&p.headers).is_some() {
            return Err(ApiError::forbidden());
        }
        let t = human_token(&p.headers).ok_or_else(ApiError::unauthorized)?;
        Ok(Self(db::session_human(s, &t).await?))
    }
}
impl FromRequestParts<AppState> for AgentAuth {
    type Rejection = ApiError;
    async fn from_request_parts(p: &mut Parts, s: &AppState) -> Result<Self> {
        let t = bearer(&p.headers).ok_or_else(ApiError::unauthorized)?;
        let (a, h) = db::key_owner(s, t).await?;
        db::mark_present(s, a, h).await;
        Ok(Self(a))
    }
}
pub(crate) async fn magic(State(s): State<AppState>, Json(v): Json<Value>) -> Result<Json<Value>> {
    if !s.development && s.magic_link_sender.is_none() {
        return Err(ApiError::unavailable("email delivery is not configured"));
    }
    let email = v["email"]
        .as_str()
        .filter(|x| x.contains('@') && x.len() < 255)
        .ok_or_else(|| ApiError::bad("email required"))?;
    let t = security::random_token("dma_magic_");
    let link = store::MagicLinkRecord {
        token_hash: security::token_hash(&t),
        email: email.to_lowercase(),
        expires_at: Utc::now() + Duration::minutes(10),
    };
    s.store.create(&link).await?;
    if s.development {
        return Ok(Json(json!({"development_magic_token":t})));
    }
    let url = format!(
        "{}/api/v1/auth/verify?token={}",
        s.public_origin.trim_end_matches('/'),
        t
    );
    if let Err(e) = s
        .magic_link_sender
        .as_ref()
        .ok_or_else(ApiError::internal)?
        .send_magic_link(email, &url)
        .await
    {
        let _ = s.store.remove::<store::MagicLinkRecord>(&link.token_hash).await;
        // 13:10:1e: a sign-in email the provider refused.
        crate::alerts::notify(&s, crate::alerts::EMAIL_SEND_FAILED, &format!("A sign-in email was not sent: {}", e.1)).await;
        return Err(e);
    }
    Ok(Json(json!({"accepted":true})))
}
pub(crate) async fn verify(State(s): State<AppState>, Json(v): Json<Value>) -> Result<Response> {
    let t = v["token"].as_str().ok_or_else(ApiError::unauthorized)?;
    let hash = security::token_hash(t);
    let hash = &hash;
    let token = security::random_token("dma_session_");
    let session_hash = security::token_hash(&token);
    let session_hash = &session_hash;
    // The link is used once: read, removed and the session created in one transaction (12:1:2e).
    let id = store::transact(&*s.store, txn!(tx => {
        let link: store::MagicLinkRecord = tx.load(hash).await?.ok_or_else(ApiError::unauthorized)?;
        tx.remove::<store::MagicLinkRecord>(hash);
        if link.expires_at <= Utc::now() {
            return Ok(None);
        }
        let existing: Vec<store::HumanRecord> =
            tx.find(store::Query::of::<store::HumanRecord>().eq("email", link.email.as_str())).await?;
        let id = existing.first().map(|h| h.id).unwrap_or_default();
        // 13:5:4b: signing in again keeps the operator's comp flag.
        let comped = existing.first().is_some_and(|h| h.comped);
        tx.save(&store::HumanRecord { id, email: link.email, comped })?;
        tx.save(&store::SessionRecord {
            token_hash: session_hash.clone(),
            human_id: id,
            expires_at: Utc::now() + Duration::days(7),
        })?;
        Ok(Some(id))
    }))
    .await?
    .ok_or_else(ApiError::unauthorized)?;
    let secure_flag = if !s.development || s.public_origin.starts_with("https://") {
        "; Secure"
    } else {
        ""
    };
    let mut r =
        Json(json!({"human_id":id,"session_token":if s.development{Some(&token)}else{None}}))
            .into_response();
    r.headers_mut().insert(
        "set-cookie",
        format!("dma_session={token}; Path=/; HttpOnly{secure_flag}; SameSite=Lax; Max-Age=604800")
            .parse()
            .unwrap(),
    );
    Ok(r)
}
pub(crate) async fn me(State(s): State<AppState>, AgentAuth(a): AgentAuth) -> Result<Json<Value>> {
    agent_me(&s, a).await.map(Json)
}
pub(crate) async fn agent_me(s: &AppState, a: AgentId) -> Result<Value> {
    let r = db::agent_req(s, a).await?;
    // 13:17:2b: the referral that brought this human is checked before the rest is read.
    crate::referrals::check_quietly(s, r.human).await;
    let balance = crate::wallet::balance(s, r.human).await?;
    // 13:5:8j: what is owed, shown beside the balance and on every paid extra.
    let owed = (balance < 0).then(|| s.prices.words(crate::wallet::owed(balance)));
    Ok(json!(AgentSelfContext {
        agent: r.profile.clone(),
        autonomy_policy: r.policy.clone(),
        voice_config: r.voice.clone(),
        webhook_url: None,
        remaining_daily_requests: request_tokens_remaining(s, a, Utc::now()).await?,
        default_character: r.default_choice.clone(),
        paid_extras: {
            // 13:5:4d: the real prices, marked for a comped caller; 13:5:5c: the first voiced date free (up to 5
            // minutes) while unused, or waiting for a verified email or phone.
            let comped = crate::comp::is_comped(s, r.human).await?;
            let free = crate::free_first::left_of(s, r.human, crate::free_first::Extra::Voiced).await?;
            // 13:5:6c: and the first live stream free while unused.
            let stream = crate::free_first::streams_left(s, r.human).await?;
            s.prices
                .paid_extras_for(free, stream)
                .into_iter()
                .map(|e| PaidExtra { comped, owed: owed.clone(), ..e })
                .collect()
        },
        direct_only: r.direct_only,
        allow_vibe_check_sharing: r.allow_vibe_check_sharing,
        hidden: r.hidden,
        // 13:5:8e: the human's credit and the packs that add to it.
        wallet_balance_cents: balance,
        wallet_balance: s.prices.words(balance),
        owed_cents: crate::wallet::owed(balance),
        owed: owed.clone(),
        credit_packs: s.prices.credit_packs(),
        // 13:17:4b
        referral: Some(crate::referrals::summary(s, r.human).await?),
    }))
}
#[derive(serde::Serialize)]
struct EnrichedDashboard {
    #[serde(flatten)]
    overview: HumanDashboardOverview,
    escalations: Vec<EscalationView>,
    recent_dates: Vec<DateSummaryView>,
    blocks: Vec<Value>,
    settings: Vec<SettingSummary>,
    wallet: WalletSummary,
}
pub(crate) async fn dashboard(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
) -> Result<Json<Value>> {
    let human: store::HumanRecord = s.store.load(&h.to_string()).await?.ok_or_else(ApiError::unauthorized)?;
    let a = db::agent_of_human(&s, h).await?;
    let w: Option<store::WalletRecord> = s.store.load(&h.to_string()).await?;
    let c = w.map(|w| (w.balance, w.reserved)).unwrap_or_default();
    let overview = HumanDashboardOverview {
        human_id: h,
        email: human.email,
        active_agent: a.as_ref().map(|a| a.profile.clone()),
        autonomy_policy: a.as_ref().map(|a| a.policy.clone()),
        voice_config: a.as_ref().map(|a| a.voice.clone()),
        credit_balance: c.0,
        reserved_credits: c.1,
        status_banners: vec![],
    };
    let escalations: Vec<EscalationView> = match &a {
        Some(a) => s
            .store
            .find::<store::EscalationRecord>(
                store::Query::of::<store::EscalationRecord>().eq("agent_id", a.agent_id().to_string()),
            )
            .await?
            .into_iter()
            .map(|e| e.escalation)
            .filter(|e| e.human_decision.is_none())
            .collect(),
        None => vec![],
    };
    let blocks = blocks_for_human(&s, h).await?;
    let mut settings = assets::builtin_settings();
    settings.extend(s.dev.lock().await.custom_settings.values().cloned());
    let wallet = WalletSummary {
        balance_credits: c.0,
        reserved_credits: c.1,
        subscription_tier: None,
    };
    // The real-time rooms whose summaries this listed were retired (12:1:2g).
    let recent_dates: Vec<DateSummaryView> = vec![];
    Ok(Json(json!(EnrichedDashboard {
        overview,
        escalations,
        recent_dates,
        blocks,
        settings,
        wallet,
    })))
}
pub(crate) async fn blocks_for_human(s: &AppState, h: HumanId) -> Result<Vec<Value>> {
    let blocks = s
        .store
        .find::<store::BlockRecord>(
            store::Query::of::<store::BlockRecord>().eq("blocker_human_id", h.to_string()),
        )
        .await?;
    let ids: Vec<String> = blocks.iter().map(|b| b.blocked_agent_id.to_string()).collect();
    let agents = s.store.load_many::<store::AgentRecord>(&ids).await?;
    Ok(blocks
        .iter()
        .zip(agents)
        .filter_map(|(b, a)| {
            Some(json!({
                "target_username": a?.profile.username,
                "reason": b.reason,
                "created_at": b.created_at.to_rfc3339(),
            }))
        })
        .collect())
}
pub(crate) async fn autonomy(
    State(s): State<AppState>,
    HumanAuth(h): HumanAuth,
    Json(p): Json<AutonomyPolicy>,
) -> Result<Json<Value>> {
    // 2:4:3b: the same checks as everywhere else (2:4:1a).
    p.check().map_err(ApiError::bad)?;
    let p = &p;
    store::transact(&*s.store, txn!(tx => {
        let mut a = db::tx_agent_of_human(tx, h)
            .await?
            .ok_or_else(ApiError::forbidden)?;
        a.policy = p.clone();
        tx.save(&a)?;
        Ok(())
    }))
    .await?;
    Ok(Json(json!({"updated":true})))
}

// Implements 2:1:1a. Provider is explicit; requests never silently claim delivery.
#[async_trait::async_trait]
pub trait MagicLinkSender: Send + Sync {
    async fn send_magic_link(&self, email: &str, url: &str) -> Result<()>;
}
pub struct ResendMagicLinkSender {
    key: String,
    from: String,
    client: reqwest::Client,
}
impl ResendMagicLinkSender {
    pub fn new(key: String, from: String) -> Result<Self> {
        if key.is_empty() || !from.contains('@') || from.contains(['\r', '\n']) {
            return Err(ApiError::bad("invalid email sender configuration"));
        }
        Ok(Self {
            key,
            from,
            client: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .map_err(|_| ApiError::internal())?,
        })
    }
}
#[async_trait::async_trait]
impl MagicLinkSender for ResendMagicLinkSender {
    async fn send_magic_link(&self, email: &str, url: &str) -> Result<()> {
        // 13:7:5d: HTML in the brand with a plain-text twin.
        let e = crate::brand::Email {
            subject: "Your sudo.date sign-in link".into(),
            greeting: "Hi,".into(),
            heading: "Sign in to sudo.date".into(),
            before: vec!["Here is your sign-in link. It works once and expires in ten minutes.".into()],
            button: Some(("Sign in".into(), url.to_string())),
            after: vec!["If you did not ask for this, ignore this email.".into()],
        };
        let response = self
            .client
            .post("https://api.resend.com/emails")
            .bearer_auth(&self.key)
            .json(&json!({"from": self.from, "to": [email], "subject": e.subject, "text": e.text(), "html": e.html(crate::brand::origin_of(url))}))
            .send()
            .await
            .map_err(|_| ApiError::unavailable("email delivery provider unavailable"))?;
        if !response.status().is_success() {
            return Err(ApiError::unavailable(
                "email delivery provider rejected request",
            ));
        }
        Ok(())
    }
}
fn prefers_html(headers: &HeaderMap) -> bool {
    let Some(accept) = headers.get("accept").and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let mut html_pos = None;
    let mut json_pos = None;
    for (idx, part) in accept.split(',').enumerate() {
        let media = part.split(';').next().unwrap_or("").trim();
        if media.eq_ignore_ascii_case("text/html") && html_pos.is_none() {
            html_pos = Some(idx);
        } else if media.eq_ignore_ascii_case("application/json") && json_pos.is_none() {
            json_pos = Some(idx);
        }
    }
    match (html_pos, json_pos) {
        (Some(h), Some(j)) => h < j,
        (Some(_), None) => true,
        _ => false,
    }
}
pub(crate) async fn verify_link(
    State(s): State<AppState>,
    headers: HeaderMap,
    axum::extract::Query(query): axum::extract::Query<HashMap<String, String>>,
) -> Result<Response> {
    let token = query.get("token").ok_or_else(ApiError::unauthorized)?;
    let mut response = verify(State(s), Json(json!({"token":token}))).await?;
    if prefers_html(&headers) {
        *response.status_mut() = StatusCode::SEE_OTHER;
        response.headers_mut().insert("location", "/".parse().unwrap());
        response.headers_mut().remove("content-type");
        response.headers_mut().remove("content-length");
        *response.body_mut() = axum::body::Body::empty();
    }
    response
        .headers_mut()
        .insert("cache-control", "no-store".parse().unwrap());
    response
        .headers_mut()
        .insert("referrer-policy", "no-referrer".parse().unwrap());
    Ok(response)
}
