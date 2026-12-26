// Implements 13:7:12b, 13:13:10d, 13:7:8, 13:7:8a, 13:7:8b, 13:7:8c, 13:7:8d, 13:7:8e, 13:7:6e — signing in with Google (OpenID Connect, code
// flow with PKCE, the ID token checked against Google's keys) or Facebook (Facebook Login, a server-side code
// exchange and the Graph API's `/me`): only into an account that exists, found by the provider's subject and then
// by a verified email, finishing in the browser that started and returning to the page it started from.
use crate::site::client_addr;
use crate::store::{ContactCardRecord, LoginIdentityRecord, SsoStateRecord, StoreExt, TxExt};
use crate::*;
use axum::extract::Query as UrlQuery;
use base64::Engine;
use dma_proto::sso_error as E;
use sha2::{Digest, Sha256};
use std::sync::Mutex as StdMutex;
use std::time::{Duration as StdDuration, Instant};

pub const GOOGLE: &str = "google";
pub const FACEBOOK: &str = "facebook";
pub const GOOGLE_AUTHORIZE: &str = "https://accounts.google.com/o/oauth2/v2/auth";
pub const GOOGLE_TOKEN: &str = "https://oauth2.googleapis.com/token";
pub const GOOGLE_JWKS: &str = "https://www.googleapis.com/oauth2/v3/certs";
pub const GOOGLE_ISSUERS: &[&str] = &["https://accounts.google.com", "accounts.google.com"];
pub const FACEBOOK_AUTHORIZE: &str = "https://www.facebook.com/v23.0/dialog/oauth";
pub const FACEBOOK_TOKEN: &str = "https://graph.facebook.com/v23.0/oauth/access_token";
pub const FACEBOOK_ME: &str = "https://graph.facebook.com/v23.0/me";
pub const STATE_COOKIE: &str = "dma_sso_state";
pub const NONCE_COOKIE: &str = "dma_sso_nonce";
/// How long a sign-in may take at the provider (13:7:8b).
const STATE_MINUTES: i64 = 10;
/// How long the page has to use the sign-in token the callback hands it (13:7:8d).
const LOGIN_MINUTES: i64 = 5;
const STARTS_PER_CLIENT: u32 = 20;
const CALLBACKS_PER_CLIENT: u32 = 30;
const HOUR: StdDuration = StdDuration::from_secs(3600);
const JWKS_FOR: StdDuration = StdDuration::from_secs(3600);
const JWKS_REFETCH_AFTER: StdDuration = StdDuration::from_secs(60);
/// Clock skew allowed on an ID token's `exp` (13:7:8c).
pub const LEEWAY_SECS: i64 = 60;

/// A provider's client id and secret (13:7:8a).
#[derive(Clone, Debug)]
pub struct Creds {
    pub client_id: String,
    pub client_secret: String,
}
impl Creds {
    /// Both values from the environment, or none: a provider is on only when both are set.
    pub fn from_env(id: &str, secret: &str) -> Option<Self> {
        let get = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        Some(Self { client_id: get(id)?, client_secret: get(secret)? })
    }
}

/// The providers' HTTP endpoints, behind a trait so tests stand in for Google and Facebook.
#[async_trait::async_trait]
pub trait IdentityHttp: Send + Sync {
    /// `POST` a form and read a JSON answer.
    async fn post_form(&self, url: &str, form: &[(&str, &str)]) -> std::result::Result<Value, String>;
    /// `GET` with query parameters and read a JSON answer.
    async fn get_json(&self, url: &str, query: &[(&str, &str)]) -> std::result::Result<Value, String>;
}

