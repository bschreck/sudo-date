// Implements 13:6:3e, 13:7:9, 13:7:9a, 13:7:9b, 13:7:9c, 13:13:10, 13:13:10a, 13:13:10b, 13:13:10c, 13:13:10d — test
// accounts for the sign-up harness: the operator's reusable test invite and the mark it leaves on a human, the sinks
// that keep mail and texts to test addresses and numbers instead of sending them, the operator routes that read
// them and purge test accounts, and the development-only test hooks (a fake Google and Facebook, fast device
// polling, lapsing a connection request).
use crate::intros::Mailer;
use crate::store::{OAuthRequestRecord, Query, Store, StoreExt, TestAccountRecord, TestOutboxRecord, Tx, TxExt};
use crate::twilio::{Check, LineType, Sms};
use crate::*;
use axum::body::Bytes;
use axum::extract::Query as UrlQuery;
use base64::Engine;

/// Every address at this domain is a test address (13:7:9a); `.test` can never hold a real mailbox.
pub const TEST_EMAIL_DOMAIN: &str = "sudodate.test";
/// How long the outbox keeps a message (13:7:9b).
const OUTBOX_HOURS: i64 = 1;
/// How long a texted test code works (13:7:9b), as Twilio's own codes.
const SMS_CODE_MINUTES: i64 = 10;

/// 13:7:9a: an address at exactly `sudodate.test`, any case.
#[must_use]
pub fn is_test_email(address: &str) -> bool {
    let a = address.trim().to_ascii_lowercase();
    a.rsplit_once('@').is_some_and(|(local, domain)| !local.is_empty() && domain == TEST_EMAIL_DOMAIN)
}

/// 13:7:9a: a North American number in the fictional range 555-0100 to 555-0199, E.164 (`+1NXX55501dd`).
#[must_use]
pub fn is_test_phone(e164: &str) -> bool {
    let p = e164.trim().as_bytes();
    p.len() == 12
        && p.starts_with(b"+1")
        && p[2..].iter().all(u8::is_ascii_digit)
        && (b'2'..=b'9').contains(&p[2])
        && &p[5..10] == b"55501"
}

/// 13:6:3e: whether `code` is the operator's test invite, plain or run-tagged.
#[must_use]
pub fn is_test_invite(s: &AppState, code: &str) -> bool {
    test_invite_run(s, code).is_some()
}

/// 13:6:3e: what separates the test invite from a harness run's tag.
pub const RUN_SEPARATOR: &str = "_run_";

