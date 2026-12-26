// Implements 13:7:8, 13:7:8a, 13:7:8b, 13:7:8c, 13:7:8d, 13:7:8e — Google and Facebook sign-in against stub
// providers: the buttons follow configuration, ID token checks (signature, audience, issuer, expiry, nonce), linking
// by a verified email then by subject, an unverified email refused, an unknown login told so with no account made,
// state that must match this browser and works once, Facebook's server-side exchange, the consent page's return,
// and a new person creating their account with an invite.
use aws_lc_rs::signature::KeyPair as _;
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use base64::Engine;
use dma_server::sso::{self, Creds, IdTokenError, IdentityHttp, Sso};
use dma_server::store::{LoginIdentityRecord, StoreExt};
use dma_server::{AppState, build_router, oauth, testkit};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

const ORIGIN: &str = "https://sudo.date";
const GOOGLE_ID: &str = "google-client.apps.googleusercontent.com";
const FB_ID: &str = "1234567890";
const FB_SECRET: &str = "fb-app-secret";
const REDIRECT: &str = "http://127.0.0.1:33418/callback";

// ---------------------------------------------------------------- stub providers

fn b64(b: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}
struct Signer {
    key: aws_lc_rs::signature::RsaKeyPair,
    kid: String,
}
impl Signer {
    fn new(kid: &str) -> Self {
        Self { key: aws_lc_rs::signature::RsaKeyPair::generate(aws_lc_rs::rsa::KeySize::Rsa2048).unwrap(), kid: kid.into() }
    }
    fn jwk(&self) -> Value {
        let pk = self.key.public_key();
        json!({"kty":"RSA","alg":"RS256","use":"sig","kid":self.kid,
            "n": b64(pk.modulus().big_endian_without_leading_zero()),
            "e": b64(pk.exponent().big_endian_without_leading_zero())})
    }
    fn token_with(&self, header: Value, claims: &Value) -> String {
        let signed = format!("{}.{}", b64(header.to_string().as_bytes()), b64(claims.to_string().as_bytes()));
        let mut sig = vec![0u8; self.key.public_modulus_len()];
        let rng = aws_lc_rs::rand::SystemRandom::new();
        self.key.sign(&aws_lc_rs::signature::RSA_PKCS1_SHA256, &rng, signed.as_bytes(), &mut sig).unwrap();
        format!("{signed}.{}", b64(&sig))
    }
    fn token(&self, claims: &Value) -> String {
        self.token_with(json!({"alg":"RS256","kid":self.kid,"typ":"JWT"}), claims)
    }
}
fn claims(sub: &str, email: &str, verified: Value, nonce: &str) -> Value {
    json!({"iss":"https://accounts.google.com","aud":GOOGLE_ID,"azp":GOOGLE_ID,"sub":sub,"email":email,
        "email_verified":verified,"nonce":nonce,"iat":chrono::Utc::now().timestamp(),"exp":chrono::Utc::now().timestamp()+3600})
}

#[derive(Default)]
struct Stub {
    id_token: Mutex<String>,
    keys: Mutex<Value>,
    fb_me: Mutex<Value>,
    calls: Mutex<Vec<(String, HashMap<String, String>)>>,
}
impl Stub {
    fn calls_to(&self, url: &str) -> Vec<HashMap<String, String>> {
        self.calls.lock().unwrap().iter().filter(|(u, _)| u == url).map(|(_, p)| p.clone()).collect()
    }
}
fn params(p: &[(&str, &str)]) -> HashMap<String, String> {
    p.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}