/// The real endpoints: 10 s, no redirects.
pub struct HttpIdentity;
impl HttpIdentity {
    fn client() -> std::result::Result<reqwest::Client, String> {
        reqwest::Client::builder()
            .timeout(StdDuration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| e.to_string())
    }
    async fn read(r: reqwest::Response) -> std::result::Result<Value, String> {
        let status = r.status();
        let v: Value = r.json().await.map_err(|e| format!("{status}: {e}"))?;
        if !status.is_success() {
            // The provider's own error words; never the request, which carries the secret.
            return Err(format!("{status}: {}", v.get("error").map(Value::to_string).unwrap_or_default()));
        }
        Ok(v)
    }
}
#[async_trait::async_trait]
impl IdentityHttp for HttpIdentity {
    async fn post_form(&self, url: &str, form: &[(&str, &str)]) -> std::result::Result<Value, String> {
        let r = Self::client()?.post(url).form(form).send().await.map_err(|e| e.without_url().to_string())?;
        Self::read(r).await
    }
    async fn get_json(&self, url: &str, query: &[(&str, &str)]) -> std::result::Result<Value, String> {
        let r = Self::client()?.get(url).query(query).send().await.map_err(|e| e.without_url().to_string())?;
        Self::read(r).await
    }
}

/// What a provider says about the person who signed in (13:7:8c).
#[derive(Clone, Debug, PartialEq)]
pub struct Identity {
    pub provider: &'static str,
    pub subject: String,
    pub email: Option<String>,
    pub email_verified: bool,
}

/// Google and Facebook sign-in: the configured providers, the HTTP client and Google's cached keys.
pub struct Sso {
    pub google: Option<Creds>,
    pub facebook: Option<Creds>,
    pub http: Arc<dyn IdentityHttp>,
    /// 13:13:10d: on a development server with test hooks, the origin whose `/__test/sso/{provider}/authorize`
    /// stands in for the providers' own pages.
    pub authorize_origin: Option<String>,
    jwks: StdMutex<Option<(Instant, Value)>>,
}
impl Default for Sso {
    fn default() -> Self {
        Self::new(None, None, Arc::new(HttpIdentity))
    }
}
impl Sso {
    pub fn new(google: Option<Creds>, facebook: Option<Creds>, http: Arc<dyn IdentityHttp>) -> Self {
        Self { google, facebook, http, authorize_origin: None, jwks: StdMutex::new(None) }
    }
    /// `GOOGLE_OAUTH_CLIENT_ID`/`GOOGLE_OAUTH_CLIENT_SECRET` and `FACEBOOK_APP_ID`/`FACEBOOK_APP_SECRET` (13:7:8a).
    pub fn from_env() -> Self {
        Self::new(
            Creds::from_env("GOOGLE_OAUTH_CLIENT_ID", "GOOGLE_OAUTH_CLIENT_SECRET"),
            Creds::from_env("FACEBOOK_APP_ID", "FACEBOOK_APP_SECRET"),
            Arc::new(HttpIdentity),
        )
    }
    pub fn providers(&self) -> SignInProviders {
        SignInProviders { google: self.google.is_some(), facebook: self.facebook.is_some() }
    }
    fn creds(&self, provider: &str) -> Option<&Creds> {
        match provider {
            GOOGLE => self.google.as_ref(),
            FACEBOOK => self.facebook.as_ref(),
            _ => None,
        }
    }