/// 13:6:3e: a run tag, 1 to 20 lower-case letters, digits and hyphens.
#[must_use]
pub fn valid_run(tag: &str) -> bool {
    (1..=20).contains(&tag.len()) && tag.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// 13:6:3e: `None` when `code` is not the test invite; `Some(None)` for the plain one; `Some(Some(tag))` for
/// `<test invite>_run_<tag>`, a harness run's own.
#[must_use]
pub fn test_invite_run(s: &AppState, code: &str) -> Option<Option<String>> {
    let code = code.trim();
    let t = s.test_invite.as_deref().filter(|t| !t.is_empty())?;
    if code.is_empty() {
        return None;
    }
    if crate::site::same_secret(t, code) {
        return Some(None);
    }
    let (base, tag) = code.split_once(RUN_SEPARATOR)?;
    (crate::site::same_secret(t, base) && valid_run(tag)).then(|| Some(tag.to_string()))
}

/// 13:13:10a: whether the test invite made this human.
pub async fn is_test_human(store: &dyn Store, h: HumanId) -> Result<bool> {
    Ok(store.load::<TestAccountRecord>(&h.to_string()).await?.is_some())
}
/// `is_test_human` inside a transaction.
pub async fn tx_is_test_human(tx: &mut dyn Tx, h: HumanId) -> Result<bool> {
    Ok(tx.load::<TestAccountRecord>(&h.to_string()).await?.is_some())
}

// ---------------------------------------------------------------- the sinks (13:7:9b)

pub(crate) async fn keep(store: &dyn Store, to: &str, kind: &str, subject: &str, text: &str, code: Option<String>) -> Result<()> {
    let now = Utc::now();
    store
        .create(&TestOutboxRecord {
            id: uuid::Uuid::new_v4(),
            to: to.to_string(),
            kind: kind.into(),
            subject: subject.chars().take(500).collect(),
            text: text.chars().take(20_000).collect(),
            code,
            created_at: now,
            used: false,
            expires_at: now + Duration::hours(OUTBOX_HOURS),
        })
        .await
}

/// The messages kept for `to`, newest first, unlapsed.
pub async fn outbox(store: &dyn Store, to: &str) -> Result<Vec<TestOutboxRecord>> {
    let now = Utc::now();
    let mut v: Vec<TestOutboxRecord> =
        store.find::<TestOutboxRecord>(Query::of::<TestOutboxRecord>().eq("to", to.to_string())).await?;
    v.retain(|m| m.expires_at > now);
    v.sort_by_key(|m| std::cmp::Reverse(m.created_at));
    Ok(v)
}

/// Mail to a test address is kept in `test_outbox`; anything else goes to the real mailer.
pub struct SinkMailer {
    pub store: Arc<dyn Store>,
    pub inner: Arc<dyn Mailer>,
}
#[async_trait::async_trait]
impl Mailer for SinkMailer {
    async fn send(&self, to: &str, subject: &str, text: &str, html: &str) -> Result<()> {
        if is_test_email(to) {
            return keep(&*self.store, &to.trim().to_ascii_lowercase(), "email", subject, text, None).await;
        }
        self.inner.send(to, subject, text, html).await
    }
}

/// Texts to a test number are kept in `test_outbox` with their code; anything else goes to the real service.
pub struct SinkSms {
    pub store: Arc<dyn Store>,
    pub inner: Arc<dyn Sms>,
}
#[async_trait::async_trait]
impl Sms for SinkSms {
    async fn line_type(&self, phone: &str) -> Result<LineType> {
        if is_test_phone(phone) {
            return Ok(LineType::Known("mobile".into()));
        }
        self.inner.line_type(phone).await
    }
    async fn send_code(&self, phone: &str) -> Result<()> {
        if !is_test_phone(phone) {
            return self.inner.send_code(phone).await;
        }
        use rand::Rng;
        let code = format!("{:06}", rand::rngs::OsRng.gen_range(0..1_000_000));
        let text = format!("Your sudo date verification code is: {code}");
        keep(&*self.store, phone.trim(), "sms", "", &text, Some(code)).await
    }
    async fn check_code(&self, phone: &str, code: &str) -> Result<Check> {
        if !is_test_phone(phone) {
            return self.inner.check_code(phone, code).await;
        }
        let since = Utc::now() - Duration::minutes(SMS_CODE_MINUTES);
        let newest = outbox(&*self.store, phone.trim())
            .await?
            .into_iter()
            .find(|m| m.kind == "sms" && !m.used && m.created_at > since && m.code.is_some());
        match newest {
            Some(mut m) if m.code.as_deref() == Some(code.trim()) => {
                m.used = true;
                self.store.save(&m).await?;
                Ok(Check::Approved)
            }
            _ => Ok(Check::Rejected),
        }
    }
}

/// Wraps the configured mailer and text service in the sinks (13:7:9a): the server binary does this; tests that
/// want it ask for it, so other tests' fictional addresses keep their own mocks.
pub fn install_sinks(state: &mut AppState) {
    if let Some(inner) = state.mailer.take() {
        state.mailer = Some(Arc::new(SinkMailer { store: state.store.clone(), inner }));
    }
    if let Some(inner) = state.sms.take() {
        state.sms = Some(Arc::new(SinkSms { store: state.store.clone(), inner }));
    }
}

/// 13:13:10d: a development server with the test hooks and no mail or text service still keeps mail and texts for
/// test addresses and numbers; anything else is refused as if the service were not set up.
pub fn install_test_only_sinks(state: &mut AppState) {
    if state.mailer.is_none() {
        state.mailer = Some(Arc::new(SinkMailer { store: state.store.clone(), inner: Arc::new(Nowhere) }));
    }
    if state.sms.is_none() {
        state.sms = Some(Arc::new(SinkSms { store: state.store.clone(), inner: Arc::new(Nowhere) }));
    }
}

/// The real service behind a test-only sink: there is none.
struct Nowhere;
#[async_trait::async_trait]
impl Mailer for Nowhere {
    async fn send(&self, _: &str, _: &str, _: &str, _: &str) -> Result<()> {
        Err(ApiError::unavailable("email isn't set up on this development server; use a test address (13:7:9a)"))
    }
}
#[async_trait::async_trait]
impl Sms for Nowhere {
    async fn line_type(&self, _: &str) -> Result<LineType> {
        Err(crate::twilio::unavailable())
    }
    async fn send_code(&self, _: &str) -> Result<()> {
        Err(crate::twilio::unavailable())
    }
    async fn check_code(&self, _: &str, _: &str) -> Result<Check> {
        Err(crate::twilio::unavailable())
    }
}

// ---------------------------------------------------------------- purge (13:13:10c)

/// The marked humans, oldest first.
pub async fn all(store: &dyn Store) -> Result<Vec<TestAccountRecord>> {
    let mut v: Vec<TestAccountRecord> = store.find(Query::of::<TestAccountRecord>()).await?;
    v.sort_by_key(|r| r.created_at);
    Ok(v)
}

/// Which test accounts a purge erases (13:13:10c): those marked before `older_than` ago and, with `run`, only
/// those that harness run made. The default is every test account.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scope {
    pub older_than: Duration,
    pub run: Option<String>,
}

