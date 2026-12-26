// Implements 13:7:12, 13:7:12a, 13:7:12b, 13:7:12c, 13:7:12d, 13:7:12e, 13:7:12f, 13:7:12g, 13:7:12h — signing in
// with an address that has no account leads into creating one with an invite: from Google (stub provider) and from
// the emailed code, with the page's refusals, a double submit, a suspended address, a referral, a lapsed token, the
// sign-up limit, an account without an agent and its first agent connecting by device code.
use aws_lc_rs::signature::KeyPair as _;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use base64::Engine;
use dma_server::intros::RecordingMailer;
use dma_server::store::{
    BannedIdentityRecord, ContactCardRecord, HumanRecord, LoginEmailRecord, PendingSignupRecord,
    ReferralRecord, SessionRecord, StoreExt,
};
use dma_server::sso::{self, Creds, IdentityHttp, Sso};
use dma_server::{AppState, build_router, login_link, oauth, signup, testkit};
use dma_domain::HumanId;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const ORIGIN: &str = "https://sudo.date";
const GOOGLE_ID: &str = "google-client.apps.googleusercontent.com";
const INVITE: &str = "beta-friends";

// ---------------------------------------------------------------- a stub Google

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}
struct Signer(aws_lc_rs::signature::RsaKeyPair);
impl Signer {
    fn jwk(&self) -> Value {
        let pk = self.0.public_key();
        json!({"kty":"RSA","alg":"RS256","use":"sig","kid":"k1",
            "n": b64(pk.modulus().big_endian_without_leading_zero()), "e": b64(pk.exponent().big_endian_without_leading_zero())})
    }
    fn token(&self, sub: &str, email: &str, verified: bool, nonce: &str) -> String {
        let claims = json!({"iss":"https://accounts.google.com","aud":GOOGLE_ID,"azp":GOOGLE_ID,"sub":sub,"email":email,
            "email_verified":verified,"nonce":nonce,"iat":chrono::Utc::now().timestamp(),"exp":chrono::Utc::now().timestamp()+3600});
        let signed = format!("{}.{}", b64(json!({"alg":"RS256","kid":"k1","typ":"JWT"}).to_string().as_bytes()), b64(claims.to_string().as_bytes()));
        let mut sig = vec![0u8; self.0.public_modulus_len()];
        self.0.sign(&aws_lc_rs::signature::RSA_PKCS1_SHA256, &aws_lc_rs::rand::SystemRandom::new(), signed.as_bytes(), &mut sig).unwrap();
        format!("{signed}.{}", b64(&sig))
    }
}
#[derive(Default)]
struct Stub {
    id_token: Mutex<String>,
    keys: Mutex<Value>,
}
#[async_trait::async_trait]
impl IdentityHttp for Stub {
    async fn post_form(&self, url: &str, _: &[(&str, &str)]) -> Result<Value, String> {
        match url {
            sso::GOOGLE_TOKEN => Ok(json!({"access_token":"g-at","id_token":self.id_token.lock().unwrap().clone()})),
            _ => Err(format!("unexpected POST {url}")),
        }
    }
    async fn get_json(&self, url: &str, _: &[(&str, &str)]) -> Result<Value, String> {
        match url {
            sso::GOOGLE_JWKS => Ok(self.keys.lock().unwrap().clone()),
            _ => Err(format!("unexpected GET {url}")),
        }
    }
}

// ---------------------------------------------------------------- the service

struct W {
    s: AppState,
    app: Router,
    stub: Arc<Stub>,
    signer: Signer,
    mailer: Arc<RecordingMailer>,
}
async fn world() -> W {
    let mut s = testkit::fresh_state().await;
    let mailer = Arc::new(RecordingMailer::default());
    s.mailer = Some(mailer.clone());
    s.public_origin = ORIGIN.into();
    s.invite_codes = vec![INVITE.into()];
    let stub = Arc::new(Stub::default());
    let signer = Signer(aws_lc_rs::signature::RsaKeyPair::generate(aws_lc_rs::rsa::KeySize::Rsa2048).unwrap());
    *stub.keys.lock().unwrap() = json!({"keys":[signer.jwk()]});
    s.sso = Arc::new(Sso::new(Some(Creds { client_id: GOOGLE_ID.into(), client_secret: "g-secret".into() }), None, stub.clone()));
    let app = oauth::frame_guard(build_router(s.clone()).fallback(|| async { "site index" }));
    W { s, app, stub, signer, mailer }
}