    /// Google's signing keys, cached for an hour; an unknown `kid` fetches them again at most once a minute.
    async fn google_keys(&self, kid: &str) -> std::result::Result<Value, String> {
        let cached = self.jwks.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some((at, keys)) = &cached {
            let fresh = at.elapsed() < JWKS_FOR;
            if (fresh && jwk(keys, kid).is_some()) || at.elapsed() < JWKS_REFETCH_AFTER {
                return Ok(keys.clone());
            }
        }
        let keys = self.http.get_json(GOOGLE_JWKS, &[]).await?;
        *self.jwks.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), keys.clone()));
        Ok(keys)
    }

    /// Google: the code exchanged with the PKCE verifier, and the ID token verified (13:7:8c).
    async fn google_identity(&self, c: &Creds, code: &str, verifier: &str, redirect_uri: &str, nonce: &str) -> std::result::Result<Identity, String> {
        let v = self
            .http
            .post_form(GOOGLE_TOKEN, &[
                ("grant_type", "authorization_code"),
                ("code", code),
                ("client_id", &c.client_id),
                ("client_secret", &c.client_secret),
                ("redirect_uri", redirect_uri),
                ("code_verifier", verifier),
            ])
            .await?;
        let token = v["id_token"].as_str().ok_or("no id_token in Google's answer")?;
        let (header, _) = token_header(token).map_err(|e| format!("{e:?}"))?;
        let keys = self.google_keys(header["kid"].as_str().unwrap_or_default()).await?;
        let claims = verify_id_token(token, &keys, &c.client_id, nonce, Utc::now().timestamp()).map_err(|e| format!("{e:?}"))?;
        let subject = claims["sub"].as_str().filter(|s| !s.is_empty()).ok_or("no sub")?.to_string();
        let verified = claims["email_verified"] == json!(true) || claims["email_verified"] == json!("true");
        Ok(Identity {
            provider: GOOGLE,
            subject,
            email: claims["email"].as_str().map(str::to_owned),
            email_verified: verified,
        })
    }

    /// Facebook: the code exchanged server-side, then `/me?fields=id,email` with `appsecret_proof` (13:7:8c).
    async fn facebook_identity(&self, c: &Creds, code: &str, redirect_uri: &str) -> std::result::Result<Identity, String> {
        let v = self
            .http
            .get_json(FACEBOOK_TOKEN, &[
                ("client_id", &c.client_id),
                ("client_secret", &c.client_secret),
                ("redirect_uri", redirect_uri),
                ("code", code),
            ])
            .await?;
        let access = v["access_token"].as_str().ok_or("no access_token in Facebook's answer")?;
        let proof = appsecret_proof(&c.client_secret, access);
        let me = self
            .http
            .get_json(FACEBOOK_ME, &[("fields", "id,email"), ("access_token", access), ("appsecret_proof", &proof)])
            .await?;
        let subject = me["id"].as_str().filter(|s| !s.is_empty()).ok_or("no id")?.to_string();
        // Facebook returns `email` only for an address it has confirmed (13:7:8c).
        let email = me["email"].as_str().filter(|e| !e.is_empty()).map(str::to_owned);
        Ok(Identity { provider: FACEBOOK, subject, email_verified: email.is_some(), email })
    }
}

/// HMAC-SHA256 of the access token keyed by the app secret, hex (Facebook's `appsecret_proof`).
pub fn appsecret_proof(secret: &str, access_token: &str) -> String {
    use hmac::{Hmac, Mac};
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes()).expect("any key length");
    mac.update(access_token.as_bytes());
    hex::encode(mac.finalize().into_bytes())
}

// ---------------------------------------------------------------- ID tokens (13:7:8c)

/// Why an ID token was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdTokenError {
    Malformed,
    Algorithm,
    UnknownKey,
    Signature,
    Issuer,
    Audience,
    Expired,
    Nonce,
}

fn b64(part: &str) -> std::result::Result<Vec<u8>, IdTokenError> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(part.trim_end_matches('=')).map_err(|_| IdTokenError::Malformed)
}
/// A JWT's decoded header and its three parts.
fn token_header(token: &str) -> std::result::Result<(Value, [&str; 3]), IdTokenError> {
    let mut it = token.split('.');
    let parts = [it.next(), it.next(), it.next()];
    let (Some(h), Some(p), Some(sig)) = (parts[0], parts[1], parts[2]) else { return Err(IdTokenError::Malformed) };
    if it.next().is_some() {
        return Err(IdTokenError::Malformed);
    }
    let header: Value = serde_json::from_slice(&b64(h)?).map_err(|_| IdTokenError::Malformed)?;
    Ok((header, [h, p, sig]))
}
fn jwk<'a>(keys: &'a Value, kid: &str) -> Option<&'a Value> {
    keys["keys"].as_array()?.iter().find(|k| k["kid"].as_str() == Some(kid) && k["kty"] == "RSA")
}