/// Erases the test accounts in `scope` through the normal erasure (12:1:3a); answers whom.
pub async fn purge(s: &AppState, scope: &Scope) -> Result<Vec<HumanId>> {
    let before = Utc::now() - scope.older_than;
    let marked: Vec<TestAccountRecord> = match &scope.run {
        // One equality, a single-field index; the age is checked here.
        Some(run) => s
            .store
            .find::<TestAccountRecord>(Query::of::<TestAccountRecord>().eq("run", run.as_str()))
            .await?
            .into_iter()
            .filter(|r| r.created_at < before)
            .collect(),
        None => s.store.find(Query::of::<TestAccountRecord>().lt("created_at", before)).await?,
    };
    let mut done = Vec::new();
    for r in marked {
        crate::store::erase::erase_human(s, r.human_id).await?;
        // A human whose erasure found nothing else still loses the mark.
        s.store.remove::<TestAccountRecord>(&r.human_id.to_string()).await?;
        done.push(r.human_id);
    }
    Ok(done)
}

/// `30s`, `15m`, `2h`, `7d` (13:13:10c).
pub fn parse_duration(raw: &str) -> std::result::Result<Duration, String> {
    let raw = raw.trim();
    let bad = || format!("not a duration: {raw:?} (use 30s, 15m, 2h or 7d)");
    let (n, unit) = raw.split_at(raw.find(|c: char| !c.is_ascii_digit()).ok_or_else(bad)?);
    let n: i64 = n.parse().map_err(|_| bad())?;
    match unit {
        "s" => Ok(Duration::seconds(n)),
        "m" => Ok(Duration::minutes(n)),
        "h" => Ok(Duration::hours(n)),
        "d" => Ok(Duration::days(n)),
        _ => Err(bad()),
    }
}

/// `dma-server test-accounts list | purge [--older-than DURATION] [--run TAG]` (13:13:10c).
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    List,
    Purge(Scope),
}
pub const USAGE: &str = "usage: dma-server test-accounts [list | purge [--older-than 30s|15m|2h|7d] [--run TAG]]";
pub fn parse(args: &[String]) -> std::result::Result<Command, String> {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        [] | ["list"] => Ok(Command::List),
        ["purge", rest @ ..] => {
            let mut scope = Scope::default();
            let (mut age, mut run) = (false, false);
            for pair in rest.chunks(2) {
                match pair {
                    ["--older-than", d] if !age => {
                        scope.older_than = parse_duration(d)?;
                        age = true;
                    }
                    ["--run", t] if !run && valid_run(t) => {
                        scope.run = Some((*t).to_string());
                        run = true;
                    }
                    ["--run", t] if !run => return Err(format!("not a run tag: {t:?} (1 to 20 of a-z, 0-9, -)")),
                    _ => return Err(USAGE.into()),
                }
            }
            Ok(Command::Purge(scope))
        }
        _ => Err(USAGE.into()),
    }
}

// ---------------------------------------------------------------- operator routes (13:7:9c, 13:13:10c)

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/v1/ops/test-outbox", get(outbox_route))
        .route("/api/v1/ops/test-accounts/purge", post(purge_route))
        .route("/__test/sso/{provider}/authorize", get(fake_authorize))
        .route("/__test/oauth/lapse", post(lapse))
        .route("/__test/referral/disable", post(referral_disable))
        .with_state(state)
}