struct Res {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Value,
    text: String,
}
async fn send(app: &Router, method: &str, path: &str, from: &str, body: Option<Value>, extra: &[(&str, &str)]) -> Res {
    let mut r = Request::builder().method(method).uri(path).header("x-forwarded-for", format!("203.0.113.9, {from}"));
    for (k, v) in extra {
        r = r.header(*k, *v);
    }
    let r = match body {
        Some(b) => r.header("content-type", "application/json").body(Body::from(b.to_string())),
        None => r.body(Body::empty()),
    }
    .unwrap();
    let res = app.clone().oneshot(r).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    Res { status, headers, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), text: String::from_utf8_lossy(&bytes).into() }
}
async fn post(app: &Router, path: &str, from: &str, body: Value) -> Res {
    send(app, "POST", path, from, Some(body), &[]).await
}
async fn post_signed_in(app: &Router, path: &str, session: &str, body: Value) -> Res {
    send(app, "POST", path, "198.51.100.90", Some(body), &[("x-human-session", session)]).await
}
async fn get_signed_in(app: &Router, path: &str, session: &str) -> Res {
    send(app, "GET", path, "198.51.100.90", None, &[("x-human-session", session)]).await
}
async fn post_form(app: &Router, path: &str, form: &[(&str, &str)]) -> Res {
    let body = form.iter().map(|(k, v)| format!("{k}={}", urlencoding(v))).collect::<Vec<_>>().join("&");
    let r = Request::post(path)
        .header("content-type", "application/x-www-form-urlencoded")
        .header("x-forwarded-for", "203.0.113.9, 198.51.100.91")
        .body(Body::from(body))
        .unwrap();
    let res = app.clone().oneshot(r).await.unwrap();
    let (status, headers) = (res.status(), res.headers().clone());
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    Res { status, headers, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), text: String::from_utf8_lossy(&bytes).into() }
}
fn urlencoding(v: &str) -> String {
    v.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
async fn mcp(app: &Router, key: Option<&str>, tool: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let auth = key.map(|k| format!("Bearer {k}"));
    let extra: Vec<(&str, &str)> = auth.as_deref().map(|a| vec![("authorization", a)]).unwrap_or_default();
    let r = send(app, "POST", "/mcp", "198.51.100.200", Some(body), &extra).await;
    assert_eq!(r.body["result"]["isError"], false, "{tool}: {}", r.text);
    r.body["result"]["structuredContent"].clone()
}
async fn onboard(app: &Router, user: &str, email: &str) -> String {
    let key = mcp(app, None, "start_onboarding", json!({"invite_code": INVITE})).await["api_key"].as_str().unwrap().to_string();
    mcp(app, Some(&key), "update_onboarding_draft", json!({
        "username":user,"agent_display_name":"Ada","agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":{"display_first_name":"Ada","age":31,"gender_identity":"woman","seeking_genders":["man"],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Ada","age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":email}
    }))
    .await;
    let _ = mcp(app, Some(&key), "get_onboarding_status", json!({})).await;
    mcp(app, Some(&key), "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await;
    key
}

/// A Google sign-in started on the account page and returned with `email`: where the browser is sent.
async fn google(w: &W, sub: &str, email: &str, verified: bool) -> String {
    let r = post(&w.app, "/api/v1/site/sso/start", "198.51.100.80", json!({"provider":"google"})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let url = reqwest::Url::parse(r.body["url"].as_str().unwrap()).unwrap();
    let q: HashMap<String, String> = url.query_pairs().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let cookie = r.headers.get_all("set-cookie").iter().map(|v| v.to_str().unwrap().split(';').next().unwrap().to_string()).collect::<Vec<_>>().join("; ");
    *w.stub.id_token.lock().unwrap() = w.signer.token(sub, email, verified, &q["nonce"]);
    let path = format!("/auth/google/callback?code=c&state={}", q["state"]);
    let r = send(&w.app, "GET", &path, "198.51.100.80", None, &[("cookie", &cookie)]).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.text);
    r.headers["location"].to_str().unwrap().to_string()
}
fn signup_token(loc_or_text: &str) -> String {
    let t = loc_or_text.split("#signup=").nth(1).unwrap_or_else(|| panic!("no sign-up token: {loc_or_text}"));
    t.split_whitespace().next().unwrap().to_string()
}
fn sent(m: &RecordingMailer) -> Vec<(String, String, String, String)> {
    m.0.lock().unwrap().clone()
}
async fn settle(m: &RecordingMailer, n: usize) {
    for _ in 0..100 {
        if sent(m).len() >= n {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
}
fn code_after(text: &str, marker: &str) -> String {
    let code = text.split(marker).nth(1).unwrap_or_else(|| panic!("no code: {text}"))[..6].to_string();
    assert!(code.chars().all(|c| c.is_ascii_digit()), "{code}");
    code
}
async fn count(s: &AppState, collection: &str) -> usize {
    testkit::all_docs(&*s.store).await.iter().filter(|d| d.key.collection == collection).count()
}
async fn human_of(s: &AppState, session: &str) -> HumanId {
    s.store.load::<SessionRecord>(&dma_server::security::token_hash(session)).await.unwrap().expect("a session").human_id
}
/// Creates the account a sign-up token proved; answers the session.
async fn create(w: &W, token: &str, invite: Option<&str>, from: &str) -> Res {
    post(&w.app, "/api/v1/site/signup", from, json!({"token": token, "invite_code": invite})).await
}
/// An emailed sign-in or sign-up request for `email`, and the email it brought.
async fn ask(w: &W, email: &str, from: &str) -> (Value, (String, String, String, String)) {
    let before = sent(&w.mailer).len();
    let r = post(&w.app, "/api/v1/site/login-link", from, json!({"email": email, "website": ""})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    settle(&w.mailer, before + 1).await;
    let mails = sent(&w.mailer);
    assert_eq!(mails.len(), before + 1, "one email");
    (r.body, mails[before].clone())
}

// ---------------------------------------------------------------- tests

#[tokio::test]
async fn google_with_a_new_email_creates_the_account_after_an_invite_and_then_signs_in_to_it() {
    let w = world().await;
    let humans = count(&w.s, "humans").await;
    let loc = google(&w, "g-new", "New.Person@Gmail.com", true).await;
    assert!(loc.starts_with("/account#signup=dma_signup_"), "{loc}");
    let token = signup_token(&loc);
    assert_eq!(count(&w.s, "humans").await, humans, "nothing made before the invite");
    assert_eq!(count(&w.s, "sessions").await, 0);

    // The screen shows the proven address; the record holds it sealed, never in the clear.
    let v = post(&w.app, "/api/v1/site/signup/view", "198.51.100.1", json!({"token": token})).await;
    assert_eq!(v.status, StatusCode::OK, "{}", v.text);
    assert_eq!(v.body, json!({"email": "new.person@gmail.com", "invite_only": true}));
    assert!(!testkit::dump(&w.s).await.contains("new.person@gmail.com"), "the pending address is sealed");

    // No code, a wrong code: the page's words, nothing made.
    let r = create(&w, &token, None, "198.51.100.1").await;
    assert_eq!((r.status, r.body["error"].as_str()), (StatusCode::FORBIDDEN, Some(signup::NEED_INVITE)), "{}", r.text);
    let r = create(&w, &token, Some("nope"), "198.51.100.1").await;
    assert_eq!((r.status, r.body["error"].as_str()), (StatusCode::FORBIDDEN, Some(signup::BAD_INVITE)), "{}", r.text);
    assert_eq!(count(&w.s, "humans").await, humans);

    // A valid code: the human with that address as account email and card, the exact lookup, the Google login, a session.
    let r = create(&w, &token, Some(INVITE), "198.51.100.1").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let session = r.body["session_token"].as_str().unwrap().to_string();
    assert!(session.starts_with("dma_site_"));
    let h = human_of(&w.s, &session).await;
    assert_eq!(count(&w.s, "humans").await, humans + 1);
    let hr: HumanRecord = w.s.store.load(&h.to_string()).await.unwrap().unwrap();
    assert_eq!(hr.email, "new.person@gmail.com");
    let card: ContactCardRecord = w.s.store.load(&h.to_string()).await.unwrap().unwrap();
    assert_eq!(w.s.cipher.decrypt(h.0, &card.encrypted).unwrap().email, "new.person@gmail.com");
    let lookup: LoginEmailRecord = w.s.store.load(&login_link::email_hash(&w.s, "new.person@gmail.com").unwrap()).await.unwrap().unwrap();
    assert_eq!(lookup.human_id, h);
    let ids = testkit::all_docs(&*w.s.store).await.into_iter().filter(|d| d.key.collection == "login_identities").count();
    assert_eq!(ids, 1);

    // A double submit signs in to the same account and makes nothing.
    let again = create(&w, &token, Some(INVITE), "198.51.100.1").await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.text);
    assert_eq!(human_of(&w.s, again.body["session_token"].as_str().unwrap()).await, h);
    assert_eq!(count(&w.s, "humans").await, humans + 1);

    // An account without an agent: the account view says so, and the start view gives the prompt (13:7:12f).
    assert_eq!(get_signed_in(&w.app, "/api/v1/site/account", &session).await.status, StatusCode::NOT_FOUND);
    let st = get_signed_in(&w.app, "/api/v1/site/account/start", &session).await;
    assert_eq!(st.status, StatusCode::OK, "{}", st.text);
    assert_eq!(st.body["email"], "new.person@gmail.com");
    let prompt = st.body["prompt"].as_str().unwrap();
    assert!(prompt.contains("https://sudo.date/mcp") && prompt.contains("don't call start_onboarding") && prompt.contains("connect_with_device_code"), "{prompt}");

    // The same Google login, and the emailed code, now sign in to it.
    let loc = google(&w, "g-new", "new.person@gmail.com", true).await;
    let t = loc.split("#sso=").nth(1).unwrap_or_else(|| panic!("{loc}"));
    let r = post(&w.app, "/api/v1/site/login", "198.51.100.2", json!({"token": t})).await;
    assert_eq!(human_of(&w.s, r.body["session_token"].as_str().unwrap()).await, h);
    let (_, mail) = ask(&w, "new.person@gmail.com", "198.51.100.3").await;
    let code = code_after(&mail.2, "Your sign-in code is ");
    let r = post(&w.app, "/api/v1/site/login-code", "198.51.100.3", json!({"email":"new.person@gmail.com","code":code})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(human_of(&w.s, r.body["session_token"].as_str().unwrap()).await, h);
}

#[tokio::test]
async fn the_emailed_code_for_a_new_address_leads_to_the_screen_and_the_answer_never_says_which() {
    let w = world().await;
    onboard(&w.app, "ada", "ada@example.com").await;
    let (known, _) = ask(&w, "ada@example.com", "198.51.100.10").await;
    let (unknown, mail) = ask(&w, "Fresh@Example.com", "198.51.100.11").await;
    assert_eq!(known, unknown, "the same answer for every address");
    let (to, subject, text, html) = mail;
    assert_eq!(to, "fresh@example.com");
    let code = code_after(&text, "Type the code ");
    assert_eq!(subject, login_link::signup_subject(&code));
    assert!(text.contains("no sudo.date account for it yet") && !text.contains("waitlist"), "{text}");
    assert!(html.contains("Create your account"), "the button");
    let link = signup_token(&text);

    // A wrong code counts like a sign-in code's and answers the same 401.
    let wrong = if code == "000000" { "111111" } else { "000000" };
    let r = post(&w.app, "/api/v1/site/login-code", "198.51.100.11", json!({"email":"fresh@example.com","code":wrong})).await;
    assert_eq!((r.status, r.body["error"].as_str()), (StatusCode::UNAUTHORIZED, Some(login_link::CODE_WRONG)));

    // The right one: no session, but a sign-up token; the emailed link is used up with it.
    let r = post(&w.app, "/api/v1/site/login-code", "198.51.100.11", json!({"email":"fresh@example.com","code":code})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["session_token"], "");
    let token = r.body["signup"].as_str().unwrap().to_string();
    assert!(token.starts_with("dma_signup_"));
    assert_eq!(post(&w.app, "/api/v1/site/signup/view", "198.51.100.11", json!({"token": link})).await.status, StatusCode::UNAUTHORIZED);
    let r = post(&w.app, "/api/v1/site/login-code", "198.51.100.11", json!({"email":"fresh@example.com","code":code})).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED, "the code works once");
    let v = post(&w.app, "/api/v1/site/signup/view", "198.51.100.11", json!({"token": token})).await;
    assert_eq!(v.body["email"], "fresh@example.com");
    let r = create(&w, &token, Some(INVITE), "198.51.100.11").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let h = human_of(&w.s, r.body["session_token"].as_str().unwrap()).await;
    let lookup: LoginEmailRecord = w.s.store.load(&login_link::email_hash(&w.s, "fresh@example.com").unwrap()).await.unwrap().unwrap();
    assert_eq!(lookup.human_id, h);
    // No Google login was involved, so none is linked.
    assert!(testkit::all_docs(&*w.s.store).await.iter().all(|d| d.key.collection != "login_identities"));
}

#[tokio::test]
async fn a_referral_code_attributes_the_new_human_and_a_personal_invite_is_used_once() {
    let w = world().await;
    onboard(&w.app, "ref", "ref@example.com").await;
    let referrer: LoginEmailRecord = w.s.store.load(&login_link::email_hash(&w.s, "ref@example.com").unwrap()).await.unwrap().unwrap();
    let code = dma_server::referrals::code_of(&w.s, referrer.human_id).await.unwrap();
    let token = signup_token(&google(&w, "g-friend", "friend@example.com", true).await);
    let r = create(&w, &token, Some(&code), "198.51.100.20").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let h = human_of(&w.s, r.body["session_token"].as_str().unwrap()).await;
    let rec: ReferralRecord = w.s.store.load(&h.to_string()).await.unwrap().expect("attributed at sign-up (13:17:1d)");
    assert_eq!(rec.referrer, referrer.human_id);

    // A personal invite: used by the first account, refused to the next.
    let (personal, invite) = dma_server::invites::prepare("friend2@example.com", 30, chrono::Utc::now()).unwrap();
    w.s.store.create(&invite).await.unwrap();
    let a = signup_token(&google(&w, "g-a", "a@example.com", true).await);
    let b = signup_token(&google(&w, "g-b", "b@example.com", true).await);
    assert_eq!(create(&w, &a, Some(&personal), "198.51.100.21").await.status, StatusCode::OK);
    assert!(dma_server::invites::lookup(&*w.s.store, &personal).await.unwrap().unwrap().used_at.is_some());
    let r = create(&w, &b, Some(&personal), "198.51.100.22").await;
    assert!(matches!(r.status, StatusCode::FORBIDDEN | StatusCode::GONE), "{}", r.text);
}

#[tokio::test]
async fn a_suspended_address_gets_nothing_and_an_unverified_or_lapsed_one_creates_nothing() {
    let w = world().await;
    let hash = w.s.ban_key.hash("gone@example.com").unwrap();
    w.s.store
        .save(&BannedIdentityRecord { email_hash: hash, agent_id: None, human_id: None, categories: vec![], banned_at: chrono::Utc::now() })
        .await
        .unwrap();
    let r = post(&w.app, "/api/v1/site/login-link", "198.51.100.30", json!({"email":"gone@example.com","website":""})).await;
    assert_eq!(r.body["message"], login_link::SENT);
    settle(&w.mailer, 1).await;
    assert!(sent(&w.mailer).is_empty(), "no email to a suspended address");
    assert_eq!(count(&w.s, "pending_signups").await, 0);
    assert_eq!(google(&w, "g-gone", "gone@example.com", true).await, "/account#sso_error=unknown&provider=google");
    assert_eq!(count(&w.s, "pending_signups").await, 0);

    // Unverified: refused as before.
    assert_eq!(google(&w, "g-unv", "unv@example.com", false).await, "/account#sso_error=unverified&provider=google");

    // Lapsed: 401, and nothing made.
    let token = signup_token(&google(&w, "g-late", "late@example.com", true).await);
    let th = dma_server::security::token_hash(&token);
    let mut p: PendingSignupRecord = w.s.store.load(&th).await.unwrap().unwrap();
    p.expires_at = chrono::Utc::now() - chrono::Duration::seconds(1);
    w.s.store.save(&p).await.unwrap();
    let r = create(&w, &token, Some(INVITE), "198.51.100.31").await;
    assert_eq!((r.status, r.body["error"].as_str()), (StatusCode::UNAUTHORIZED, Some(signup::EXPIRED)));
    assert_eq!(count(&w.s, "humans").await, 0);
}

#[tokio::test]
async fn sign_ups_are_limited_per_client() {
    let w = world().await;
    const LIMIT: usize = 5; // 13:13:4c's sign-ups per client address an hour
    for i in 0..=LIMIT {
        let (token, rec) = signup::new_pending(&w.s, &format!("p{i}@example.com"), None, 15).unwrap();
        w.s.store.create(&rec).await.unwrap();
        let r = create(&w, &token, Some(INVITE), "198.51.100.40").await;
        if i < LIMIT {
            assert_eq!(r.status, StatusCode::OK, "{i}: {}", r.text);
        } else {
            assert_eq!(r.status, StatusCode::TOO_MANY_REQUESTS, "{}", r.text);
        }
    }
}

#[tokio::test]
async fn an_account_without_an_agent_connects_its_first_agent_by_device_code() {
    let w = world().await;
    let token = signup_token(&google(&w, "g-dev", "dev@example.com", true).await);
    let session = create(&w, &token, Some(INVITE), "198.51.100.50").await.body["session_token"].as_str().unwrap().to_string();
    let h = human_of(&w.s, &session).await;
    let humans = count(&w.s, "humans").await;

    let d = post_form(&w.app, "/oauth/device_authorization", &[("client_id", "sudo-date-agent"), ("client_name", "Muse")]).await;
    assert_eq!(d.status, StatusCode::OK, "{}", d.text);
    let dc = d.body["device_code"].as_str().unwrap().to_string();
    let e = post(&w.app, "/api/v1/oauth/device", "198.51.100.50", json!({"user_code": d.body["user_code"]})).await;
    let request = e.body["request"].as_str().unwrap().to_string();
    let v = post_signed_in(&w.app, "/api/v1/oauth/request", &session, json!({"request": request})).await;
    assert_eq!(v.body["signed_in_without_agent"], true, "{}", v.text);
    assert_eq!(v.body["signed_in_as"], Value::Null);
    let r = post_signed_in(&w.app, "/api/v1/oauth/consent", &session, json!({"request": request, "approve": true})).await;
    assert_eq!(r.body["redirect_to"], "/device#approved", "{}", r.text);
    assert_eq!(count(&w.s, "humans").await, humans, "no second account");

    let t = post_form(&w.app, "/oauth/token", &[("grant_type", "urn:ietf:params:oauth:grant-type:device_code"), ("device_code", &dc), ("client_id", "sudo-date-agent")]).await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.text);
    let at = t.body["access_token"].as_str().unwrap().to_string();
    mcp(&w.app, Some(&at), "start_onboarding", json!({})).await;
    let status = mcp(&w.app, Some(&at), "get_onboarding_status", json!({})).await;
    let draft = &status["draft"];
    let card = if draft["private_contact"].is_object() { &draft["private_contact"] } else { &draft["contact_card"] };
    assert_eq!(card["email"], "dev@example.com", "the account's address is already on the draft: {status}");
    let onboarding = testkit::all_docs(&*w.s.store).await.into_iter().filter(|d| d.key.collection == "onboarding").count();
    assert_eq!(onboarding, 1, "the sign-up's own draft, not a second one");
    let lookup: LoginEmailRecord = w.s.store.load(&login_link::email_hash(&w.s, "dev@example.com").unwrap()).await.unwrap().unwrap();
    assert_eq!(lookup.human_id, h);
}

/// 13:7:3n, 13:7:12: the production case of 2026-12-11. Before 13:7:3n one legacy `login:` entry was shared by
/// `x@gmail.com` and its `+tag` test accounts and named the last test human. With no exact entry for `x@gmail.com`,
/// that stale entry must neither sign it in to the test human nor block a new account: the new human gets the exact
/// entry, and the test human keeps its own.
#[tokio::test]
async fn a_stale_legacy_entry_naming_another_human_neither_hijacks_nor_blocks_a_new_account() {
    let w = world().await;
    onboard(&w.app, "twin", "xy+twin12@gmail.com").await;
    let twin_hash = login_link::email_hash(&w.s, "xy+twin12@gmail.com").unwrap();
    let shadow: LoginEmailRecord = w.s.store.load(&twin_hash).await.unwrap().unwrap();
    let legacy = login_link::legacy_hash_with(&w.s.ban_key, "xy@gmail.com").unwrap();
    w.s.store.save(&LoginEmailRecord { email_hash: legacy.clone(), human_id: shadow.human_id }).await.unwrap();
    let exact = login_link::email_hash(&w.s, "xy@gmail.com").unwrap();
    assert!(w.s.store.load::<LoginEmailRecord>(&exact).await.unwrap().is_none());

    // The emailed path: a sign-up code, never a sign-in code for the test human.
    let (_, mail) = ask(&w, "xy@gmail.com", "198.51.100.60").await;
    assert!(mail.1.starts_with("Your sudo.date code: "), "{}", mail.1);
    assert!(!mail.2.contains("#login="), "nothing signs in to the test human");

    // Google: the creation screen, and the invite creates a new human with the exact entry.
    let token = signup_token(&google(&w, "g-xy", "xy@gmail.com", true).await);
    let r = create(&w, &token, Some(INVITE), "198.51.100.61").await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let h = human_of(&w.s, r.body["session_token"].as_str().unwrap()).await;
    assert_ne!(h, shadow.human_id);
    assert_eq!(w.s.store.load::<LoginEmailRecord>(&exact).await.unwrap().unwrap().human_id, h);
    assert_eq!(w.s.store.load::<LoginEmailRecord>(&twin_hash).await.unwrap().unwrap().human_id, shadow.human_id, "the test human keeps its own");
    // And signing in by code now reaches the new human, not the test one.
    let (_, mail) = ask(&w, "xy@gmail.com", "198.51.100.62").await;
    let code = code_after(&mail.2, "Your sign-in code is ");
    let r = post(&w.app, "/api/v1/site/login-code", "198.51.100.62", json!({"email":"xy@gmail.com","code":code})).await;
    assert_eq!(human_of(&w.s, r.body["session_token"].as_str().unwrap()).await, h);
}