/// Verifies a Google ID token: RS256 by the key its `kid` names in `keys` (a JWKS), `iss` Google's, `aud` the
/// client id, `exp` not passed (with `LEEWAY_SECS`) and `nonce` the one this browser was given. Answers the claims.
pub fn verify_id_token(token: &str, keys: &Value, client_id: &str, nonce: &str, now: i64) -> std::result::Result<Value, IdTokenError> {
    use aws_lc_rs::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
    let (header, [h, p, sig]) = token_header(token)?;
    if header["alg"] != "RS256" {
        return Err(IdTokenError::Algorithm);
    }
    let key = jwk(keys, header["kid"].as_str().ok_or(IdTokenError::UnknownKey)?).ok_or(IdTokenError::UnknownKey)?;
    if key.get("alg").is_some_and(|a| a != "RS256") {
        return Err(IdTokenError::Algorithm);
    }
    let n = b64(key["n"].as_str().ok_or(IdTokenError::UnknownKey)?)?;
    let e = b64(key["e"].as_str().ok_or(IdTokenError::UnknownKey)?)?;
    let signed = format!("{h}.{p}");
    RsaPublicKeyComponents { n: &n, e: &e }
        .verify(&RSA_PKCS1_2048_8192_SHA256, signed.as_bytes(), &b64(sig)?)
        .map_err(|_| IdTokenError::Signature)?;
    let claims: Value = serde_json::from_slice(&b64(p)?).map_err(|_| IdTokenError::Malformed)?;
    if !claims["iss"].as_str().is_some_and(|i| GOOGLE_ISSUERS.contains(&i)) {
        return Err(IdTokenError::Issuer);
    }
    let aud_ok = match &claims["aud"] {
        Value::String(a) => a == client_id,
        Value::Array(a) => a.iter().any(|x| x == client_id) && (a.len() == 1 || claims["azp"] == client_id),
        _ => false,
    };
    if !aud_ok {
        return Err(IdTokenError::Audience);
    }
    if !claims["exp"].as_i64().is_some_and(|exp| exp + LEEWAY_SECS > now) {
        return Err(IdTokenError::Expired);
    }
    if nonce.is_empty() || claims["nonce"].as_str() != Some(nonce) {
        return Err(IdTokenError::Nonce);
    }
    Ok(claims)
}

// ---------------------------------------------------------------- the routes

/// `GET /api/v1/public/sign-in` (13:7:8a): which buttons the site shows.
pub(crate) async fn providers(State(s): State<AppState>) -> Json<SignInProviders> {
    Json(s.sso.providers())
}

fn provider_of(raw: &str) -> Option<&'static str> {
    match raw {
        GOOGLE => Some(GOOGLE),
        FACEBOOK => Some(FACEBOOK),
        _ => None,
    }
}
fn origin(s: &AppState) -> &str {
    s.public_origin.trim_end_matches('/')
}
pub fn redirect_uri(s: &AppState, provider: &str) -> String {
    format!("{}/auth/{provider}/callback", origin(s))
}
fn cookie(s: &AppState, name: &str, value: &str, max_age: i64) -> String {
    let secure = if s.public_origin.starts_with("https://") { "; Secure" } else { "" };
    format!("{name}={value}; Path=/auth/; Max-Age={max_age}; HttpOnly; SameSite=Lax{secure}")
}
fn read_cookie(h: &HeaderMap, name: &str) -> Option<String> {
    h.get_all("cookie")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('=').map(str::to_owned))
        .filter(|v| !v.is_empty())
}
fn unavailable(provider: &str) -> ApiError {
    ApiError(StatusCode::NOT_FOUND, format!("Sign-in with {} isn't available right now.", sso_provider_name(provider)))
}

