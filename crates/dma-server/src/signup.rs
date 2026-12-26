// Implements 13:7:12, 13:7:12a, 13:7:12b, 13:7:12c, 13:7:12d, 13:7:12e, 13:7:12f — signing in with an address that
// has no account leads into creating one: a sealed, short-lived pending sign-up that only its token reaches, the
// screen that shows the proven address, and the account made with an invite through the consent page's own steps.
use crate::site::client_addr;
use crate::store::{
    ContactCardRecord, LoginEmailRecord, LoginIdentityRecord, PendingIdentity, PendingSignupRecord, StoreExt, TxExt,
};
use crate::*;

/// How long a pending sign-up from Google or Facebook lasts (13:7:12a).
pub const SSO_MINUTES: i64 = 30;
/// Views of the screen a client address may make per hour (13:7:12d).
const VIEWS_PER_CLIENT: u32 = 30;
const HOUR: std::time::Duration = std::time::Duration::from_secs(3600);

/// A lapsed, used or unknown sign-up token (13:7:12d).
pub const EXPIRED: &str = "That sign-up link has expired. Sign in again with your email or Google to get a new one.";
/// 13:7:12e: the page's words.
pub const NEED_INVITE: &str = "You need an invite code to create an account. Enter it above, or join the waitlist if you don't have one.";
pub const BAD_INVITE: &str = "That invite code isn't valid. Check it with whoever invited you.";
pub const BANNED: &str = "This address can't be used for a sudo.date account.";
pub const EXISTS: &str = "There's already a sudo.date account for this address. Sign in instead.";

/// The record a sealed address is bound to: the first 16 bytes of its token's hash.
fn bound_to(token_hash: &str) -> uuid::Uuid {
    let mut b = [0u8; 16];
    for (i, x) in hex::decode(token_hash).unwrap_or_default().into_iter().take(16).enumerate() {
        b[i] = x;
    }
    uuid::Uuid::from_bytes(b)
}

/// A new pending sign-up for a proven, well-formed address (13:7:12a), not yet stored, and its token.
pub fn new_pending(
    s: &AppState,
    address: &str,
    identity: Option<PendingIdentity>,
    minutes: i64,
) -> Result<(String, PendingSignupRecord)> {
    let address = crate::waitlist::normalise_email(address).ok_or_else(|| ApiError::bad("please enter a valid email address"))?;
    let email_hash = crate::login_link::email_hash(s, &address).ok_or_else(|| ApiError::bad("please enter a valid email address"))?;
    let token = security::random_token("dma_signup_");
    let token_hash = security::token_hash(&token);
    let sealed_email = s.cipher.seal(bound_to(&token_hash), crate::crypto::SIGNUP, address.as_bytes())?;
    let rec = PendingSignupRecord {
        token_hash,
        email_hash,
        sealed_email,
        identity,
        human_id: None,
        expires_at: Utc::now() + Duration::minutes(minutes),
    };
    Ok((token, rec))
}

/// The pending sign-up's address, unsealed.
fn address_of(s: &AppState, r: &PendingSignupRecord) -> Result<String> {
    let b = s.cipher.open(bound_to(&r.token_hash), crate::crypto::SIGNUP, &r.sealed_email)?;
    String::from_utf8(b).map_err(|_| ApiError::internal())
}

fn gone() -> ApiError {
    ApiError(StatusCode::UNAUTHORIZED, EXPIRED.into())
}

async fn live(s: &AppState, token: &str) -> Result<PendingSignupRecord> {
    match s.store.load::<PendingSignupRecord>(&security::token_hash(token.trim())).await? {
        Some(r) if r.expires_at > Utc::now() => Ok(r),
        _ => Err(gone()),
    }
}

/// 13:7:12b: a verified Google or Facebook email with no account, from the account page. Answers where the browser
/// goes, or `None` when the person is to be told `unknown` (a suspended address, or a login that already names
/// someone).
pub async fn from_identity(s: &AppState, provider: &str, identity_hash: String, email: &str) -> Result<Option<String>> {
    if crate::waitlist::normalise_email(email).is_none() || crate::strikes::is_banned(&*s.store, &s.ban_key, email).await? {
        return Ok(None);
    }
    if s.store.load::<LoginIdentityRecord>(&identity_hash).await?.is_some() {
        return Ok(None);
    }
    let identity = PendingIdentity { identity_hash, provider: provider.to_string() };
    let (token, rec) = new_pending(s, email, Some(identity), SSO_MINUTES)?;
    s.store.create(&rec).await?;
    Ok(Some(format!("/account#signup={token}")))
}

/// `POST /api/v1/site/signup/view` (13:7:12d): the proven address and whether an invite is needed.
pub(crate) async fn view(State(s): State<AppState>, h: HeaderMap, Json(r): Json<SignupViewRequest>) -> Result<Json<SignupView>> {
    crate::oauth::same_origin(&s, &h)?;
    if !s.site.allow("signup-view", &client_addr(&h), VIEWS_PER_CLIENT, HOUR) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many tries; please wait a while".into()));
    }
    let p = live(&s, &r.token).await?;
    Ok(Json(SignupView { email: address_of(&s, &p)?, invite_only: crate::invites::invite_only(&s).await? }))
}