fn not_found() -> ApiError {
    ApiError(StatusCode::NOT_FOUND, "no such API endpoint".into())
}
/// The operator token: none configured answers 404, a wrong one 401.
fn operator(s: &AppState, h: &HeaderMap) -> Result<()> {
    let Some(want) = s.ops_token.as_deref().filter(|t| !t.is_empty()) else { return Err(not_found()) };
    match bearer(h) {
        Some(got) if crate::site::same_secret(want, got) => Ok(()),
        _ => Err(ApiError::unauthorized()),
    }
}

#[derive(serde::Deserialize)]
struct OutboxQuery {
    to: String,
}
async fn outbox_route(State(s): State<AppState>, h: HeaderMap, UrlQuery(q): UrlQuery<OutboxQuery>) -> Result<Json<Value>> {
    operator(&s, &h)?;
    let to = if q.to.contains('@') {
        q.to.trim().to_ascii_lowercase()
    } else {
        crate::phone::normalise(&q.to).unwrap_or_default()
    };
    if !is_test_email(&to) && !is_test_phone(&to) {
        return Err(ApiError::bad(format!(
            "only test addresses (@{TEST_EMAIL_DOMAIN}) and test numbers (555-0100 to 555-0199) can be read"
        )));
    }
    let messages: Vec<Value> = outbox(&*s.store, &to)
        .await?
        .into_iter()
        .map(|m| json!({"kind": m.kind, "to": m.to, "subject": m.subject, "text": m.text, "code": m.code, "created_at": m.created_at}))
        .collect();
    Ok(Json(json!({ "messages": messages })))
}

#[derive(serde::Deserialize, Default)]
struct PurgeRequest {
    #[serde(default)]
    older_than_seconds: i64,
    /// 13:13:10c: only the accounts this harness run made.
    #[serde(default)]
    run: Option<String>,
    /// 13:13:10c: every test account; required to purge without a run.
    #[serde(default)]
    all: bool,
}
async fn purge_route(State(s): State<AppState>, h: HeaderMap, body: Bytes) -> Result<Json<Value>> {
    operator(&s, &h)?;
    let r: PurgeRequest =
        if body.iter().all(u8::is_ascii_whitespace) { PurgeRequest::default() } else { serde_json::from_slice(&body)? };
    match &r.run {
        Some(t) if !valid_run(t) => return Err(ApiError::bad("run must be 1 to 20 of a-z, 0-9 and -".to_string())),
        None if !r.all => {
            return Err(ApiError::bad(
                "name the run to purge ({\"run\": TAG}), or say {\"all\": true} to purge every test account".to_string(),
            ));
        }
        _ => {}
    }
    let scope = Scope { older_than: Duration::seconds(r.older_than_seconds.max(0)), run: r.run };
    let done = purge(&s, &scope).await?;
    Ok(Json(json!({ "purged": done.len(), "humans": done, "run": scope.run })))
}

// ---------------------------------------------------------------- test hooks (13:13:10d)

/// The fake identity provider's client id for both providers.
pub const FAKE_CLIENT_ID: &str = "sudo-date-test-hooks";
const FAKE_KID: &str = "test-hooks";

/// What the fake provider's page sends back to the callback, inside its code.
#[derive(serde::Serialize, serde::Deserialize)]
struct FakeLogin {
    sub: String,
    email: String,
    verified: bool,
    #[serde(default)]
    nonce: String,
}
fn encode_login(l: &FakeLogin) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(l).unwrap_or_default())
}
fn decode_login(code: &str) -> std::result::Result<FakeLogin, String> {
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(code).map_err(|_| "bad fake code".to_string())?;
    serde_json::from_slice(&raw).map_err(|_| "bad fake code".to_string())
}