/// `POST /api/v1/site/sso/start` (13:7:8b): a state and nonce in cookies and a record, and the provider's address.
pub(crate) async fn start(State(s): State<AppState>, h: HeaderMap, Json(r): Json<SsoStart>) -> Result<Response> {
    crate::oauth::same_origin(&s, &h)?;
    if !s.site.allow("sso-start", &client_addr(&h), STARTS_PER_CLIENT, HOUR) {
        return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many tries; please wait a while".into()));
    }
    let provider = provider_of(&r.provider).ok_or_else(|| unavailable(&r.provider))?;
    let creds = s.sso.creds(provider).ok_or_else(|| unavailable(provider))?.clone();
    let req = match r.oauth_request.as_deref().filter(|t| !t.is_empty()) {
        Some(t) => Some(crate::oauth::live_request(&s, t).await?),
        None => None,
    };
    // 13:7:8e: a new person's invite is checked now, so a refusal shows before they leave the page.
    let invite = match (&req, r.new_account) {
        (Some(req), true) => {
            let code = r.invite_code.clone().filter(|c| !c.trim().is_empty()).or(req.invite.clone());
            crate::onboarding::check_invite(&s, code.as_deref())
                .await
                .map_err(|e| crate::oauth::invite_refusal_for_page(e, code.as_deref()))?;
            code
        }
        (None, true) => return Err(ApiError::bad("a new account is made from an app's connection request")),
        (_, false) => None,
    };
    let state = security::random_token("dma_sso_");
    let nonce = security::random_token("");
    let verifier = if provider == GOOGLE { security::random_token("") } else { String::new() };
    s.store
        .create(&SsoStateRecord {
            state_hash: security::token_hash(&state),
            provider: provider.into(),
            nonce_hash: security::token_hash(&nonce),
            verifier: verifier.clone(),
            request_hash: req.map(|r| r.token_hash),
            new_account: r.new_account,
            invite,
            expires_at: Utc::now() + Duration::minutes(STATE_MINUTES),
        })
        .await?;
    let redirect = redirect_uri(&s, provider);
    // 13:13:10d: the test hooks' stand-in for the providers' own pages.
    let fake = s.sso.authorize_origin.as_deref().map(|o| format!("{}/__test/sso/{provider}/authorize", o.trim_end_matches('/')));
    let url = match provider {
        GOOGLE => {
            let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            reqwest::Url::parse_with_params(fake.as_deref().unwrap_or(GOOGLE_AUTHORIZE), &[
                ("client_id", creds.client_id.as_str()),
                ("redirect_uri", &redirect),
                ("response_type", "code"),
                ("scope", "openid email"),
                ("state", &state),
                ("nonce", &nonce),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
                ("prompt", "select_account"),
            ])
        }
        _ => reqwest::Url::parse_with_params(fake.as_deref().unwrap_or(FACEBOOK_AUTHORIZE), &[
            ("client_id", creds.client_id.as_str()),
            ("redirect_uri", &redirect),
            ("response_type", "code"),
            ("scope", "email"),
            ("state", &state),
        ]),
    }
    .map_err(|_| ApiError::internal())?;
    let mut res = Json(SsoStarted { url: url.to_string() }).into_response();
    let hs = res.headers_mut();
    for c in [cookie(&s, STATE_COOKIE, &state, STATE_MINUTES * 60), cookie(&s, NONCE_COOKIE, &nonce, STATE_MINUTES * 60)] {
        hs.append("set-cookie", c.parse().map_err(|_| ApiError::internal())?);
    }
    hs.insert("cache-control", "no-store".parse().unwrap());
    Ok(res)
}

/// `GET /auth/{provider}/callback` (13:7:8c): always a redirect to the page the sign-in started from, with the
/// sign-in token or a refusal code in the fragment, and both cookies cleared.
pub(crate) async fn callback(
    State(s): State<AppState>,
    Path(provider): Path<String>,
    h: HeaderMap,
    UrlQuery(q): UrlQuery<HashMap<String, String>>,
) -> Response {
    let to = finish(&s, &provider, &h, &q).await;
    let mut r = StatusCode::SEE_OTHER.into_response();
    let hs = r.headers_mut();
    hs.insert("location", to.parse().unwrap_or_else(|_| "/account".parse().unwrap()));
    hs.insert("referrer-policy", "no-referrer".parse().unwrap());
    hs.insert("cache-control", "no-store".parse().unwrap());
    for name in [STATE_COOKIE, NONCE_COOKIE] {
        if let Ok(v) = cookie(&s, name, "", 0).parse() {
            hs.append("set-cookie", v);
        }
    }
    r
}

fn refused(back: &str, code: &str, provider: &str) -> String {
    format!("{back}#sso_error={code}&provider={provider}")
}

/// Takes the state record once, if this browser holds its state and nonce (13:7:8c).
async fn take_state(s: &AppState, provider: &str, h: &HeaderMap, q: &HashMap<String, String>) -> Result<Option<(SsoStateRecord, String)>> {
    let (Some(state), Some(cookie_state), Some(nonce)) = (q.get("state"), read_cookie(h, STATE_COOKIE), read_cookie(h, NONCE_COOKIE)) else {
        return Ok(None);
    };
    if !crate::site::same_secret(state, &cookie_state) {
        return Ok(None);
    }
    let hash = security::token_hash(state);
    let hash = &hash;
    let rec = store::transact(&*s.store, txn!(tx => {
        let Some(rec) = tx.load::<SsoStateRecord>(hash).await? else { return Ok(None) };
        tx.remove::<SsoStateRecord>(hash);
        Ok(Some(rec))
    }))
    .await?;
    Ok(rec.filter(|r| {
        r.expires_at > Utc::now() && r.provider == provider && crate::site::same_secret(&r.nonce_hash, &security::token_hash(&nonce))
    })
    .map(|r| (r, nonce)))
}