#[async_trait::async_trait]
impl IdentityHttp for Stub {
    async fn post_form(&self, url: &str, form: &[(&str, &str)]) -> Result<Value, String> {
        self.calls.lock().unwrap().push((url.into(), params(form)));
        match url {
            sso::GOOGLE_TOKEN => Ok(json!({"access_token":"g-at","id_token":self.id_token.lock().unwrap().clone(),"token_type":"Bearer"})),
            _ => Err(format!("unexpected POST {url}")),
        }
    }
    async fn get_json(&self, url: &str, query: &[(&str, &str)]) -> Result<Value, String> {
        self.calls.lock().unwrap().push((url.into(), params(query)));
        match url {
            sso::GOOGLE_JWKS => Ok(self.keys.lock().unwrap().clone()),
            sso::FACEBOOK_TOKEN => Ok(json!({"access_token":"fb-at","token_type":"bearer"})),
            sso::FACEBOOK_ME => Ok(self.fb_me.lock().unwrap().clone()),
            _ => Err(format!("unexpected GET {url}")),
        }
    }
}

// ---------------------------------------------------------------- the service

struct Res {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: Value,
    text: String,
}
async fn send(app: &Router, r: Request<Body>) -> Res {
    let res = app.clone().oneshot(r).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    let text = String::from_utf8_lossy(&bytes).to_string();
    Res { status, headers, body: serde_json::from_slice(&bytes).unwrap_or(Value::Null), text }
}
fn req(method: &str, path: &str) -> axum::http::request::Builder {
    Request::builder().method(method).uri(path).header("x-forwarded-for", "198.51.100.77")
}
async fn post_json(app: &Router, path: &str, session: Option<&str>, body: Value) -> Res {
    let mut r = req("POST", path).header("content-type", "application/json");
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    send(app, r.body(Body::from(body.to_string())).unwrap()).await
}
async fn get(app: &Router, path: &str, cookie: Option<&str>, session: Option<&str>) -> Res {
    let mut r = req("GET", path);
    if let Some(c) = cookie {
        r = r.header("cookie", c);
    }
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    send(app, r.body(Body::empty()).unwrap()).await
}
async fn mcp(app: &Router, key: Option<&str>, tool: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let mut r = req("POST", "/mcp").header("content-type", "application/json");
    if let Some(k) = key {
        r = r.header("authorization", format!("Bearer {k}"));
    }
    let res = send(app, r.body(Body::from(body.to_string())).unwrap()).await;
    assert_eq!(res.body["result"]["isError"], false, "{tool}: {}", res.text);
    res.body["result"]["structuredContent"].clone()
}
fn draft(user: &str, email: Option<&str>) -> Value {
    let mut contact = json!({"full_name":"Test Person"});
    if let Some(e) = email {
        contact["email"] = json!(e);
    }
    json!({
        "username":user,"agent_display_name":"Ada","agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":{"display_first_name":"Ada","age":31,"gender_identity":"woman","seeking_genders":["man"],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Ada","age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":contact
    })
}
const ACTIVATE: &str = r#"{"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true}"#;
async fn onboard(app: &Router, user: &str, email: &str) -> String {
    let key = mcp(app, None, "start_onboarding", json!({})).await["api_key"].as_str().unwrap().to_string();
    mcp(app, Some(&key), "update_onboarding_draft", draft(user, Some(email))).await;
    let _ = mcp(app, Some(&key), "get_onboarding_status", json!({})).await;
    mcp(app, Some(&key), "activate", serde_json::from_str(ACTIVATE).unwrap()).await;
    key
}

struct World {
    s: AppState,
    app: Router,
    stub: Arc<Stub>,
    signer: Signer,
}
fn world_with(mut s: AppState, google: bool, facebook: bool) -> World {
    let stub = Arc::new(Stub::default());
    let signer = Signer::new("k1");
    *stub.keys.lock().unwrap() = json!({"keys":[signer.jwk()]});
    s.public_origin = ORIGIN.into();
    s.sso = Arc::new(Sso::new(
        google.then(|| Creds { client_id: GOOGLE_ID.into(), client_secret: "g-secret".into() }),
        facebook.then(|| Creds { client_id: FB_ID.into(), client_secret: FB_SECRET.into() }),
        stub.clone(),
    ));
    let app = oauth::frame_guard(build_router(s.clone()).fallback(|| async { "site index" }));
    World { s, app, stub, signer }
}
async fn world() -> World {
    world_with(testkit::fresh_state().await, true, true)
}

/// A started sign-in: the provider's address, its query and this browser's cookies.
struct Started {
    url: String,
    q: HashMap<String, String>,
    cookie: String,
    set_cookies: Vec<String>,
}
async fn start(app: &Router, body: Value) -> Started {
    let r = post_json(app, "/api/v1/site/sso/start", None, body).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let url = r.body["url"].as_str().unwrap().to_string();
    let u = reqwest::Url::parse(&url).unwrap();
    let q = u.query_pairs().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let set_cookies: Vec<String> = r.headers.get_all("set-cookie").iter().map(|v| v.to_str().unwrap().to_string()).collect();
    let cookie = set_cookies.iter().map(|c| c.split(';').next().unwrap().to_string()).collect::<Vec<_>>().join("; ");
    Started { url, q, cookie, set_cookies }
}
async fn google_start(app: &Router) -> Started {
    start(app, json!({"provider":"google"})).await
}
async fn callback(app: &Router, provider: &str, st: &Started) -> Res {
    let path = format!("/auth/{provider}/callback?code=the-code&state={}", st.q["state"]);
    get(app, &path, Some(&st.cookie), None).await
}
fn location(r: &Res) -> String {
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.text);
    r.headers["location"].to_str().unwrap().to_string()
}
/// Signs in with the token the callback put in the fragment; answers the session.
async fn use_sso(app: &Router, loc: &str) -> String {
    let token = loc.split("#sso=").nth(1).unwrap_or_else(|| panic!("no sign-in token: {loc}"));
    assert!(token.starts_with("dma_login_"), "{loc}");
    let r = post_json(app, "/api/v1/site/login", None, json!({"token": token})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    r.body["session_token"].as_str().unwrap().to_string()
}
async fn identities(s: &AppState) -> Vec<LoginIdentityRecord> {
    let docs = testkit::all_docs(&*s.store).await;
    let ids: Vec<String> = docs.iter().filter(|d| d.key.collection == "login_identities").map(|d| d.key.id.clone()).collect();
    let mut out = vec![];
    for id in ids {
        out.push(s.store.load::<LoginIdentityRecord>(&id).await.unwrap().unwrap());
    }
    out
}
async fn count(s: &AppState, collection: &str) -> usize {
    testkit::all_docs(&*s.store).await.iter().filter(|d| d.key.collection == collection).count()
}

// ---------------------------------------------------------------- tests

#[tokio::test]
async fn buttons_follow_configuration_and_an_unconfigured_provider_cannot_start() {
    let w = world_with(testkit::fresh_state().await, false, false);
    let r = get(&w.app, "/api/v1/public/sign-in", None, None).await;
    assert_eq!(r.body, json!({"google": false, "facebook": false}), "both buttons hidden without config");
    let r = post_json(&w.app, "/api/v1/site/sso/start", None, json!({"provider":"google"})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);

    let w = world_with(testkit::fresh_state().await, true, false);
    let r = get(&w.app, "/api/v1/public/sign-in", None, None).await;
    assert_eq!(r.body, json!({"google": true, "facebook": false}));
    assert_eq!(post_json(&w.app, "/api/v1/site/sso/start", None, json!({"provider":"facebook"})).await.status, StatusCode::NOT_FOUND);
    // The 3D-era stub is gone.
    assert_ne!(get(&w.app, "/api/v1/auth/oauth/google", None, None).await.status, StatusCode::TEMPORARY_REDIRECT);
    // A page on another origin cannot start one (13:13:7a).
    let r = send(&w.app, req("POST", "/api/v1/site/sso/start").header("content-type", "application/json").header("origin", "https://evil.example")
        .body(Body::from(json!({"provider":"google"}).to_string())).unwrap()).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn google_links_by_verified_email_then_signs_in_by_subject() {
    let w = world().await;
    onboard(&w.app, "ada", "Ada.Person@Example.com").await;
    let st = google_start(&w.app).await;
    // The authorization request: code flow with PKCE, openid email, state and nonce.
    assert!(st.url.starts_with(sso::GOOGLE_AUTHORIZE), "{}", st.url);
    assert_eq!(st.q["client_id"], GOOGLE_ID);
    assert_eq!(st.q["redirect_uri"], "https://sudo.date/auth/google/callback");
    assert_eq!(st.q["response_type"], "code");
    assert_eq!(st.q["scope"], "openid email");
    assert_eq!(st.q["code_challenge_method"], "S256");
    assert!(st.q["state"].starts_with("dma_sso_") && st.q["nonce"].len() >= 32);
    for c in &st.set_cookies {
        assert!(c.contains("HttpOnly") && c.contains("Secure") && c.contains("SameSite=Lax") && c.contains("Path=/auth/"), "{c}");
    }
    *w.stub.id_token.lock().unwrap() = w.signer.token(&claims("g-123", "ada.person@example.com", json!(true), &st.q["nonce"]));
    let r = callback(&w.app, "google", &st).await;
    let loc = location(&r);
    assert!(loc.starts_with("/account#sso="), "{loc}");
    // Both cookies are cleared on the answer.
    let cleared: Vec<_> = r.headers.get_all("set-cookie").iter().map(|v| v.to_str().unwrap().to_string()).collect();
    assert!(cleared.iter().any(|c| c.starts_with("dma_sso_state=;") && c.contains("Max-Age=0")), "{cleared:?}");
    assert!(cleared.iter().any(|c| c.starts_with("dma_sso_nonce=;") && c.contains("Max-Age=0")), "{cleared:?}");
    // The code was exchanged with the secret and the verifier whose S256 is the challenge.
    let ex = &w.stub.calls_to(sso::GOOGLE_TOKEN)[0];
    assert_eq!(ex["client_secret"], "g-secret");
    assert_eq!(ex["redirect_uri"], "https://sudo.date/auth/google/callback");
    assert_eq!(b64(&Sha256::digest(ex["code_verifier"].as_bytes())), st.q["code_challenge"]);

    let session = use_sso(&w.app, &loc).await;
    let acct = get(&w.app, "/api/v1/site/account", None, Some(&session)).await;
    assert_eq!(acct.status, StatusCode::OK, "{}", acct.text);
    // Linked: the subject is kept only as a keyed hash.
    let ids = identities(&w.s).await;
    assert_eq!(ids.len(), 1);
    assert_eq!(ids[0].provider, "google");
    assert_eq!(ids[0].identity_hash, sso::identity_hash(&w.s, "google", "g-123"));
    let dump = format!("{:?}", testkit::all_docs(&*w.s.store).await);
    assert!(!dump.contains("g-123"), "the provider's id is never stored in the clear");

    // Next time the subject finds the account, even when the Google address is now another one.
    let st = google_start(&w.app).await;
    *w.stub.id_token.lock().unwrap() = w.signer.token(&claims("g-123", "ada.new@gmail.com", json!(true), &st.q["nonce"]));
    let loc = location(&callback(&w.app, "google", &st).await);
    let session2 = use_sso(&w.app, &loc).await;
    assert_eq!(get(&w.app, "/api/v1/site/account", None, Some(&session2)).await.status, StatusCode::OK);
    assert_eq!(identities(&w.s).await.len(), 1);

    // Erasure removes the link: the same login is unknown again.
    let r = post_json(&w.app, "/api/v1/site/account/delete", Some(&session2), json!({"confirm": true})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert!(identities(&w.s).await.is_empty());
}

#[tokio::test]
async fn an_unverified_email_is_refused_and_an_unknown_login_creates_nothing() {
    let w = world().await;
    onboard(&w.app, "ada", "ada@example.com").await;
    let humans = count(&w.s, "humans").await;
    let logins = count(&w.s, "site_logins").await;

    // Unverified: never looked up, so not linked, even though the address has an account.
    let st = google_start(&w.app).await;
    *w.stub.id_token.lock().unwrap() = w.signer.token(&claims("g-evil", "ada@example.com", json!(false), &st.q["nonce"]));
    let loc = location(&callback(&w.app, "google", &st).await);
    assert_eq!(loc, "/account#sso_error=unverified&provider=google");
    assert!(dma_proto::sso_error_message("unverified", "google").starts_with("Google hasn't confirmed the email"));
    // "email_verified" as the string "false" is not verified either.
    let st = google_start(&w.app).await;
    *w.stub.id_token.lock().unwrap() = w.signer.token(&claims("g-evil", "ada@example.com", json!("false"), &st.q["nonce"]));
    assert_eq!(location(&callback(&w.app, "google", &st).await), "/account#sso_error=unverified&provider=google");

    // Unknown with a verified email (13:7:12b): the account-creation screen, and still no account and no sign-in made
    // until an invite is given.
    let st = google_start(&w.app).await;
    *w.stub.id_token.lock().unwrap() = w.signer.token(&claims("g-new", "stranger@example.com", json!(true), &st.q["nonce"]));
    let loc = location(&callback(&w.app, "google", &st).await);
    assert!(loc.starts_with("/account#signup=dma_signup_"), "{loc}");
    assert_eq!(
        dma_proto::sso_error_message("unknown", "google"),
        "No sudo.date account uses this Google login yet. Ask your AI agent to sign you up, then you can sign in with Google."
    );
    assert_eq!(count(&w.s, "humans").await, humans, "no account made");
    assert_eq!(count(&w.s, "site_logins").await, logins, "no sign-in made");
    assert!(identities(&w.s).await.is_empty());
}

#[tokio::test]
async fn id_tokens_need_googles_signature_audience_issuer_expiry_and_this_browsers_nonce() {
    let signer = Signer::new("k1");
    let keys = json!({"keys":[signer.jwk()]});
    let now = chrono::Utc::now().timestamp();
    let good = claims("g-1", "a@example.com", json!(true), "nonce-1");
    let check = |t: &str| sso::verify_id_token(t, &keys, GOOGLE_ID, "nonce-1", now);
    assert_eq!(check(&signer.token(&good)).unwrap()["sub"], "g-1");

    // Bad signature: a token signed by another key under the same kid, and one whose payload was changed.
    let forger = Signer::new("k1");
    assert_eq!(check(&forger.token(&good)), Err(IdTokenError::Signature));
    let t = signer.token(&good);
    let mut parts: Vec<String> = t.split('.').map(str::to_owned).collect();
    let mut tampered = good.clone();
    tampered["sub"] = json!("g-2");
    parts[1] = b64(tampered.to_string().as_bytes());
    assert_eq!(check(&parts.join(".")), Err(IdTokenError::Signature));
    // A kid not in Google's keys, and alg none or HS256.
    assert_eq!(check(&Signer::new("k9").token(&good)), Err(IdTokenError::UnknownKey));
    assert_eq!(check(&signer.token_with(json!({"alg":"none","kid":"k1"}), &good)), Err(IdTokenError::Algorithm));
    assert_eq!(check(&signer.token_with(json!({"alg":"HS256","kid":"k1"}), &good)), Err(IdTokenError::Algorithm));
    assert_eq!(check("not.a-token"), Err(IdTokenError::Malformed));
    // Audience: another app's token.
    let mut c = good.clone();
    c["aud"] = json!("someone-else.apps.googleusercontent.com");
    assert_eq!(check(&signer.token(&c)), Err(IdTokenError::Audience));
    // Issuer.
    let mut c = good.clone();
    c["iss"] = json!("https://evil.example");
    assert_eq!(check(&signer.token(&c)), Err(IdTokenError::Issuer));
    // Expiry, with a minute's leeway.
    let mut c = good.clone();
    c["exp"] = json!(now - 30);
    assert!(check(&signer.token(&c)).is_ok(), "within the leeway");
    c["exp"] = json!(now - 120);
    assert_eq!(check(&signer.token(&c)), Err(IdTokenError::Expired));
    // Nonce: another browser's, or none.
    let mut c = good.clone();
    c["nonce"] = json!("nonce-2");
    assert_eq!(check(&signer.token(&c)), Err(IdTokenError::Nonce));
    c.as_object_mut().unwrap().remove("nonce");
    assert_eq!(check(&signer.token(&c)), Err(IdTokenError::Nonce));

    // Through the callback, a bad token signs nothing in.
    let w = world().await;
    onboard(&w.app, "ada", "ada@example.com").await;
    for bad in [
        forger.token(&claims("g-1", "ada@example.com", json!(true), "")),
        w.signer.token(&{
            let mut c = claims("g-1", "ada@example.com", json!(true), "");
            c["aud"] = json!("other");
            c
        }),
        w.signer.token(&claims("g-1", "ada@example.com", json!(true), "wrong-nonce")),
    ] {
        let st = google_start(&w.app).await;
        *w.stub.id_token.lock().unwrap() = bad;
        let loc = location(&callback(&w.app, "google", &st).await);
        assert_eq!(loc, "/account#sso_error=failed&provider=google");
    }
    assert!(identities(&w.s).await.is_empty());
}

#[tokio::test]
async fn state_must_match_this_browser_and_works_once() {
    let w = world().await;
    onboard(&w.app, "ada", "ada@example.com").await;
    let st = google_start(&w.app).await;
    *w.stub.id_token.lock().unwrap() = w.signer.token(&claims("g-1", "ada@example.com", json!(true), &st.q["nonce"]));

    // Another browser (no cookies), or a state that is not this browser's.
    let path = format!("/auth/google/callback?code=c&state={}", st.q["state"]);
    assert_eq!(location(&get(&w.app, &path, None, None).await), "/account#sso_error=state&provider=google");
    let other = google_start(&w.app).await;
    assert_eq!(location(&get(&w.app, &path, Some(&other.cookie), None).await), "/account#sso_error=state&provider=google");
    let forged = "/auth/google/callback?code=c&state=dma_sso_forged";
    assert_eq!(location(&get(&w.app, forged, Some(&st.cookie), None).await), "/account#sso_error=state&provider=google");
    // A state started for Google cannot finish as Facebook.
    let path_fb = format!("/auth/facebook/callback?code=c&state={}", other.q["state"]);
    assert_eq!(location(&get(&w.app, &path_fb, Some(&other.cookie), None).await), "/account#sso_error=state&provider=facebook");
    assert!(w.stub.calls_to(sso::GOOGLE_TOKEN).is_empty(), "no code was exchanged");

    // The right browser finishes, once.
    let loc = location(&callback(&w.app, "google", &st).await);
    assert!(loc.starts_with("/account#sso="), "{loc}");
    assert_eq!(location(&callback(&w.app, "google", &st).await), "/account#sso_error=state&provider=google");
    // Cancelled at Google.
    let st = google_start(&w.app).await;
    let path = format!("/auth/google/callback?error=access_denied&state={}", st.q["state"]);
    assert_eq!(location(&get(&w.app, &path, Some(&st.cookie), None).await), "/account#sso_error=cancelled&provider=google");
}

#[tokio::test]
async fn facebook_exchanges_the_code_server_side_and_links_its_email() {
    let w = world().await;
    onboard(&w.app, "ada", "ada@example.com").await;
    let st = start(&w.app, json!({"provider":"facebook"})).await;
    assert!(st.url.starts_with(sso::FACEBOOK_AUTHORIZE), "{}", st.url);
    assert_eq!(st.q["client_id"], FB_ID);
    assert_eq!(st.q["scope"], "email");
    assert_eq!(st.q["redirect_uri"], "https://sudo.date/auth/facebook/callback");
    *w.stub.fb_me.lock().unwrap() = json!({"id":"fb-777","email":"ADA@example.com"});
    let loc = location(&callback(&w.app, "facebook", &st).await);
    use_sso(&w.app, &loc).await;
    let ex = &w.stub.calls_to(sso::FACEBOOK_TOKEN)[0];
    assert_eq!((ex["client_secret"].as_str(), ex["code"].as_str()), (FB_SECRET, "the-code"));
    let me = &w.stub.calls_to(sso::FACEBOOK_ME)[0];
    assert_eq!(me["fields"], "id,email");
    assert_eq!(me["appsecret_proof"], sso::appsecret_proof(FB_SECRET, "fb-at"));
    assert_eq!(identities(&w.s).await[0].provider, "facebook");

    // A Facebook login without an email (a phone-only account) and no link is unknown.
    let st = start(&w.app, json!({"provider":"facebook"})).await;
    *w.stub.fb_me.lock().unwrap() = json!({"id":"fb-888"});
    assert_eq!(location(&callback(&w.app, "facebook", &st).await), "/account#sso_error=unknown&provider=facebook");
}

// ---------------------------------------------------------------- the consent page (13:13:4)

struct Client {
    id: String,
    verifier: String,
    state: String,
}
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}
async fn register(app: &Router) -> Client {
    let r = post_json(app, "/oauth/register", None, json!({
        "client_name": "ChatGPT", "redirect_uris": [REDIRECT],
        "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"], "token_endpoint_auth_method": "none"
    }))
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    Client {
        id: r.body["client_id"].as_str().unwrap().into(),
        verifier: format!("verifier-{}-{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()),
        state: "st-app".into(),
    }
}
async fn authorize(app: &Router, c: &Client) -> String {
    let challenge = b64(&Sha256::digest(c.verifier.as_bytes()));
    let url = format!(
        "/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256&state={}&scope=mcp&resource={}",
        enc(&c.id), enc(REDIRECT), c.state, enc("https://sudo.date/mcp")
    );
    let r = get(app, &url, None, None).await;
    let loc = location(&r);
    loc.split("#request=").nth(1).unwrap().to_string()
}

#[tokio::test]
async fn an_existing_account_signs_in_on_the_consent_page_and_comes_back_to_the_same_request() {
    let w = world().await;
    onboard(&w.app, "ada", "ada@example.com").await;
    let c = register(&w.app).await;
    let request = authorize(&w.app, &c).await;
    let st = start(&w.app, json!({"provider":"google","oauth_request":request})).await;
    *w.stub.id_token.lock().unwrap() = w.signer.token(&claims("g-1", "ada@example.com", json!(true), &st.q["nonce"]));
    let loc = location(&callback(&w.app, "google", &st).await);
    assert!(loc.starts_with("/oauth/consent#sso="), "{loc}");
    let session = use_sso(&w.app, &loc).await;
    // The same request, still live, now asked of the signed-in human.
    let v = post_json(&w.app, "/api/v1/oauth/request", Some(&session), json!({"request": request})).await;
    assert_eq!(v.status, StatusCode::OK, "{}", v.text);
    assert_eq!(v.body["signed_in_as"]["username"], "ada");

    // An unknown login on the consent page returns there with the message, and the request stays.
    let st = start(&w.app, json!({"provider":"google","oauth_request":request})).await;
    *w.stub.id_token.lock().unwrap() = w.signer.token(&claims("g-2", "who@example.com", json!(true), &st.q["nonce"]));
    assert_eq!(location(&callback(&w.app, "google", &st).await), "/oauth/consent#sso_error=unknown&provider=google");
    assert_eq!(post_json(&w.app, "/api/v1/oauth/request", None, json!({"request": request})).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_new_person_with_an_invite_creates_the_account_with_google_and_their_email_is_kept() {
    let mut s = testkit::fresh_state().await;
    s.invite_codes = vec!["beta-friends".into()];
    let w = world_with(s, true, true);
    let c = register(&w.app).await;
    let request = authorize(&w.app, &c).await;
    let humans = count(&w.s, "humans").await;

    // The invite is checked before leaving the page, with the consent page's wording (13:13:4c).
    let r = post_json(&w.app, "/api/v1/site/sso/start", None, json!({"provider":"google","oauth_request":request,"new_account":true})).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(r.text.contains("You need an invite code"), "{}", r.text);
    let r = post_json(&w.app, "/api/v1/site/sso/start", None, json!({"provider":"google","oauth_request":request,"new_account":true,"invite_code":"wrong"})).await;
    assert!(r.text.contains("That invite code isn't valid"), "{}", r.text);
    // Without a connection request there is no new account to make.
    assert_eq!(post_json(&w.app, "/api/v1/site/sso/start", None, json!({"provider":"google","new_account":true,"invite_code":"beta-friends"})).await.status, StatusCode::BAD_REQUEST);

    let st = start(&w.app, json!({"provider":"google","oauth_request":request,"new_account":true,"invite_code":"beta-friends"})).await;
    *w.stub.id_token.lock().unwrap() = w.signer.token(&claims("g-new", "newbie@gmail.com", json!(true), &st.q["nonce"]));
    let loc = location(&callback(&w.app, "google", &st).await);
    // Straight on to the app with a code, as Approve would.
    assert!(loc.starts_with(REDIRECT), "{loc}");
    let q: HashMap<String, String> = reqwest::Url::parse(&loc).unwrap().query_pairs().map(|(k, v)| (k.into(), v.into())).collect();
    assert_eq!(q["state"], c.state);
    assert_eq!(count(&w.s, "humans").await, humans + 1, "exactly one new human");
    let form = [
        ("grant_type", "authorization_code"), ("code", q["code"].as_str()), ("redirect_uri", REDIRECT),
        ("client_id", c.id.as_str()), ("code_verifier", c.verifier.as_str()), ("resource", "https://sudo.date/mcp"),
    ];
    let body = form.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&");
    let t = send(&w.app, req("POST", "/oauth/token").header("content-type", "application/x-www-form-urlencoded").body(Body::from(body)).unwrap()).await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.text);
    let at = t.body["access_token"].as_str().unwrap().to_string();

    // The verified email is already on the draft's contact card, so the agent need not ask for it.
    let status = mcp(&w.app, Some(&at), "get_onboarding_status", json!({})).await;
    assert!(status.to_string().contains("newbie@gmail.com"), "{status}");
    // The interview fills in the rest without touching the email; activation links the Google login.
    mcp(&w.app, Some(&at), "update_onboarding_draft", draft("newbie", None)).await;
    assert!(identities(&w.s).await.is_empty(), "linked only at activation");
    let _ = mcp(&w.app, Some(&at), "get_onboarding_status", json!({})).await;
    mcp(&w.app, Some(&at), "activate", serde_json::from_str(ACTIVATE).unwrap()).await;
    let ids = identities(&w.s).await;
    assert_eq!(ids.len(), 1);
    assert_eq!(ids[0].identity_hash, sso::identity_hash(&w.s, "google", "g-new"));

    // Now Google signs them in on the account page, and the emailed sign-in knows their address.
    let st = google_start(&w.app).await;
    *w.stub.id_token.lock().unwrap() = w.signer.token(&claims("g-new", "newbie@gmail.com", json!(true), &st.q["nonce"]));
    let loc = location(&callback(&w.app, "google", &st).await);
    let session = use_sso(&w.app, &loc).await;
    let acct = get(&w.app, "/api/v1/site/account", None, Some(&session)).await;
    assert_eq!(acct.status, StatusCode::OK, "{}", acct.text);
    assert_eq!(count(&w.s, "login_emails").await, 1);

    // A used request cannot make a second account.
    let r = post_json(&w.app, "/api/v1/site/sso/start", None, json!({"provider":"google","oauth_request":request,"new_account":true,"invite_code":"beta-friends"})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND, "{}", r.text);
}