/// Stands in for Google's and Facebook's endpoints (13:13:10d): Google's token answer carries an ID token signed with
/// a key made at start, whose key set is served as Google's; Facebook's `/me` answers from the code.
pub struct FakeIdentity {
    key: aws_lc_rs::signature::RsaKeyPair,
}
impl FakeIdentity {
    pub fn new() -> std::result::Result<Self, String> {
        let key = aws_lc_rs::signature::RsaKeyPair::generate(aws_lc_rs::rsa::KeySize::Rsa2048)
            .map_err(|_| "could not make the fake provider's key".to_string())?;
        Ok(Self { key })
    }
    fn b64(b: &[u8]) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
    }
    fn jwks(&self) -> Value {
        use aws_lc_rs::signature::KeyPair as _;
        let pk = self.key.public_key();
        json!({"keys": [{"kty": "RSA", "alg": "RS256", "use": "sig", "kid": FAKE_KID,
            "n": Self::b64(pk.modulus().big_endian_without_leading_zero()),
            "e": Self::b64(pk.exponent().big_endian_without_leading_zero())}]})
    }
    fn id_token(&self, claims: &Value) -> std::result::Result<String, String> {
        let header = json!({"alg": "RS256", "kid": FAKE_KID, "typ": "JWT"});
        let signed = format!("{}.{}", Self::b64(header.to_string().as_bytes()), Self::b64(claims.to_string().as_bytes()));
        let mut sig = vec![0u8; self.key.public_modulus_len()];
        let rng = aws_lc_rs::rand::SystemRandom::new();
        self.key
            .sign(&aws_lc_rs::signature::RSA_PKCS1_SHA256, &rng, signed.as_bytes(), &mut sig)
            .map_err(|_| "could not sign".to_string())?;
        Ok(format!("{signed}.{}", Self::b64(&sig)))
    }
}
fn param<'a>(p: &'a [(&str, &str)], k: &str) -> &'a str {
    p.iter().find(|(n, _)| *n == k).map(|(_, v)| *v).unwrap_or_default()
}
#[async_trait::async_trait]
impl crate::sso::IdentityHttp for FakeIdentity {
    async fn post_form(&self, url: &str, form: &[(&str, &str)]) -> std::result::Result<Value, String> {
        if url != crate::sso::GOOGLE_TOKEN {
            return Err(format!("the fake provider has no {url}"));
        }
        let l = decode_login(param(form, "code"))?;
        let now = Utc::now().timestamp();
        let claims = json!({"iss": "https://accounts.google.com", "aud": param(form, "client_id"), "sub": l.sub,
            "email": l.email, "email_verified": l.verified, "nonce": l.nonce, "iat": now, "exp": now + 3600});
        Ok(json!({"id_token": self.id_token(&claims)?, "token_type": "Bearer"}))
    }
    async fn get_json(&self, url: &str, query: &[(&str, &str)]) -> std::result::Result<Value, String> {
        match url {
            crate::sso::GOOGLE_JWKS => Ok(self.jwks()),
            crate::sso::FACEBOOK_TOKEN => {
                decode_login(param(query, "code"))?;
                Ok(json!({"access_token": param(query, "code"), "token_type": "bearer"}))
            }
            crate::sso::FACEBOOK_ME => {
                let l = decode_login(param(query, "access_token"))?;
                // Facebook gives an address only once it has confirmed it.
                Ok(if l.verified { json!({"id": l.sub, "email": l.email}) } else { json!({"id": l.sub}) })
            }
            _ => Err(format!("the fake provider has no {url}")),
        }
    }
}