async fn finish(s: &AppState, raw_provider: &str, h: &HeaderMap, q: &HashMap<String, String>) -> String {
    let Some(provider) = provider_of(raw_provider) else { return refused("/account", E::FAILED, GOOGLE) };
    if !s.site.allow("sso-callback", &client_addr(h), CALLBACKS_PER_CLIENT, HOUR) {
        return refused("/account", E::FAILED, provider);
    }
    let (rec, nonce) = match take_state(s, provider, h, q).await {
        Ok(Some(found)) => found,
        Ok(None) => return refused("/account", E::STATE, provider),
        Err(e) => {
            tracing::warn!("{provider} sign-in state not read: {}", e.1);
            return refused("/account", E::FAILED, provider);
        }
    };
    let back = if rec.request_hash.is_some() { "/oauth/consent" } else { "/account" };
    if let Some(e) = q.get("error") {
        let code = if e == "access_denied" { E::CANCELLED } else { E::FAILED };
        return refused(back, code, provider);
    }
    let (Some(code), Some(creds)) = (q.get("code").filter(|c| !c.is_empty()), s.sso.creds(provider)) else {
        return refused(back, E::FAILED, provider);
    };
    let redirect = redirect_uri(s, provider);
    let identity = match provider {
        GOOGLE => s.sso.google_identity(creds, code, &rec.verifier, &redirect, &nonce).await,
        _ => s.sso.facebook_identity(creds, code, &redirect).await,
    };
    let identity = match identity {
        Ok(i) => i,
        Err(e) => {
            tracing::warn!("{provider} sign-in refused: {e}");
            return refused(back, E::FAILED, provider);
        }
    };
    match account_for(s, &identity).await {
        Ok(Some(human)) => match login_token(s, human, &identity).await {
            Ok(token) => format!("{back}#sso={token}"),
            Err(_) => refused(back, E::FAILED, provider),
        },
        Ok(None) if rec.new_account => new_person(s, h, &rec, &identity).await,
        // 13:7:12b: from the account page, a verified email with no account leads into creating one.
        Ok(None) if rec.request_hash.is_none() && identity.email_verified && identity.email.is_some() => {
            let ih = identity_hash(s, provider, &identity.subject);
            match crate::signup::from_identity(s, provider, ih, identity.email.as_deref().unwrap_or_default()).await {
                Ok(Some(to)) => to,
                Ok(None) => refused(back, E::UNKNOWN, provider),
                Err(e) => {
                    tracing::warn!("{provider} sign-up not started: {}", e.1);
                    refused(back, E::FAILED, provider)
                }
            }
        }
        Ok(None) if identity.email.is_some() && !identity.email_verified => refused(back, E::UNVERIFIED, provider),
        Ok(None) => refused(back, E::UNKNOWN, provider),
        Err(e) => {
            tracing::warn!("{provider} sign-in lookup failed: {}", e.1);
            refused(back, E::FAILED, provider)
        }
    }
}

/// The keyed lookup hash of a provider's subject (13:7:8d).
pub fn identity_hash(s: &AppState, provider: &str, subject: &str) -> String {
    s.ban_key.keyed_hash(&format!("sso-{provider}"), subject)
}

/// Whether an account may sign in: activated (it has a contact card) and not suspended (13:11:7b, 13:12:5b).
async fn may_sign_in(s: &AppState, h: HumanId, id: &Identity) -> Result<bool> {
    let Some(card) = s.store.load::<ContactCardRecord>(&h.to_string()).await? else { return Ok(false) };
    let card = s.cipher.decrypt(h.0, &card.encrypted)?;
    let banned_email = |e: String| async move { crate::strikes::is_banned(&*s.store, &s.ban_key, &e).await };
    if !card.email.trim().is_empty() && banned_email(card.email.clone()).await? {
        return Ok(false);
    }
    if let Some(e) = id.email.clone()
        && banned_email(e).await?
    {
        return Ok(false);
    }
    if let Some(p) = card.phone.as_deref()
        && crate::phone::is_banned(&*s.store, &s.ban_key, p).await?
    {
        return Ok(false);
    }
    Ok(true)
}