/// An invite refusal worded for this screen (13:7:12e); a used or expired personal invite passes through.
fn invite_refusal(e: ApiError, code: Option<&str>) -> ApiError {
    match e {
        ApiError(StatusCode::FORBIDDEN, m) if m.contains("invite_code") => {
            let m = if code.is_none_or(|c| c.trim().is_empty()) { NEED_INVITE } else { BAD_INVITE };
            ApiError(StatusCode::FORBIDDEN, m.into())
        }
        e => e,
    }
}

/// `POST /api/v1/site/signup` (13:7:12e): the account a pending sign-up proved, made with an invite through the
/// consent page's own steps, and a session for it; a second submit signs in to the same account.
pub(crate) async fn create(State(s): State<AppState>, h: HeaderMap, Json(r): Json<SiteSignup>) -> Result<Json<SiteSession>> {
    crate::oauth::same_origin(&s, &h)?;
    let pending = live(&s, &r.token).await?;
    let email = address_of(&s, &pending)?;
    let code = r.invite_code.clone().map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
    let inv = match pending.human_id {
        Some(_) => None,
        None => {
            if !s.site.allow("oauth-signup", &client_addr(&h), crate::oauth::SIGNUPS_PER_HOUR, HOUR) {
                return Err(crate::oauth::too_many_signups());
            }
            Some(crate::onboarding::check_invite(&s, code.as_deref()).await.map_err(|e| invite_refusal(e, code.as_deref()))?)
        }
    };
    let new = HumanId::new();
    let (mut hr, mut o) = crate::onboarding::new_draft(new, security::token_hash(&security::random_token("dma_sk_")));
    hr.email = email.clone();
    crate::onboarding::put_email_on_draft(&s, &mut o, &email)?;
    let card = HumanContactCard {
        full_name: String::new(),
        email: email.clone(),
        phone: None,
        instagram_or_socials: None,
        intro_note: String::new(),
    };
    let encrypted = s.cipher.encrypt(new.0, &card)?;
    let session_token = security::random_token("dma_site_");
    let expires_at = Utc::now() + Duration::days(crate::site::SITE_SESSION_DAYS);
    let (th, sh, hr, o, inv, encrypted, email_ref, key) =
        (&pending.token_hash, &security::token_hash(&session_token), &hr, &o, &inv, &encrypted, &email, &s.ban_key);
    let (human, made) = store::transact(&*s.store, txn!(tx => {
        let Some(mut p) = tx.load::<PendingSignupRecord>(th).await? else { return Err(gone()) };
        if p.expires_at <= Utc::now() {
            return Err(gone());
        }
        let (human, made) = match (p.human_id, inv) {
            (Some(h), _) => (h, false),
            (None, None) => return Err(gone()),
            (None, Some(inv)) => {
                if crate::strikes::tx_is_banned(tx, key, email_ref).await? {
                    return Err(ApiError(StatusCode::FORBIDDEN, BANNED.into()));
                }
                if tx.load::<LoginEmailRecord>(&p.email_hash).await?.is_some() {
                    return Err(ApiError(StatusCode::CONFLICT, EXISTS.into()));
                }
                if let Some(i) = &p.identity
                    && tx.load::<LoginIdentityRecord>(&i.identity_hash).await?.is_some()
                {
                    return Err(ApiError(StatusCode::CONFLICT, EXISTS.into()));
                }
                // 13:6:3c, 13:6:3e, 13:17:1d: the invite used, a test account marked, a referral attributed.
                crate::onboarding::tx_begin_draft(tx, inv, hr, o, true).await?;
                tx.create(&ContactCardRecord { human_id: hr.id, encrypted: encrypted.clone() })?;
                tx.create(&LoginEmailRecord { email_hash: p.email_hash.clone(), human_id: hr.id })?;
                if let Some(i) = &p.identity {
                    tx.create(&LoginIdentityRecord { identity_hash: i.identity_hash.clone(), provider: i.provider.clone(), human_id: hr.id })?;
                }
                p.human_id = Some(hr.id);
                tx.save(&p)?;
                (hr.id, true)
            }
        };
        tx.save(&store::SessionRecord { token_hash: sh.clone(), human_id: human, expires_at })?;
        Ok((human, made))
    }))
    .await?;
    if made {
        tracing::info!(%human, "account created from a sign-in (13:7:12e)");
    }
    Ok(Json(SiteSession { session_token, expires_at, signup: None }))
}

/// `GET /api/v1/site/account/start` (13:7:12f): a signed-in human with no agent yet, and the prompt for theirs.
pub(crate) async fn account_start(State(s): State<AppState>, HumanAuth(h): HumanAuth) -> Result<Json<AccountStart>> {
    if crate::site::agent_record_of(&s, h).await.is_ok() {
        return Err(ApiError(StatusCode::CONFLICT, "your agent is already connected; reload the page".into()));
    }
    let email = match s.store.load::<ContactCardRecord>(&h.to_string()).await? {
        Some(c) => s.cipher.decrypt(h.0, &c.encrypted)?.email,
        None => String::new(),
    };
    let prompt = dma_proto::site::connect_prompt(s.public_origin.trim_end_matches('/'), &email);
    Ok(Json(AccountStart { email, prompt }))
}