/// Google and Facebook both on, answered by `FakeIdentity`, their pages at `origin`'s `/__test/sso/` (13:13:10d).
pub fn fake_sso(origin: &str) -> std::result::Result<crate::sso::Sso, String> {
    let creds = || crate::sso::Creds { client_id: FAKE_CLIENT_ID.into(), client_secret: "test-hooks-secret".into() };
    let mut sso = crate::sso::Sso::new(Some(creds()), Some(creds()), Arc::new(FakeIdentity::new()?));
    sso.authorize_origin = Some(origin.to_string());
    Ok(sso)
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// `GET /__test/sso/{provider}/authorize`: the fake provider's page. With `email` (its form sent) it returns to the
/// callback with a code carrying the login; without, it shows the form.
async fn fake_authorize(
    State(s): State<AppState>,
    Path(provider): Path<String>,
    UrlQuery(q): UrlQuery<HashMap<String, String>>,
) -> Response {
    if !s.test_hooks || !matches!(provider.as_str(), "google" | "facebook") {
        return not_found().into_response();
    }
    let get = |k: &str| q.get(k).cloned().unwrap_or_default();
    let redirect = get("redirect_uri");
    if redirect != crate::sso::redirect_uri(&s, &provider) {
        return ApiError::bad("redirect_uri is not this server's callback").into_response();
    }
    if let Some(email) = q.get("email") {
        let l = FakeLogin {
            sub: Some(get("sub")).filter(|v| !v.is_empty()).unwrap_or_else(|| format!("sub-{email}")),
            email: email.clone(),
            verified: q.get("verified").is_some_and(|v| v == "1" || v == "on" || v == "true"),
            nonce: get("nonce"),
        };
        let to = match reqwest::Url::parse_with_params(&redirect, &[("code", encode_login(&l)), ("state", get("state"))]) {
            Ok(u) => u.to_string(),
            Err(_) => return ApiError::bad("bad redirect_uri").into_response(),
        };
        return (StatusCode::SEE_OTHER, [("location", to)]).into_response();
    }
    let hidden: String = ["redirect_uri", "state", "nonce"]
        .iter()
        .map(|k| format!("<input type=hidden name={k} value=\"{}\">", html_escape(&get(k))))
        .collect();
    let page = format!(
        "<!doctype html><meta charset=utf-8><title>Fake {provider} sign-in</title>\
         <h1>Fake {provider} sign-in (test hooks)</h1>\
         <form method=get>{hidden}\
         <label>Email <input id=fake-email name=email type=email required></label>\
         <label>Subject <input id=fake-sub name=sub></label>\
         <label><input id=fake-verified name=verified type=checkbox value=1 checked> verified</label>\
         <button id=fake-continue type=submit>Continue</button></form>"
    );
    ([("content-type", "text/html; charset=utf-8")], page).into_response()
}

#[derive(serde::Deserialize)]
struct Lapse {
    request: String,
}
/// `POST /__test/oauth/lapse` (13:13:10d): a pending connection request lapses now.
async fn lapse(State(s): State<AppState>, Json(l): Json<Lapse>) -> Result<Json<Value>> {
    if !s.test_hooks {
        return Err(not_found());
    }
    let hash = security::token_hash(l.request.trim());
    let mut r: OAuthRequestRecord =
        s.store.load(&hash).await?.ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "no such request".into()))?;
    r.expires = Utc::now() - Duration::seconds(1);
    s.store.save(&r).await?;
    Ok(Json(json!({"lapsed": true})))
}

#[derive(serde::Deserialize)]
struct ReferralDisable {
    code: String,
    disabled: bool,
}
/// Implements 13:17:6a: `POST /__test/referral/disable` (13:13:10d): the operator's disable or enable, for the harness.
async fn referral_disable(State(s): State<AppState>, Json(r): Json<ReferralDisable>) -> Result<Json<Value>> {
    if !s.test_hooks {
        return Err(not_found());
    }
    let line = crate::referrals::set_disabled(&*s.store, &r.code, r.disabled, Some("sign-up harness")).await?;
    Ok(Json(json!({"disabled": r.disabled, "line": line})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_addresses_and_numbers() {
        assert!(is_test_email("a@sudodate.test"));
        assert!(is_test_email(" A.B+c@SudoDate.Test "));
        for e in ["a@example.test", "a@sudodate.test.com", "a@x.sudodate.test", "@sudodate.test", "sudodate.test"] {
            assert!(!is_test_email(e), "{e}");
        }
        assert!(is_test_phone("+12125550100"));
        assert!(is_test_phone("+14155550199"));
        for p in ["+12125550200", "+12125551234", "+11235550100", "+442125550100", "+1212555010", "2125550100"] {
            assert!(!is_test_phone(p), "{p}");
        }
    }

    #[test]
    fn durations_and_commands() {
        assert_eq!(parse_duration("30s"), Ok(Duration::seconds(30)));
        assert_eq!(parse_duration("2h"), Ok(Duration::hours(2)));
        assert!(parse_duration("2").is_err());
        assert!(parse_duration("h").is_err());
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(parse(&a(&[])), Ok(Command::List));
        assert_eq!(parse(&a(&["purge"])), Ok(Command::Purge(Scope::default())));
        assert_eq!(
            parse(&a(&["purge", "--older-than", "7d"])),
            Ok(Command::Purge(Scope { older_than: Duration::days(7), run: None }))
        );
        assert_eq!(
            parse(&a(&["purge", "--run", "224009-a1b2c3", "--older-than", "2h"])),
            Ok(Command::Purge(Scope { older_than: Duration::hours(2), run: Some("224009-a1b2c3".into()) }))
        );
        assert!(parse(&a(&["purge", "--run", "Bad_Tag"])).is_err());
        assert!(parse(&a(&["purge", "--run"])).is_err());
        assert!(parse(&a(&["purge", "--run", "a", "--run", "b"])).is_err());
        assert!(parse(&a(&["purge", "now"])).is_err());
    }
}