/// The account a provider's identity signs in to (13:7:8d): by its subject, else by a verified email that is still
/// on a contact card, which then links the identity. `None` says nothing about whether any account exists.
pub async fn account_for(s: &AppState, id: &Identity) -> Result<Option<HumanId>> {
    let ih = identity_hash(s, id.provider, &id.subject);
    if let Some(found) = s.store.load::<LoginIdentityRecord>(&ih).await? {
        return Ok(may_sign_in(s, found.human_id, id).await?.then_some(found.human_id));
    }
    if !id.email_verified {
        return Ok(None);
    }
    // 13:7:3n: the exact address, and only a human whose card has exactly it.
    let Some(email) = id.email.as_deref() else { return Ok(None) };
    let Some((h, _)) = crate::login_link::human_for(s, email).await? else { return Ok(None) };
    if !may_sign_in(s, h, id).await? {
        return Ok(None);
    }
    s.store.save(&LoginIdentityRecord { identity_hash: ih, provider: id.provider.into(), human_id: h }).await?;
    Ok(Some(h))
}

/// A single-use `site_logins` token for the page to post to `POST /api/v1/site/login` (13:7:8d), keeping a verified
/// email's lookup hash so the sign-in records the account email (13:7:6e).
async fn login_token(s: &AppState, human: HumanId, id: &Identity) -> Result<String> {
    let token = security::random_token("dma_login_");
    let email_hash = id
        .email
        .as_deref()
        .filter(|_| id.email_verified)
        .and_then(crate::waitlist::normalise_email)
        .and_then(|e| crate::login_link::email_hash(s, &e));
    s.store
        .create(&store::SiteLoginRecord {
            token_hash: security::token_hash(&token),
            human_id: human,
            expires_at: Utc::now() + Duration::minutes(LOGIN_MINUTES),
            email_hash,
        })
        .await?;
    Ok(token)
}

/// 13:7:8e: a new person with an invite creates the account and connects; the browser goes on to the app.
async fn new_person(s: &AppState, h: &HeaderMap, rec: &SsoStateRecord, id: &Identity) -> String {
    let back = "/oauth/consent";
    let Some(rh) = &rec.request_hash else { return refused(back, E::FAILED, id.provider) };
    if !s.site.allow("oauth-signup", &client_addr(h), crate::oauth::SIGNUPS_PER_HOUR, HOUR) {
        return refused(back, E::TOO_MANY, id.provider);
    }
    let Ok(req) = crate::oauth::live_request_by_hash(s, rh).await else { return refused(back, E::REQUEST_GONE, id.provider) };
    let code = rec.invite.clone().or(req.invite.clone());
    let email = id
        .email
        .as_deref()
        .map(str::trim)
        .filter(|e| id.email_verified && crate::waitlist::normalise_email(e).is_some());
    let identity = LoginIdentityRecord {
        identity_hash: identity_hash(s, id.provider, &id.subject),
        provider: id.provider.into(),
        human_id: HumanId::new(),
    };
    match crate::oauth::approve_new_person(s, &req, code, email, Some(identity)).await {
        Ok(to) => to,
        Err(e) => refused(back, refusal_code(&e), id.provider),
    }
}

/// The page's refusal code for an Approve that failed (13:13:4c wording, 13:7:8e).
fn refusal_code(e: &ApiError) -> &'static str {
    match e.0 {
        StatusCode::TOO_MANY_REQUESTS => E::TOO_MANY,
        StatusCode::NOT_FOUND => E::REQUEST_GONE,
        StatusCode::FORBIDDEN | StatusCode::GONE if e.1.starts_with("You need an invite code") => E::INVITE_MISSING,
        StatusCode::FORBIDDEN | StatusCode::GONE if e.1.starts_with("That invite code isn't valid") => E::INVITE_INVALID,
        StatusCode::FORBIDDEN | StatusCode::GONE => E::INVITE_USED,
        _ => E::FAILED,
    }
}
