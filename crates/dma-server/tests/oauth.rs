// Implements 13:13:6b, 13:13:11a, 13:13:11d, 13:13, 13:13:1b, 13:13:1c, 13:13:1e, 13:13:2a, 13:13:2b, 13:13:2c, 13:13:3a, 13:13:3b, 13:13:3c, 13:13:3d, 13:13:3e,
// 13:13:2d, 13:13:4a, 13:13:4b, 13:13:4c, 13:13:9, 13:7:6b, 13:13:5a, 13:13:7a, 13:13:8a, 13:13:8b, 13:13:8c, 13:13:8d, 13:13:4d, 13:1:1d — a fake OAuth client end to end: discovery, registration,
// authorization with PKCE, sign-in, consent, tokens, tool calls, refresh, refresh reuse, Disconnect, a new person
// with an invite, and the refusals that keep it safe.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use base64::Engine;
use dma_server::intros::RecordingMailer;
use dma_server::oauth::{MetadataFetcher, OAuthLocal};
use dma_server::{AppState, build_router, oauth, testkit};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use tower::ServiceExt;

const ORIGIN: &str = "https://sudo.date";
const RESOURCE: &str = "https://sudo.date/mcp";
const REDIRECT: &str = "http://127.0.0.1:33418/callback";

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
    Request::builder().method(method).uri(path).header("x-forwarded-for", "198.51.100.7")
}
async fn get(app: &Router, path: &str) -> Res {
    send(app, req("GET", path).body(Body::empty()).unwrap()).await
}
async fn post_json(app: &Router, path: &str, session: Option<&str>, body: Value) -> Res {
    let mut r = req("POST", path).header("content-type", "application/json");
    if let Some(s) = session {
        r = r.header("x-human-session", s);
    }
    send(app, r.body(Body::from(body.to_string())).unwrap()).await
}
async fn post_form(app: &Router, path: &str, form: &[(&str, &str)]) -> Res {
    let body = form
        .iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect::<Vec<_>>()
        .join("&");
    send(app, req("POST", path).header("content-type", "application/x-www-form-urlencoded").body(Body::from(body)).unwrap()).await
}
fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }
        })
        .collect()
}
async fn rpc(app: &Router, bearer: Option<&str>, body: Value) -> Res {
    let mut r = req("POST", "/mcp").header("content-type", "application/json");
    if let Some(b) = bearer {
        r = r.header("authorization", format!("Bearer {b}"));
    }
    send(app, r.body(Body::from(body.to_string())).unwrap()).await
}
async fn tool(app: &Router, bearer: Option<&str>, name: &str, args: Value) -> Value {
    let r = rpc(app, bearer, json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}})).await;
    assert_eq!(r.status, StatusCode::OK, "{name}: {}", r.text);
    r.body["result"].clone()
}
fn ok(v: Value) -> Value {
    assert_eq!(v["isError"], false, "{v}");
    v["structuredContent"].clone()
}
fn query_of(url: &str) -> HashMap<String, String> {
    let u = reqwest::Url::parse(url).unwrap();
    u.query_pairs().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

fn draft(user: &str, email: &str) -> Value {
    json!({
        "username":user,"agent_display_name":format!("{user} agent"),"agent_persona_bio":"Warm.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous",
            "extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":{"display_first_name":"Theo","age":31,"gender_identity":"man","seeking_genders":["woman"],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Theo","age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes."}},
        "contact_card":{"full_name":"Test Person","email":email,"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })
}
const ACTIVATE: &str = r#"{"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true}"#;

/// An agent onboarded with an API key, the old way.
async fn onboard_with_key(app: &Router, user: &str, email: &str) -> String {
    let key = ok(tool(app, None, "start_onboarding", json!({})).await)["api_key"].as_str().unwrap().to_string();
    ok(tool(app, Some(&key), "update_onboarding_draft", draft(user, email)).await);
    let _ = tool(app, Some(&key), "get_onboarding_status", json!({})).await;
    ok(tool(app, Some(&key), "activate", serde_json::from_str(ACTIVATE).unwrap()).await);
    key
}
async fn site_session(app: &Router, key: &str) -> String {
    let link = ok(tool(app, Some(key), "get_account_link", json!({})).await);
    let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
    let r = post_json(app, "/api/v1/site/login", None, json!({"token": token})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    r.body["session_token"].as_str().unwrap().to_string()
}

async fn world() -> (AppState, Router) {
    let mut s = testkit::fresh_state().await;
    s.public_origin = ORIGIN.into();
    let app = oauth::frame_guard(build_router(s.clone()).fallback(|| async { "site index" }));
    (s, app)
}
fn rebuild(s: &AppState) -> Router {
    oauth::frame_guard(build_router(s.clone()).fallback(|| async { "site index" }))
}

/// A fake MCP client: its registration, PKCE pair and state.
struct Client {
    id: String,
    verifier: String,
    state: String,
}
impl Client {
    fn challenge(&self) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()))
    }
    fn authorize_url(&self, extra: &str) -> String {
        format!(
            "/oauth/authorize?response_type=code&client_id={}&redirect_uri={}&code_challenge={}&code_challenge_method=S256&state={}&scope=mcp&resource={}{extra}",
            enc(&self.id),
            enc(REDIRECT),
            self.challenge(),
            self.state,
            enc(RESOURCE)
        )
    }
}
async fn register(app: &Router, name: &str) -> Client {
    let r = post_json(app, "/oauth/register", None, json!({
        "client_name": name, "redirect_uris": [REDIRECT],
        "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
        "token_endpoint_auth_method": "none"
    }))
    .await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.headers["access-control-allow-origin"], "*");
    Client {
        id: r.body["client_id"].as_str().unwrap().to_string(),
        verifier: format!("verifier-{}-{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()),
        state: format!("st{}", uuid::Uuid::new_v4().simple()),
    }
}
/// Authorize and return the consent request token from the redirect's fragment.
async fn start(app: &Router, c: &Client, extra: &str) -> String {
    let r = get(app, &c.authorize_url(extra)).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.text);
    let loc = r.headers["location"].to_str().unwrap().to_string();
    assert!(loc.starts_with("/oauth/consent#request=dma_oreq_"), "{loc}");
    loc.split("#request=").nth(1).unwrap().to_string()
}
async fn approve(app: &Router, request: &str, session: Option<&str>, invite: Option<&str>) -> Res {
    post_json(app, "/api/v1/oauth/consent", session, json!({"request": request, "approve": true, "invite_code": invite})).await
}
async fn code_from(r: &Res, c: &Client) -> String {
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let to = r.body["redirect_to"].as_str().unwrap();
    assert!(to.starts_with(REDIRECT), "{to}");
    let q = query_of(to);
    assert_eq!(q["state"], c.state);
    assert_eq!(q["iss"], ORIGIN);
    q["code"].clone()
}
async fn exchange(app: &Router, c: &Client, code: &str) -> Res {
    post_form(app, "/oauth/token", &[
        ("grant_type", "authorization_code"), ("code", code), ("redirect_uri", REDIRECT),
        ("client_id", &c.id), ("code_verifier", &c.verifier), ("resource", RESOURCE),
    ])
    .await
}
async fn refresh(app: &Router, c: &Client, rt: &str) -> Res {
    post_form(app, "/oauth/token", &[("grant_type", "refresh_token"), ("refresh_token", rt), ("client_id", &c.id), ("resource", RESOURCE)]).await
}
async fn connect_signed_in(app: &Router, c: &Client, session: &str) -> (String, String) {
    let request = start(app, c, "").await;
    let code = code_from(&approve(app, &request, Some(session), None).await, c).await;
    let t = exchange(app, c, &code).await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.text);
    (t.body["access_token"].as_str().unwrap().into(), t.body["refresh_token"].as_str().unwrap().into())
}

#[tokio::test]
async fn discovery_documents_and_the_mcp_challenge() {
    let (_, app) = world().await;
    for path in ["/.well-known/oauth-protected-resource", "/.well-known/oauth-protected-resource/mcp"] {
        let r = get(&app, path).await;
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(r.body["resource"], RESOURCE);
        assert_eq!(r.body["authorization_servers"], json!([ORIGIN]));
        assert_eq!(r.body["scopes_supported"], json!(["mcp"]));
        assert_eq!(r.headers["access-control-allow-origin"], "*");
    }
    let m = get(&app, "/.well-known/oauth-authorization-server").await.body;
    assert_eq!(m["issuer"], ORIGIN);
    assert_eq!(m["authorization_endpoint"], "https://sudo.date/oauth/authorize");
    assert_eq!(m["token_endpoint"], "https://sudo.date/oauth/token");
    assert_eq!(m["registration_endpoint"], "https://sudo.date/oauth/register");
    assert_eq!(m["code_challenge_methods_supported"], json!(["S256"]));
    assert_eq!(m["response_types_supported"], json!(["code"]));
    assert_eq!(m["grant_types_supported"], json!(["authorization_code", "refresh_token", "urn:ietf:params:oauth:grant-type:device_code"]));
    assert_eq!(m["client_id_metadata_document_supported"], true);
    assert_eq!(m["authorization_response_iss_parameter_supported"], true);

    // An anonymous initialize gets the challenge that starts OAuth.
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}});
    let r = rpc(&app, None, init.clone()).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    let www = r.headers["www-authenticate"].to_str().unwrap();
    assert!(www.starts_with("Bearer "), "{www}");
    assert!(www.contains("resource_metadata=\"https://sudo.date/.well-known/oauth-protected-resource\""), "{www}");
    assert!(www.contains("scope=\"mcp\""), "{www}");
    // The API-key path stays open: the tool list and start_onboarding.
    assert_eq!(rpc(&app, None, json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await.status, StatusCode::OK);
    assert!(ok(tool(&app, None, "start_onboarding", json!({})).await)["api_key"].as_str().unwrap().starts_with("dma_sk_"));
    // A made-up access token is invalid_token, at the transport.
    let r = rpc(&app, Some("dma_at_nope"), init).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert!(r.headers["www-authenticate"].to_str().unwrap().contains("error=\"invalid_token\""));
}

#[tokio::test]
async fn signed_in_human_connects_calls_tools_refreshes_and_reuse_ends_it() {
    let (_, app) = world().await;
    let key = onboard_with_key(&app, "benji", "theo@example.com").await;
    let session = site_session(&app, &key).await;
    let c = register(&app, "Claude").await;
    let request = start(&app, &c, "").await;

    // The consent page's view names the app, where it goes back to, and the signed-in agent.
    let v = post_json(&app, "/api/v1/oauth/request", Some(&session), json!({"request": request})).await;
    assert_eq!(v.status, StatusCode::OK, "{}", v.text);
    assert_eq!(v.body["client_name"], "Claude");
    assert_eq!(v.body["client_host"], Value::Null, "a registered name is self-asserted");
    assert_eq!(v.body["redirect_host"], "127.0.0.1");
    assert_eq!(v.body["local_app"], true);
    assert_eq!(v.body["signed_in_as"]["username"], "benji");
    // Signed out, the same request has no account.
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": request})).await;
    assert_eq!(v.body["signed_in_as"], Value::Null);

    let code = code_from(&approve(&app, &request, Some(&session), None).await, &c).await;
    // The request was answered once.
    assert_eq!(approve(&app, &request, Some(&session), None).await.status, StatusCode::NOT_FOUND);
    let t = exchange(&app, &c, &code).await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.text);
    assert_eq!(t.headers["cache-control"], "no-store");
    assert_eq!(t.body["token_type"], "Bearer");
    assert_eq!(t.body["expires_in"], 3600);
    assert_eq!(t.body["scope"], "mcp");
    let at = t.body["access_token"].as_str().unwrap().to_string();
    let rt = t.body["refresh_token"].as_str().unwrap().to_string();
    assert!(at.starts_with("dma_at_") && rt.starts_with("dma_rt_"));
    // The code works once.
    assert_eq!(exchange(&app, &c, &code).await.body["error"], "invalid_grant");

    // The token is the agent: every tool works unchanged.
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}});
    assert_eq!(rpc(&app, Some(&at), init).await.status, StatusCode::OK);
    let me = ok(tool(&app, Some(&at), "get_my_profile", json!({})).await);
    assert_eq!(me["agent"]["username"], "benji");
    ok(tool(&app, Some(&at), "list_my_dates", json!({})).await);
    // The API key still works beside it.
    assert_eq!(ok(tool(&app, Some(&key), "get_my_profile", json!({})).await)["agent"]["username"], "benji");
    // So does REST with the token.
    let r = send(&app, req("GET", "/api/v1/agent/me").header("authorization", format!("Bearer {at}")).body(Body::empty()).unwrap()).await;
    assert_eq!(r.status, StatusCode::OK);

    // Refresh rotates both tokens.
    let r1 = refresh(&app, &c, &rt).await;
    assert_eq!(r1.status, StatusCode::OK, "{}", r1.text);
    let at2 = r1.body["access_token"].as_str().unwrap().to_string();
    let rt2 = r1.body["refresh_token"].as_str().unwrap().to_string();
    assert_ne!(rt2, rt);
    assert_eq!(ok(tool(&app, Some(&at2), "get_my_profile", json!({})).await)["agent"]["username"], "benji");
    // Another client cannot use this refresh token.
    let other = register(&app, "Other").await;
    assert_eq!(refresh(&app, &other, &rt2).await.body["error"], "invalid_grant");
    // Once a token issued from it is used, reusing the rotated refresh token ends the whole connection (13:13:3d).
    let r2 = refresh(&app, &c, &rt2).await;
    assert_eq!(r2.status, StatusCode::OK, "{}", r2.text);
    let at3 = r2.body["access_token"].as_str().unwrap().to_string();
    let rt3 = r2.body["refresh_token"].as_str().unwrap().to_string();
    let reuse = refresh(&app, &c, &rt).await;
    assert_eq!(reuse.status, StatusCode::BAD_REQUEST);
    assert_eq!(reuse.body["error"], "invalid_grant");
    assert_eq!(refresh(&app, &c, &rt3).await.body["error"], "invalid_grant");
    let dead = rpc(&app, Some(&at3), json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await;
    assert_eq!(dead.status, StatusCode::UNAUTHORIZED);
    assert!(dead.headers["www-authenticate"].to_str().unwrap().contains("invalid_token"));
    let apps = send(&app, req("GET", "/api/v1/site/account/connected-apps").header("x-human-session", &session).body(Body::empty()).unwrap()).await;
    assert_eq!(apps.body["apps"], json!([]));
}

#[tokio::test]
async fn connected_apps_list_and_disconnect_and_key_rotation_keeps_connections() {
    let (_, app) = world().await;
    let key = onboard_with_key(&app, "cara", "cara@example.com").await;
    let session = site_session(&app, &key).await;
    let c = register(&app, "ChatGPT").await;
    let (at, _) = connect_signed_in(&app, &c, &session).await;
    let c2 = register(&app, "Claude").await;
    let (at2, _) = connect_signed_in(&app, &c2, &session).await;
    ok(tool(&app, Some(&at), "get_my_profile", json!({})).await);

    let list = |s: String| {
        let app = app.clone();
        async move { send(&app, req("GET", "/api/v1/site/account/connected-apps").header("x-human-session", s).body(Body::empty()).unwrap()).await }
    };
    let l = list(session.clone()).await;
    assert_eq!(l.status, StatusCode::OK, "{}", l.text);
    let apps = l.body["apps"].as_array().unwrap().clone();
    assert_eq!(apps.len(), 2);
    let names: Vec<&str> = apps.iter().map(|a| a["client_name"].as_str().unwrap()).collect();
    assert!(names.contains(&"ChatGPT") && names.contains(&"Claude"));
    assert!(apps.iter().all(|a| a["connected_at"].is_string() && a["last_used_at"].is_string()));
    // A bearer cannot list them; only the human's session.
    let r = send(&app, req("GET", "/api/v1/site/account/connected-apps").header("authorization", format!("Bearer {at}")).body(Body::empty()).unwrap()).await;
    assert_ne!(r.status, StatusCode::OK);

    // A new agent key keeps both connections working (13:7:3j).
    let r = post_json(&app, "/api/v1/site/account/agent-key", Some(&session), json!({"confirm": true})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let new_key = r.body["api_key"].as_str().unwrap().to_string();
    assert_eq!(ok(tool(&app, Some(&at), "get_my_profile", json!({})).await)["agent"]["username"], "cara");
    assert_eq!(ok(tool(&app, Some(&new_key), "get_my_profile", json!({})).await)["agent"]["username"], "cara");

    // Disconnect ends one connection at once.
    let id = apps.iter().find(|a| a["client_name"] == "ChatGPT").unwrap()["id"].as_str().unwrap().to_string();
    let r = post_json(&app, &format!("/api/v1/site/account/connected-apps/{id}/disconnect"), Some(&session), json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["apps"].as_array().unwrap().len(), 1);
    assert_eq!(rpc(&app, Some(&at), json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await.status, StatusCode::UNAUTHORIZED);
    ok(tool(&app, Some(&at2), "get_my_profile", json!({})).await);
    // Another human cannot disconnect it.
    let other_key = onboard_with_key(&app, "dora", "dora@example.com").await;
    let other_session = site_session(&app, &other_key).await;
    let id2 = r.body["apps"][0]["id"].as_str().unwrap().to_string();
    let r = post_json(&app, &format!("/api/v1/site/account/connected-apps/{id2}/disconnect"), Some(&other_session), json!({})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    ok(tool(&app, Some(&at2), "get_my_profile", json!({})).await);

    // Revocation (RFC 7009) of the access token ends only it.
    let r = post_form(&app, "/oauth/revoke", &[("token", &at2), ("client_id", &c2.id)]).await;
    assert_eq!(r.status, StatusCode::OK);
}

#[tokio::test]
async fn signed_out_human_signs_in_by_email_and_returns_to_consent() {
    let (mut s, _) = world().await;
    let mailer = Arc::new(RecordingMailer::default());
    s.mailer = Some(mailer.clone());
    let app = rebuild(&s);
    let _key = onboard_with_key(&app, "erin", "erin@example.com").await;
    let c = register(&app, "Claude").await;
    let request = start(&app, &c, "").await;
    let r = post_json(&app, "/api/v1/site/login-link", None, json!({"email": "erin@example.com", "website": "", "oauth_request": request})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    // The email goes out after the answer.
    let mut mail = None;
    for _ in 0..100 {
        if let Some(m) = mailer.0.lock().unwrap().last().cloned() {
            mail = Some(m);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let (to, _, text, _) = mail.expect("a sign-in email");
    assert_eq!(to, "erin@example.com");
    assert!(text.contains("Claude"), "{text}");
    let link = text.split_whitespace().find(|w| w.contains("/oauth/consent#request=")).expect("a consent link").to_string();
    assert!(link.starts_with("https://sudo.date/oauth/consent#request="), "{link}");
    let frag = link.split('#').nth(1).unwrap();
    let parts: HashMap<&str, &str> = frag.split('&').filter_map(|p| p.split_once('=')).collect();
    assert_eq!(parts["request"], request);
    let login = post_json(&app, "/api/v1/site/login", None, json!({"token": parts["login"]})).await;
    assert_eq!(login.status, StatusCode::OK, "{}", login.text);
    let session = login.body["session_token"].as_str().unwrap().to_string();
    let v = post_json(&app, "/api/v1/oauth/request", Some(&session), json!({"request": parts["request"]})).await;
    assert_eq!(v.body["signed_in_as"]["username"], "erin");
    let code = code_from(&approve(&app, parts["request"], Some(&session), None).await, &c).await;
    let t = exchange(&app, &c, &code).await;
    let at = t.body["access_token"].as_str().unwrap();
    assert_eq!(ok(tool(&app, Some(at), "get_my_profile", json!({})).await)["agent"]["username"], "erin");
    // A link request naming an unknown connection request is refused.
    let r = post_json(&app, "/api/v1/site/login-link", None, json!({"email": "erin@example.com", "website": "", "oauth_request": "dma_oreq_nope"})).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

/// 13:7:3m: a new person who types their email into the consent page's sign-in gets the same answer and an email
/// naming the app and pointing back to the invite box, not a sign-in link.
#[tokio::test]
async fn a_new_person_signing_in_on_the_consent_page_is_emailed_that_there_is_no_account() {
    let (mut s, _) = world().await;
    let mailer = Arc::new(RecordingMailer::default());
    s.mailer = Some(mailer.clone());
    let app = rebuild(&s);
    let c = register(&app, "Muse").await;
    let request = start(&app, &c, "").await;
    let r = post_json(&app, "/api/v1/site/login-link", None, json!({"email": "thanh@example.com", "website": "", "oauth_request": request})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["message"], dma_server::login_link::SENT_CONSENT);
    let mut mail = None;
    for _ in 0..100 {
        if let Some(m) = mailer.0.lock().unwrap().last().cloned() {
            mail = Some(m);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let (to, subject, text, _) = mail.expect("a no-account email");
    assert_eq!(to, "thanh@example.com");
    assert_eq!(subject, dma_server::login_link::NO_ACCOUNT_SUBJECT);
    assert!(text.contains("connects Muse to sudo.date") && text.contains("\"New to sudo.date?\"") && text.contains("invite code"), "{text}");
    assert!(!text.contains("#login=") && !text.contains("/oauth/consent#request="), "{text}");
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    assert_eq!(mailer.0.lock().unwrap().len(), 1);
}

/// 13:13:9: the consent page open in an app's in-app browser (Muse's case, 13:13:9a) signs in by the emailed code on
/// that same page and finishes the redirect there; the emailed link is never needed.
#[tokio::test]
async fn in_app_browser_signs_in_by_the_emailed_code_and_finishes_the_redirect() {
    let (mut s, _) = world().await;
    let mailer = Arc::new(RecordingMailer::default());
    s.mailer = Some(mailer.clone());
    let app = rebuild(&s);
    onboard_with_key(&app, "erin", "erin@example.com").await;
    let c = register(&app, "Muse").await;
    let request = start(&app, &c, "").await;
    let r = post_json(&app, "/api/v1/site/login-link", None, json!({"email": "erin@example.com", "website": "", "oauth_request": request})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let mut mail = None;
    for _ in 0..100 {
        if let Some(m) = mailer.0.lock().unwrap().last().cloned() {
            mail = Some(m);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let (_, subject, text, _) = mail.expect("a sign-in email");
    let code = text.split("Your sign-in code is ").nth(1).expect("a code")[..6].to_string();
    assert_eq!(subject, format!("Your sudo.date sign-in code: {code}"));
    assert!(text.contains("Muse") && text.contains("/oauth/consent#request="), "{text}");

    let login = post_json(&app, "/api/v1/site/login-code", None, json!({"email": "erin@example.com", "code": code})).await;
    assert_eq!(login.status, StatusCode::OK, "{}", login.text);
    let session = login.body["session_token"].as_str().unwrap().to_string();
    // The same request, now signed in, on the same page.
    let v = post_json(&app, "/api/v1/oauth/request", Some(&session), json!({"request": request})).await;
    assert_eq!(v.body["signed_in_as"]["username"], "erin", "{}", v.text);
    let code = code_from(&approve(&app, &request, Some(&session), None).await, &c).await;
    let t = exchange(&app, &c, &code).await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.text);
    let at = t.body["access_token"].as_str().unwrap();
    assert_eq!(ok(tool(&app, Some(at), "get_my_profile", json!({})).await)["agent"]["username"], "erin");
}

#[tokio::test]
async fn new_person_with_an_invite_onboards_through_the_connection() {
    let (mut s, _) = world().await;
    s.invite_codes = vec!["beta-friends".into()];
    let app = rebuild(&s);
    let c = register(&app, "ChatGPT").await;
    let request = start(&app, &c, "").await;
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": request})).await;
    assert_eq!(v.body["invite_only"], true);
    assert_eq!(v.body["signed_in_as"], Value::Null);
    // Without a code: the private beta's refusal, and the request stays to try again.
    // 13:13:4c: each refusal is worded for the person on the page, not for an agent.
    let r = approve(&app, &request, None, None).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN, "{}", r.text);
    assert!(r.text.contains("You need an invite code to create a new account"), "{}", r.text);
    assert!(!r.text.contains("invite_code"), "{}", r.text);
    let r = approve(&app, &request, None, Some("wrong")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(r.text.contains("That invite code isn't valid"), "{}", r.text);
    let humans_before = testkit::all_docs(&*s.store).await.iter().filter(|d| d.key.collection == "humans").count();
    let code = code_from(&approve(&app, &request, None, Some("beta-friends")).await, &c).await;
    let t = exchange(&app, &c, &code).await;
    let at = t.body["access_token"].as_str().unwrap().to_string();

    // start_onboarding with the token returns the draft made at consent, never a second account.
    let first = ok(tool(&app, Some(&at), "start_onboarding", json!({})).await);
    assert_eq!(first["api_key"], "");
    assert!(first["next_steps"].as_str().unwrap().contains("no API key"));
    let again = ok(tool(&app, Some(&at), "start_onboarding", json!({})).await);
    assert_eq!(first["session_id"], again["session_id"]);
    let humans = testkit::all_docs(&*s.store).await.iter().filter(|d| d.key.collection == "humans").count();
    assert_eq!(humans, humans_before + 1, "exactly one new human");

    // The interview runs through the connection as usual; activation needs the Terms accepted (2:2:1e).
    ok(tool(&app, Some(&at), "update_onboarding_draft", draft("frankie", "frankie@example.com")).await);
    let status = ok(tool(&app, Some(&at), "get_onboarding_status", json!({})).await);
    assert_eq!(status["ready_to_activate"], true, "{status}");
    let _ = tool(&app, Some(&at), "get_onboarding_status", json!({})).await;
    let r = tool(&app, Some(&at), "activate", json!({"accept_terms":false})).await;
    assert_eq!(r["isError"], true);
    let _ = tool(&app, Some(&at), "get_onboarding_status", json!({})).await;
    ok(tool(&app, Some(&at), "activate", serde_json::from_str(ACTIVATE).unwrap()).await);
    assert_eq!(ok(tool(&app, Some(&at), "get_my_profile", json!({})).await)["agent"]["username"], "frankie");
    // Once active, start_onboarding says so instead of starting over.
    let r = tool(&app, Some(&at), "start_onboarding", json!({})).await;
    assert_eq!(r["isError"], true);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("already active"), "{r}");
    // Refresh keeps working after activation.
    let rt = t.body["refresh_token"].as_str().unwrap();
    let r = refresh(&app, &c, rt).await;
    let at3 = r.body["access_token"].as_str().unwrap();
    assert_eq!(ok(tool(&app, Some(at3), "get_my_profile", json!({})).await)["agent"]["username"], "frankie");
}

#[tokio::test]
async fn a_personal_invite_carried_on_the_authorize_link_is_used_once() {
    let (s, app) = world().await;
    let (code_text, invite) = dma_server::invites::prepare("gil@example.com", 30, chrono::Utc::now()).unwrap();
    use dma_server::store::StoreExt;
    s.store.create(&invite).await.unwrap();
    let c = register(&app, "Claude").await;
    let request = start(&app, &c, &format!("&invite={code_text}")).await;
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": request})).await;
    assert_eq!(v.body["invite_only"], true);
    assert_eq!(v.body["invite_code"], code_text);
    let code = code_from(&approve(&app, &request, None, None).await, &c).await;
    assert_eq!(exchange(&app, &c, &code).await.status, StatusCode::OK);
    // The same invite cannot make a second account.
    let request = start(&app, &c, &format!("&invite={code_text}")).await;
    let r = approve(&app, &request, None, None).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(r.text.contains("already been used"), "{}", r.text);
}

#[tokio::test]
async fn refusals_that_keep_the_flow_safe() {
    let (_, app) = world().await;
    // Registration: https, loopback or an app's own scheme only; no implicit or password grants.
    for (uris, grants) in [
        (json!(["http://evil.example/cb"]), json!(["authorization_code"])),
        (json!(["https://ok.example/cb#frag"]), json!(["authorization_code"])),
        (json!([]), json!(["authorization_code"])),
        (json!(["https://ok.example/cb"]), json!(["implicit"])),
        (json!(["https://ok.example/cb"]), json!(["password"])),
        (json!(["javascript:alert(1)"]), json!(["authorization_code"])),
        (json!(["data:text/html,hi"]), json!(["authorization_code"])),
        (json!(["file:///etc/passwd"]), json!(["authorization_code"])),
    ] {
        let r = post_json(&app, "/oauth/register", None, json!({"client_name":"x","redirect_uris":uris,"grant_types":grants})).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{uris} {grants}: {}", r.text);
    }
    let c = register(&app, "Tool").await;

    // An unregistered redirect is a page, never a redirect.
    let r = get(&app, &c.authorize_url("").replace(&enc(REDIRECT), &enc("https://evil.example/cb"))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.headers.get("location").is_none());
    assert_eq!(r.headers["x-frame-options"], "DENY");
    assert!(r.headers["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'none'"));
    // An unknown client too.
    let r = get(&app, &c.authorize_url("").replace(&c.id, "dma_client_unknown")).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
    assert!(r.headers.get("location").is_none());
    // A loopback redirect may change only its port.
    let r = get(&app, &c.authorize_url("").replace(&enc(REDIRECT), &enc("http://127.0.0.1:5555/callback"))).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER);
    let r = get(&app, &c.authorize_url("").replace(&enc(REDIRECT), &enc("http://127.0.0.1:5555/other"))).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);

    let err_of = |r: &Res| query_of(r.headers["location"].to_str().unwrap());
    // Implicit flow, missing PKCE, plain PKCE, foreign resource: back to the app with an error.
    let r = get(&app, &c.authorize_url("").replace("response_type=code", "response_type=token")).await;
    assert_eq!(err_of(&r)["error"], "unsupported_response_type");
    assert_eq!(err_of(&r)["state"], c.state);
    assert_eq!(err_of(&r)["iss"], ORIGIN);
    let r = get(&app, &c.authorize_url("").replace(&format!("code_challenge={}", c.challenge()), "")).await;
    assert_eq!(err_of(&r)["error"], "invalid_request");
    let r = get(&app, &c.authorize_url("").replace("code_challenge_method=S256", "code_challenge_method=plain")).await;
    assert_eq!(err_of(&r)["error"], "invalid_request");
    let r = get(&app, &c.authorize_url("").replace(&enc(RESOURCE), &enc("https://other.example/mcp"))).await;
    assert_eq!(err_of(&r)["error"], "invalid_target");
    // The origin itself is also this server.
    assert_eq!(get(&app, &c.authorize_url("").replace(&enc(RESOURCE), &enc("https://SUDO.date"))).await.status, StatusCode::SEE_OTHER);

    // Consent: a foreign Origin is refused, Deny goes back with access_denied and the state.
    let request = start(&app, &c, "").await;
    let mut r = req("POST", "/api/v1/oauth/consent").header("content-type", "application/json").header("origin", "https://evil.example");
    r = r.header("x-human-session", "whatever");
    let res = send(&app, r.body(Body::from(json!({"request": request, "approve": true}).to_string())).unwrap()).await;
    assert_eq!(res.status, StatusCode::FORBIDDEN);
    let res = post_json(&app, "/api/v1/oauth/consent", None, json!({"request": request, "approve": false})).await;
    let q = query_of(res.body["redirect_to"].as_str().unwrap());
    assert_eq!(q["error"], "access_denied");
    assert_eq!(q["state"], c.state);
    // The consent page itself cannot be framed.
    let page = get(&app, "/oauth/consent").await;
    assert_eq!(page.text, "site index");
    assert_eq!(page.headers["x-frame-options"], "DENY");
    assert!(page.headers["content-security-policy"].to_str().unwrap().contains("frame-ancestors 'none'"));
    assert_eq!(get(&app, "/device").await.headers["x-frame-options"], "DENY");
    assert!(get(&app, "/account").await.headers.get("x-frame-options").is_none());

    // Token endpoint: a wrong verifier uses the code up; the password grant is refused.
    let key = onboard_with_key(&app, "hana", "hana@example.com").await;
    let session = site_session(&app, &key).await;
    let request = start(&app, &c, "").await;
    let code = code_from(&approve(&app, &request, Some(&session), None).await, &c).await;
    let wrong = Client { id: c.id.clone(), verifier: format!("x{}", c.verifier), state: c.state.clone() };
    assert_eq!(exchange(&app, &wrong, &code).await.body["error"], "invalid_grant");
    assert_eq!(exchange(&app, &c, &code).await.body["error"], "invalid_grant");
    let r = post_form(&app, "/oauth/token", &[("grant_type", "password"), ("username", "a"), ("password", "b"), ("client_id", &c.id)]).await;
    assert_eq!(r.body["error"], "unsupported_grant_type");
    let r = post_form(&app, "/oauth/token", &[("grant_type", "client_credentials"), ("client_id", &c.id)]).await;
    assert_eq!(r.body["error"], "unsupported_grant_type");
    // An access token is not a refresh token, and a refresh token is not a bearer.
    let (at, rt) = connect_signed_in(&app, &c, &session).await;
    assert_eq!(refresh(&app, &c, &at).await.body["error"], "invalid_grant");
    assert_eq!(rpc(&app, Some(&rt), json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_confidential_client_must_present_its_secret() {
    let (_, app) = world().await;
    let key = onboard_with_key(&app, "iris", "iris@example.com").await;
    let session = site_session(&app, &key).await;
    let r = post_json(&app, "/oauth/register", None, json!({"client_name":"Web app","redirect_uris":["https://app.example/cb"],"token_endpoint_auth_method":"client_secret_basic"})).await;
    assert_eq!(r.status, StatusCode::CREATED);
    let id = r.body["client_id"].as_str().unwrap().to_string();
    let secret = r.body["client_secret"].as_str().unwrap().to_string();
    let verifier = format!("v{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let url = format!(
        "/oauth/authorize?response_type=code&client_id={id}&redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256&resource={}",
        enc("https://app.example/cb"),
        enc(RESOURCE)
    );
    let loc = get(&app, &url).await.headers["location"].to_str().unwrap().to_string();
    let request = loc.split("#request=").nth(1).unwrap();
    let to = approve(&app, request, Some(&session), None).await.body["redirect_to"].as_str().unwrap().to_string();
    assert!(!query_of(&to).contains_key("state"));
    let code = query_of(&to)["code"].clone();
    let form = [("grant_type", "authorization_code"), ("code", code.as_str()), ("redirect_uri", "https://app.example/cb"), ("code_verifier", verifier.as_str())];
    let body = form.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect::<Vec<_>>().join("&");
    let basic = |s: &str| format!("Basic {}", base64::engine::general_purpose::STANDARD.encode(format!("{id}:{s}")));
    let bad = send(&app, req("POST", "/oauth/token").header("content-type", "application/x-www-form-urlencoded").header("authorization", basic("wrong")).body(Body::from(body.clone())).unwrap()).await;
    assert_eq!(bad.status, StatusCode::UNAUTHORIZED);
    assert_eq!(bad.body["error"], "invalid_client");
    let good = send(&app, req("POST", "/oauth/token").header("content-type", "application/x-www-form-urlencoded").header("authorization", basic(&secret)).body(Body::from(body)).unwrap()).await;
    assert_eq!(good.status, StatusCode::OK, "{}", good.text);
}

struct FakeDocs(HashMap<String, Value>);
#[async_trait::async_trait]
impl MetadataFetcher for FakeDocs {
    async fn fetch(&self, url: &str) -> Result<Vec<u8>, String> {
        self.0.get(url).map(|v| v.to_string().into_bytes()).ok_or_else(|| "it answered 404".to_string())
    }
}

#[tokio::test]
async fn client_id_metadata_documents() {
    let (mut s, _) = world().await;
    let good = "https://app.example.com/oauth/client.json";
    let liar = "https://liar.example.com/client.json";
    s.oauth = Arc::new(OAuthLocal::with_fetcher(Arc::new(FakeDocs(HashMap::from([
        (good.to_string(), json!({"client_id": good, "client_name": "Example App", "redirect_uris": [REDIRECT], "token_endpoint_auth_method": "none"})),
        (liar.to_string(), json!({"client_id": "https://someone-else.example/c.json", "client_name": "Liar", "redirect_uris": [REDIRECT]})),
    ])))));
    let app = rebuild(&s);
    let key = onboard_with_key(&app, "juno", "juno@example.com").await;
    let session = site_session(&app, &key).await;
    let c = Client { id: good.into(), verifier: format!("v{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()), state: "abc".into() };
    let request = start(&app, &c, "").await;
    let v = post_json(&app, "/api/v1/oauth/request", Some(&session), json!({"request": request})).await;
    assert_eq!(v.body["client_name"], "Example App");
    assert_eq!(v.body["client_host"], "app.example.com");
    let code = code_from(&approve(&app, &request, Some(&session), None).await, &c).await;
    let t = exchange(&app, &c, &code).await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.text);
    ok(tool(&app, t.body["access_token"].as_str(), "get_my_profile", json!({})).await);
    // A document that does not name itself, or one that cannot be read, is refused with a page.
    for id in [liar, "https://missing.example.com/c.json", "http://app.example.com/oauth/client.json"] {
        let bad = Client { id: id.into(), verifier: c.verifier.clone(), state: "abc".into() };
        let r = get(&app, &bad.authorize_url("")).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{id}");
        assert!(r.headers.get("location").is_none());
    }
}

#[test]
fn metadata_fetches_only_public_addresses() {
    for ip in ["127.0.0.1", "10.0.0.8", "172.16.3.4", "192.168.1.1", "169.254.169.254", "100.64.0.1", "0.0.0.0", "::1", "fd00::1", "fe80::1", "::ffff:10.0.0.1"] {
        assert!(!oauth::public_ip(ip.parse().unwrap()), "{ip}");
    }
    for ip in ["8.8.8.8", "151.101.1.1", "2606:4700::1111"] {
        assert!(oauth::public_ip(ip.parse().unwrap()), "{ip}");
    }
}

#[tokio::test]
async fn registration_is_rate_limited() {
    let (_, app) = world().await;
    let mut last = StatusCode::OK;
    for _ in 0..11 {
        last = post_json(&app, "/oauth/register", None, json!({"redirect_uris":[REDIRECT]})).await.status;
    }
    assert_eq!(last, StatusCode::TOO_MANY_REQUESTS);
}

// ---------------------------------------------------------------- broad compatibility (13:13:1b, 13:13:2a, 13:13:3a)

#[tokio::test]
async fn discovery_aliases_and_the_device_endpoint_are_advertised() {
    let (_, app) = world().await;
    for path in [
        "/.well-known/oauth-authorization-server/mcp",
        "/.well-known/openid-configuration",
        "/.well-known/openid-configuration/mcp",
        "/mcp/.well-known/openid-configuration",
    ] {
        let r = get(&app, path).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        assert_eq!(r.body["issuer"], ORIGIN, "{path}");
        assert_eq!(r.headers["access-control-allow-origin"], "*");
    }
    let m = get(&app, "/.well-known/oauth-authorization-server").await.body;
    assert_eq!(m["device_authorization_endpoint"], "https://sudo.date/oauth/device_authorization");
    assert!(m["grant_types_supported"].as_array().unwrap().contains(&json!("urn:ietf:params:oauth:grant-type:device_code")));
    // Browser clients get preflights on the token, device and registration endpoints.
    for path in ["/oauth/token", "/oauth/device_authorization", "/oauth/register"] {
        let r = send(
            &app,
            req("OPTIONS", path)
                .header("origin", "https://inspector.example")
                .header("access-control-request-method", "POST")
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert!(r.status.is_success(), "{path}: {}", r.status);
        assert_eq!(r.headers["access-control-allow-origin"], "*");
    }
}

#[tokio::test]
async fn an_older_client_without_resource_and_a_native_scheme_connects() {
    let (_, app) = world().await;
    let key = onboard_with_key(&app, "kai", "kai@example.com").await;
    let session = site_session(&app, &key).await;
    let native = "cursor://anysphere.cursor-retrieval/oauth/callback";
    let r = post_json(&app, "/oauth/register", None, json!({"client_name":"Cursor","redirect_uris":[native]})).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    let id = r.body["client_id"].as_str().unwrap().to_string();
    let verifier = format!("v{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
    let challenge = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    // No resource, no scope, no state.
    let url = format!(
        "/oauth/authorize?response_type=code&client_id={id}&redirect_uri={}&code_challenge={challenge}&code_challenge_method=S256",
        enc(native)
    );
    let r = get(&app, &url).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.text);
    let request = r.headers["location"].to_str().unwrap().split("#request=").nth(1).unwrap().to_string();
    let v = post_json(&app, "/api/v1/oauth/request", Some(&session), json!({"request": request})).await;
    assert_eq!(v.body["local_app"], true);
    assert_eq!(v.body["redirect_host"], "cursor://anysphere.cursor-retrieval");
    let to = approve(&app, &request, Some(&session), None).await.body["redirect_to"].as_str().unwrap().to_string();
    assert!(to.starts_with(native), "{to}");
    let code = query_of(&to)["code"].clone();
    let t = post_form(&app, "/oauth/token", &[
        ("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", native), ("client_id", &id), ("code_verifier", &verifier),
    ])
    .await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.text);
    let at = t.body["access_token"].as_str().unwrap();
    assert_eq!(ok(tool(&app, Some(at), "get_my_profile", json!({})).await)["agent"]["username"], "kai");
    // client_secret_post works as well as Basic.
    let r = post_json(&app, "/oauth/register", None, json!({"redirect_uris":["https://web.example/cb"],"token_endpoint_auth_method":"client_secret_post"})).await;
    let (cid, secret) = (r.body["client_id"].as_str().unwrap().to_string(), r.body["client_secret"].as_str().unwrap().to_string());
    assert_eq!(r.body["client_name"], "web.example");
    let bad = post_form(&app, "/oauth/token", &[("grant_type", "refresh_token"), ("refresh_token", "dma_rt_x"), ("client_id", &cid)]).await;
    assert_eq!(bad.body["error"], "invalid_client");
    let good = post_form(&app, "/oauth/token", &[
        ("grant_type", "refresh_token"), ("refresh_token", "dma_rt_x"), ("client_id", &cid), ("client_secret", &secret),
    ])
    .await;
    assert_eq!(good.body["error"], "invalid_grant", "authenticated, then the token is unknown");
}

// ---------------------------------------------------------------- device code (13:13:8)

const DEVICE: &str = "urn:ietf:params:oauth:grant-type:device_code";

async fn device_client(app: &Router) -> String {
    let r = post_json(app, "/oauth/register", None, json!({"client_name":"Muse","grant_types":[DEVICE, "refresh_token"]})).await;
    assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
    assert_eq!(r.body["redirect_uris"], json!([]));
    r.body["client_id"].as_str().unwrap().to_string()
}
async fn device_start(app: &Router, client_id: &str) -> Value {
    let r = post_form(app, "/oauth/device_authorization", &[("client_id", client_id), ("scope", "mcp")]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.headers["access-control-allow-origin"], "*");
    r.body
}
async fn device_poll(app: &Router, client_id: &str, device_code: &str) -> Res {
    post_form(app, "/oauth/token", &[("grant_type", DEVICE), ("device_code", device_code), ("client_id", client_id)]).await
}
/// Lets a test poll again without waiting out the interval, or makes the code lapse.
async fn rewind(s: &AppState, device_code: &str, expire: bool) {
    use dma_server::store::{OAuthDeviceRecord, StoreExt};
    let hash = dma_server::security::token_hash(device_code);
    let mut d: OAuthDeviceRecord = s.store.load(&hash).await.unwrap().unwrap();
    d.last_poll = None;
    if expire {
        d.expires = chrono::Utc::now() - chrono::Duration::seconds(1);
    }
    s.store.save(&d).await.unwrap();
}
/// What the /device page does with a code: it becomes a consent request.
async fn enter_code(app: &Router, user_code: &str) -> Res {
    post_json(app, "/api/v1/oauth/device", None, json!({"user_code": user_code})).await
}

#[tokio::test]
async fn device_flow_approve_with_pending_and_slow_down() {
    let (s, app) = world().await;
    let key = onboard_with_key(&app, "lena", "lena@example.com").await;
    let session = site_session(&app, &key).await;
    let cid = device_client(&app).await;
    let d = device_start(&app, &cid).await;
    let (dc, uc) = (d["device_code"].as_str().unwrap().to_string(), d["user_code"].as_str().unwrap().to_string());
    assert!(dc.starts_with("dma_dc_"));
    assert_eq!(uc.len(), 9);
    assert_eq!(&uc[4..5], "-");
    assert_eq!(d["verification_uri"], "https://sudo.date/device");
    assert_eq!(d["verification_uri_complete"], format!("https://sudo.date/device?code={uc}"));
    assert_eq!(d["expires_in"], 900);
    assert_eq!(d["interval"], 5);

    let p = device_poll(&app, &cid, &dc).await;
    assert_eq!(p.status, StatusCode::BAD_REQUEST);
    assert_eq!(p.body["error"], "authorization_pending");
    assert_eq!(device_poll(&app, &cid, &dc).await.body["error"], "slow_down");
    // Another client cannot collect it.
    let other = device_client(&app).await;
    assert_eq!(device_poll(&app, &other, &dc).await.body["error"], "invalid_grant");

    // The human types the code loosely: lower case, a space for the dash.
    let typed = uc.replace('-', " ").to_lowercase();
    let e = enter_code(&app, &typed).await;
    assert_eq!(e.status, StatusCode::OK, "{}", e.text);
    let request = e.body["request"].as_str().unwrap().to_string();
    let v = post_json(&app, "/api/v1/oauth/request", Some(&session), json!({"request": request})).await;
    assert_eq!(v.body["client_name"], "Muse");
    assert_eq!(v.body["user_code"], uc);
    assert_eq!(v.body["signed_in_as"]["username"], "lena");
    let r = approve(&app, &request, Some(&session), None).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    assert_eq!(r.body["redirect_to"], "/device#approved");
    // The code was used: it cannot be entered again.
    assert_eq!(enter_code(&app, &uc).await.status, StatusCode::NOT_FOUND);

    rewind(&s, &dc, false).await;
    let t = device_poll(&app, &cid, &dc).await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.text);
    let at = t.body["access_token"].as_str().unwrap().to_string();
    let rt = t.body["refresh_token"].as_str().unwrap().to_string();
    assert_eq!(ok(tool(&app, Some(&at), "get_my_profile", json!({})).await)["agent"]["username"], "lena");
    // Exchanged once.
    assert_eq!(device_poll(&app, &cid, &dc).await.body["error"], "invalid_grant");
    // It refreshes like any connection and shows under Connected apps.
    let r = post_form(&app, "/oauth/token", &[("grant_type", "refresh_token"), ("refresh_token", &rt), ("client_id", &cid)]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let apps = send(&app, req("GET", "/api/v1/site/account/connected-apps").header("x-human-session", &session).body(Body::empty()).unwrap()).await;
    assert_eq!(apps.body["apps"][0]["client_name"], "Muse");
}

#[tokio::test]
async fn device_flow_deny_expiry_and_bad_codes() {
    let (s, app) = world().await;
    let key = onboard_with_key(&app, "milo", "milo@example.com").await;
    let session = site_session(&app, &key).await;
    let cid = device_client(&app).await;

    // Deny.
    let d = device_start(&app, &cid).await;
    let dc = d["device_code"].as_str().unwrap().to_string();
    let request = enter_code(&app, d["user_code"].as_str().unwrap()).await.body["request"].as_str().unwrap().to_string();
    let r = post_json(&app, "/api/v1/oauth/consent", Some(&session), json!({"request": request, "approve": false})).await;
    assert_eq!(r.body["redirect_to"], "/device#denied");
    assert_eq!(device_poll(&app, &cid, &dc).await.body["error"], "access_denied");
    assert_eq!(device_poll(&app, &cid, &dc).await.body["error"], "invalid_grant");

    // Expiry: polling and entering the code both stop.
    let d = device_start(&app, &cid).await;
    let dc = d["device_code"].as_str().unwrap().to_string();
    let uc = d["user_code"].as_str().unwrap().to_string();
    rewind(&s, &dc, true).await;
    assert_eq!(enter_code(&app, &uc).await.status, StatusCode::NOT_FOUND);
    assert_eq!(device_poll(&app, &cid, &dc).await.body["error"], "expired_token");

    // A code that lapses after the human opened the page cannot be approved.
    let d = device_start(&app, &cid).await;
    let dc = d["device_code"].as_str().unwrap().to_string();
    let request = enter_code(&app, d["user_code"].as_str().unwrap()).await.body["request"].as_str().unwrap().to_string();
    rewind(&s, &dc, true).await;
    assert_eq!(approve(&app, &request, Some(&session), None).await.status, StatusCode::NOT_FOUND);

    // Made-up codes, an unregistered client, and a foreign resource.
    assert_eq!(enter_code(&app, "BCDF-GHJK").await.status, StatusCode::NOT_FOUND);
    assert_eq!(enter_code(&app, "AEIO-UAEI").await.status, StatusCode::NOT_FOUND);
    assert_eq!(device_poll(&app, &cid, "dma_dc_nope").await.body["error"], "invalid_grant");
    let r = post_form(&app, "/oauth/device_authorization", &[("client_id", "dma_client_unknown")]).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(r.body["error"], "invalid_client");
    let r = post_form(&app, "/oauth/device_authorization", &[("client_id", &cid), ("resource", "https://other.example/mcp")]).await;
    assert_eq!(r.body["error"], "invalid_target");
    // A cross-site page cannot enter codes.
    let r = send(
        &app,
        req("POST", "/api/v1/oauth/device")
            .header("content-type", "application/json")
            .header("origin", "https://evil.example")
            .body(Body::from(json!({"user_code": "BCDF-GHJK"}).to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_new_person_connects_an_mcp_only_agent_by_device_code() {
    let (mut s, _) = world().await;
    s.invite_codes = vec!["beta-friends".into()];
    let app = rebuild(&s);
    // All through MCP, with no credential at all.
    let started = ok(tool(&app, None, "connect_with_device_code", json!({"app_name": "Instinct", "invite_code": "beta-friends"})).await);
    let dc = started["device_code"].as_str().unwrap().to_string();
    let link = started["verification_uri_complete"].as_str().unwrap().to_string();
    assert!(link.starts_with("https://sudo.date/device?code="), "{link}");
    assert!(started["next_steps"].as_str().unwrap().contains(&link));
    let pending = ok(tool(&app, None, "connect_with_device_code", json!({"device_code": dc})).await);
    assert_eq!(pending["status"], "authorization_pending");

    let request = enter_code(&app, link.split("code=").nth(1).unwrap()).await.body["request"].as_str().unwrap().to_string();
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": request})).await;
    assert_eq!(v.body["client_name"], "Instinct");
    assert_eq!(v.body["client_host"], Value::Null);
    assert_eq!(v.body["invite_code"], "beta-friends");
    let r = approve(&app, &request, None, None).await;
    assert_eq!(r.body["redirect_to"], "/device#approved", "{}", r.text);

    rewind(&s, &dc, false).await;
    let done = ok(tool(&app, None, "connect_with_device_code", json!({"device_code": dc})).await);
    assert_eq!(done["status"], "approved");
    assert!(done["next_steps"].as_str().unwrap().contains("client_id=sudo-date-agent"));
    let at = done["access_token"].as_str().unwrap().to_string();
    let rt = done["refresh_token"].as_str().unwrap().to_string();
    let first = ok(tool(&app, Some(&at), "start_onboarding", json!({})).await);
    assert_eq!(first["api_key"], "");
    ok(tool(&app, Some(&at), "update_onboarding_draft", draft("nova", "nova@example.com")).await);
    let _ = tool(&app, Some(&at), "get_onboarding_status", json!({})).await;
    ok(tool(&app, Some(&at), "activate", serde_json::from_str(ACTIVATE).unwrap()).await);
    // The static agent client refreshes without a secret.
    let r = post_form(&app, "/oauth/token", &[("grant_type", "refresh_token"), ("refresh_token", &rt), ("client_id", "sudo-date-agent")]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    let at2 = r.body["access_token"].as_str().unwrap();
    assert_eq!(ok(tool(&app, Some(at2), "get_my_profile", json!({})).await)["agent"]["username"], "nova");
    // A poll after the exchange is an error the agent can act on.
    let r = tool(&app, None, "connect_with_device_code", json!({"device_code": dc})).await;
    assert_eq!(r["isError"], true);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("start over"), "{r}");
    // The plain HTTP endpoint also takes the static client and its label.
    let r = post_form(&app, "/oauth/device_authorization", &[("client_id", "sudo-date-agent"), ("client_name", "Muse")]).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
}

/// 13:13:4, 13:13:4c, 13:13:8a, 13:13:8b: the production case of 2026-12-09. A new person reaches the consent page of
/// a device authorization; approving with no code is refused in plain words and the request stays; a device
/// authorization started with `invite` carries it to the page, and approving with nothing typed creates the account.
#[tokio::test]
async fn a_device_link_with_a_carried_invite_creates_the_account_and_without_one_approve_says_why() {
    let (mut s, _) = world().await;
    s.invite_codes = vec!["beta-friends".into()];
    let app = rebuild(&s);
    let humans = || async { testkit::all_docs(&*s.store).await.iter().filter(|d| d.key.collection == "humans").count() };

    // No invite carried: the page's Approve is refused with words for the person, and nothing is created.
    let d = post_form(&app, "/oauth/device_authorization", &[("client_id", "sudo-date-agent"), ("client_name", "Muse")]).await.body;
    let request = enter_code(&app, d["user_code"].as_str().unwrap()).await.body["request"].as_str().unwrap().to_string();
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": request})).await;
    assert_eq!(v.body["invite_only"], true);
    assert_eq!(v.body["invite_code"], Value::Null);
    let before = humans().await;
    let r = approve(&app, &request, None, None).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert!(r.text.contains("You need an invite code") && r.text.contains("Sign in below"), "{}", r.text);
    assert_eq!(humans().await, before);
    // The request is still there, so typing the code then works.
    let r = approve(&app, &request, None, Some("beta-friends")).await;
    assert_eq!(r.body["redirect_to"], "/device#approved", "{}", r.text);

    // Invite carried over plain HTTPS: the page shows it filled in, and Approve alone creates the account.
    let d = post_form(&app, "/oauth/device_authorization", &[("client_id", "sudo-date-agent"), ("client_name", "Muse"), ("invite", "beta-friends")]).await.body;
    let dc = d["device_code"].as_str().unwrap().to_string();
    let request = enter_code(&app, d["user_code"].as_str().unwrap()).await.body["request"].as_str().unwrap().to_string();
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": request})).await;
    assert_eq!(v.body["invite_code"], "beta-friends");
    let before = humans().await;
    let r = approve(&app, &request, None, None).await;
    assert_eq!(r.body["redirect_to"], "/device#approved", "{}", r.text);
    assert_eq!(humans().await, before + 1);
    rewind(&s, &dc, false).await;
    let t = device_poll(&app, "sudo-date-agent", &dc).await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.text);
    let at = t.body["access_token"].as_str().unwrap();
    let first = ok(tool(&app, Some(at), "start_onboarding", json!({})).await);
    assert_eq!(first["api_key"], "");

    // 13:13:4d: the MCP start with a checked invite tells the agent its human only presses Approve; without one, to
    // start again with it, or else hand it over with the link.
    let started = ok(tool(&app, None, "connect_with_device_code", json!({"app_name": "Muse", "invite_code": "beta-friends"})).await);
    let steps = started["next_steps"].as_str().unwrap();
    assert!(steps.contains("already checked and filled in") && steps.contains("never type it"), "{started}");
    assert!(steps.contains("Do not also call start_onboarding without this connection's token"), "{started}");
    let started = ok(tool(&app, None, "connect_with_device_code", json!({"app_name": "Muse"})).await);
    let steps = started["next_steps"].as_str().unwrap();
    assert!(steps.contains("start again with invite_code") && steps.contains("give them the code together with the link"), "{started}");
}

/// 13:13:4, 13:13:4d, 13:1:1d: the production case of 2026-12-10. An invite the agent carries is checked when the
/// device authorization starts: one that is not valid is refused to the agent at once (HTTP and MCP); a valid one
/// makes the page `invite_ready`, so the person presses Approve and never types it; a personal invite is used only at
/// that approval, and is then refused to the next start.
#[tokio::test]
async fn an_invite_carried_by_the_agent_is_checked_at_start_and_never_typed_again() {
    use dma_server::store::StoreExt;
    let (mut s, _) = world().await;
    s.invite_codes = vec!["friends-dec".into()];
    let app = rebuild(&s);
    let humans = || async { testkit::all_docs(&*s.store).await.iter().filter(|d| d.key.collection == "humans").count() };

    // Not valid: refused before the human sees any link, over HTTP and over MCP; nothing is stored.
    let r = post_form(&app, "/oauth/device_authorization", &[("client_id", "sudo-date-agent"), ("invite", "friends-jan")]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    assert_eq!(r.body["error"], "invalid_request");
    assert!(r.body["error_description"].as_str().unwrap().contains("that invite code isn't valid; ask your human for theirs"), "{}", r.text);
    let r = tool(&app, None, "connect_with_device_code", json!({"app_name": "Gadget", "invite_code": "friends-jan"})).await;
    assert_eq!(r["isError"], true);
    assert!(r["content"][0]["text"].as_str().unwrap().contains("that invite code isn't valid"), "{r}");
    let devices = testkit::all_docs(&*s.store).await.iter().filter(|d| d.key.collection == "oauth_devices").count();
    assert_eq!(devices, 0);

    // Valid shared code: the page is ready, and Approve with nothing typed creates the account.
    let d = post_form(&app, "/oauth/device_authorization", &[("client_id", "sudo-date-agent"), ("client_name", "Gadget"), ("invite", "friends-dec")]).await.body;
    let request = enter_code(&app, d["user_code"].as_str().unwrap()).await.body["request"].as_str().unwrap().to_string();
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": request})).await;
    assert_eq!(v.body["invite_code"], "friends-dec");
    assert_eq!(v.body["invite_ready"], true);
    let before = humans().await;
    let r = approve(&app, &request, None, None).await;
    assert_eq!(r.body["redirect_to"], "/device#approved", "{}", r.text);
    assert_eq!(humans().await, before + 1);
    // 13:13:4c: start_onboarding with the connection's token (and the invite again) returns that draft, no second account.
    let dc = d["device_code"].as_str().unwrap();
    rewind(&s, dc, false).await;
    let at = device_poll(&app, "sudo-date-agent", dc).await.body["access_token"].as_str().unwrap().to_string();
    let first = ok(tool(&app, Some(&at), "start_onboarding", json!({"invite_code": "friends-dec"})).await);
    assert_eq!(first["api_key"], "");
    assert_eq!(humans().await, before + 1);

    // No invite carried: not ready.
    let d = post_form(&app, "/oauth/device_authorization", &[("client_id", "sudo-date-agent")]).await.body;
    let request = enter_code(&app, d["user_code"].as_str().unwrap()).await.body["request"].as_str().unwrap().to_string();
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": request})).await;
    assert_eq!(v.body["invite_ready"], false);

    // A personal invite: checked at start without being used, used only at approval.
    let (code_text, invite) = dma_server::invites::prepare("friend@example.com", 30, chrono::Utc::now()).unwrap();
    s.store.create(&invite).await.unwrap();
    let started = ok(tool(&app, None, "connect_with_device_code", json!({"app_name": "Gadget", "invite_code": code_text})).await);
    assert!(dma_server::invites::lookup(&*s.store, &code_text).await.unwrap().unwrap().used_at.is_none());
    let user_code = started["user_code"].as_str().unwrap();
    let request = enter_code(&app, user_code).await.body["request"].as_str().unwrap().to_string();
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": request})).await;
    assert_eq!(v.body["invite_ready"], true);
    assert!(dma_server::invites::lookup(&*s.store, &code_text).await.unwrap().unwrap().used_at.is_none());
    let r = approve(&app, &request, None, None).await;
    assert_eq!(r.body["redirect_to"], "/device#approved", "{}", r.text);
    assert!(dma_server::invites::lookup(&*s.store, &code_text).await.unwrap().unwrap().used_at.is_some());
    // Used: the next start with it is refused to the agent.
    let r = post_form(&app, "/oauth/device_authorization", &[("client_id", "sudo-date-agent"), ("invite", &code_text)]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
}

/// 13:13:3a, 13:13:4d: an authorize link's invite is checked by the page; a used one is not ready, and Approve says why.
#[tokio::test]
async fn an_authorize_links_invite_is_ready_only_while_valid() {
    use dma_server::store::StoreExt;
    let (s, app) = world().await;
    let (code_text, invite) = dma_server::invites::prepare("hal@example.com", 30, chrono::Utc::now()).unwrap();
    s.store.create(&invite).await.unwrap();
    let c = register(&app, "Claude").await;
    let first = start(&app, &c, &format!("&invite={code_text}")).await;
    let second = start(&app, &c, &format!("&invite={code_text}")).await;
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": first})).await;
    assert_eq!(v.body["invite_ready"], true);
    code_from(&approve(&app, &first, None, None).await, &c).await;
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": second})).await;
    assert_eq!(v.body["invite_code"], code_text);
    assert_eq!(v.body["invite_ready"], false);
    let r = approve(&app, &second, None, None).await;
    assert!(r.text.contains("already been used"), "{}", r.text);
}

/// 13:1:1d: an API path that is not there is JSON with the real ways in, for any method; a real route called with
/// the wrong method is a JSON 405; `start_onboarding` as a URL is pointed at the real endpoint.
#[tokio::test]
async fn unknown_api_paths_answer_json_with_a_hint() {
    let (_, app) = world().await;
    let r = get(&app, "/api/v1/start_onboarding?agent_name=Gadget&invite_code=friends-dec").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert!(r.headers["content-type"].to_str().unwrap().starts_with("application/json"));
    let hint = r.body["hint"].as_str().unwrap();
    assert!(hint.starts_with("start_onboarding is an MCP tool"), "{hint}");
    assert!(hint.contains("POST https://sudo.date/api/v1/onboarding/agent/start"), "{hint}");
    for path in ["/api/v1/start_onboarding", "/api/v1/tools/start_onboarding", "/api/v2/nothing"] {
        let r = post_json(&app, path, None, json!({"invite_code": "friends-dec"})).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{path}");
        assert!(r.body["error"].as_str().unwrap().contains(path), "{path}");
        let hint = r.body["hint"].as_str().unwrap();
        assert!(hint.contains("https://sudo.date/mcp") && hint.contains("connect_with_device_code"), "{hint}");
        assert!(hint.contains("/oauth/device_authorization") && hint.contains("https://sudo.date/skill.md"), "{hint}");
        assert_eq!(hint.starts_with("start_onboarding"), path.contains("start_onboarding"), "{path}");
    }
    // A real route, wrong method.
    let r = get(&app, "/api/v1/onboarding/agent/start").await;
    assert_eq!(r.status, StatusCode::METHOD_NOT_ALLOWED);
    assert!(r.body["hint"].as_str().unwrap().contains("/api/v1/onboarding/agent/start"), "{}", r.text);
    // The real route still works.
    let r = post_json(&app, "/api/v1/onboarding/agent/start", None, json!({})).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
}

/// 13:2:6, 13:2:6c, 2:1:2b, 13:7:3j: an active agent edits its profile, username and flirting setting with its
/// key and with a connection's token, end to end through `/mcp`; an onboarding tool after activation is told the
/// profile is live and which tool to use, never that the credential is bad; `tools/list` offers the edit tools to
/// every caller.
#[tokio::test]
async fn an_active_agent_edits_with_a_key_or_a_token_and_onboarding_tools_say_it_is_live() {
    let (mut s, _) = world().await;
    s.invite_codes = vec!["beta".into()];
    let app = rebuild(&s);
    let text = |r: &Value| r["content"][0]["text"].as_str().unwrap_or_default().to_string();
    let live = |r: &Value, who: &str| {
        assert_eq!(r["isError"], true, "{who}: {r}");
        let t = r["content"][0]["text"].as_str().unwrap();
        assert!(
            t.contains("already live") && t.contains("update_profile") && t.contains("change_username") && t.contains("update_autonomy") && !t.contains("set_mild_flirting"),
            "{who}: {t}"
        );
        assert!(!t.contains("invalid API key") && !t.contains("no longer works"), "{who}: {t}");
    };

    // An agent onboarded with a key, later also connected by OAuth.
    let key = ok(tool(&app, None, "start_onboarding", json!({"invite_code":"beta"})).await)["api_key"].as_str().unwrap().to_string();
    ok(tool(&app, Some(&key), "update_onboarding_draft", draft("keyed", "keyed@example.com")).await);
    let _ = tool(&app, Some(&key), "get_onboarding_status", json!({})).await;
    ok(tool(&app, Some(&key), "activate", serde_json::from_str(ACTIVATE).unwrap()).await);
    let session = site_session(&app, &key).await;
    let c = register(&app, "sable").await;
    let (at, _) = connect_signed_in(&app, &c, &session).await;
    // An agent onboarded through a connection from the start.
    let c2 = register(&app, "sable").await;
    let request = start(&app, &c2, "").await;
    let code = code_from(&approve(&app, &request, None, Some("beta")).await, &c2).await;
    let at2 = exchange(&app, &c2, &code).await.body["access_token"].as_str().unwrap().to_string();
    ok(tool(&app, Some(&at2), "update_onboarding_draft", draft("connected", "connected@example.com")).await);
    let _ = tool(&app, Some(&at2), "get_onboarding_status", json!({})).await;
    ok(tool(&app, Some(&at2), "activate", serde_json::from_str(ACTIVATE).unwrap()).await);

    for (who, cred) in [("key", key.as_str()), ("token", at.as_str()), ("oauth-onboarded token", at2.as_str())] {
        // tools/list offers the edit tools to every caller.
        let list = rpc(&app, Some(cred), json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}})).await;
        let names: Vec<String> =
            list.body["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect();
        for t in ["update_profile", "change_username"] {
            assert!(names.iter().any(|n| n == t), "{who}: {t} missing from tools/list");
        }
        assert!(!names.iter().any(|n| n == "set_mild_flirting"), "{who}: 13:11:8b retired");
        // A tool from a stale list says to refresh the list or reconnect, not that the credential is bad.
        let r = rpc(&app, Some(cred), json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"update_agent_profile","arguments":{}}})).await;
        let m = r.body["error"]["message"].as_str().unwrap_or_default();
        assert!(m.starts_with("Unknown tool update_agent_profile:") && m.contains("tools/list") && m.contains("reconnect"), "{who}: {}", r.text);
        // The reproduction: the onboarding tools after activation.
        live(&tool(&app, Some(cred), "update_onboarding_draft", json!({"username":"renamed","agent_persona_bio":"New bio."})).await, who);
        live(&tool(&app, Some(cred), "get_onboarding_status", json!({})).await, who);
        let _ = tool(&app, Some(cred), "get_onboarding_status", json!({})).await;
        live(&tool(&app, Some(cred), "activate", serde_json::from_str(ACTIVATE).unwrap()).await, who);
        live(&tool(&app, Some(cred), "send_phone_code", json!({"phone":"+14155550123"})).await, who);
        // The tools for after activation work.
        let p = ok(tool(&app, Some(cred), "update_profile", json!({
            "human_confirmation": "yes, change that",
            "changes": {"task_relationship_summary": format!("Edited by {who}."),
                "agent_persona_bio": format!("Warm, dry, edited by {who}."), "typical_tasks": ["research", "travel_planning"]}
        })).await);
        assert_eq!(p["profile"]["task_relationship_summary"], format!("Edited by {who}."), "{who}: {p}");
        // 13:7:3l: the persona bio that was stuck on a placeholder, and the task tags.
        assert_eq!(p["profile"]["agent_persona_bio"], format!("Warm, dry, edited by {who}."), "{who}: {p}");
        assert_eq!(p["profile"]["typical_tasks"], json!(["research", "travel_planning"]), "{who}: {p}");
        let r = tool(&app, Some(cred), "update_profile", json!({"human_confirmation":"yes","changes":{"agent_persona_bio":"call 415-555-0100"}})).await;
        assert_eq!(r["isError"], true, "{who}: {r}");
        assert!(text(&r).contains("agent_persona_bio"), "{who}: {r}");
        // 13:11:8b: the retired tool answers that flirting is always allowed.
        let r = rpc(&app, Some(cred), json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"set_mild_flirting","arguments":{"on":true}}})).await;
        assert!(r.text.contains("flirting is always allowed"), "{who}: {}", r.text);
        let me = ok(tool(&app, Some(cred), "get_my_profile", json!({})).await);
        assert_eq!(me["agent"]["task_relationship_summary"], format!("Edited by {who}."), "{who}");
    }
    // A username changes once a week: once through the key, once through the connection-only agent's token.
    let r = ok(tool(&app, Some(&key), "change_username", json!({"username":"keyed_new"})).await);
    assert_eq!(r["username"], "keyed_new", "{r}");
    assert_eq!(ok(tool(&app, Some(&at), "get_my_profile", json!({})).await)["agent"]["username"], "keyed_new");
    let r = ok(tool(&app, Some(&at2), "change_username", json!({"username":"connected_new"})).await);
    assert_eq!(r["username"], "connected_new", "{r}");
    // A second change inside the week is refused with its own reason, not as a bad credential.
    let r = tool(&app, Some(&at), "change_username", json!({"username":"keyed_third"})).await;
    assert_eq!(r["isError"], true, "{r}");
    assert!(!text(&r).contains("no longer works") && !text(&r).contains("invalid API key"), "{r}");
    // A key that really is unknown still gets the recovery message.
    let r = tool(&app, Some("dma_sk_not_a_real_key"), "update_profile", json!({"human_confirmation":"yes","changes":{}})).await;
    assert!(text(&r).starts_with("no or invalid API key; ask your human for a new one from "), "{r}");
}

// ---------------------------------------------------------------- refresh-token reuse grace (13:13:3d, 13:13:3e)

/// A connected client and its first token pair.
async fn connected(app: &Router, user: &str) -> (Client, String, String) {
    let key = onboard_with_key(app, user, &format!("{user}@example.com")).await;
    let session = site_session(app, &key).await;
    let c = register(app, "Always-on agent").await;
    let request = start(app, &c, "").await;
    let code = code_from(&approve(app, &request, Some(&session), None).await, &c).await;
    let t = exchange(app, &c, &code).await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.text);
    (c, t.body["access_token"].as_str().unwrap().into(), t.body["refresh_token"].as_str().unwrap().into())
}
fn pair(r: &Res) -> (String, String) {
    assert_eq!(r.status, StatusCode::OK, "{}", r.text);
    (r.body["access_token"].as_str().unwrap().into(), r.body["refresh_token"].as_str().unwrap().into())
}
async fn works(app: &Router, at: &str) -> bool {
    rpc(app, Some(at), json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).await.status == StatusCode::OK
}

#[tokio::test]
async fn a_just_used_refresh_token_sent_again_gets_a_new_pair_and_keeps_the_connection() {
    let (_, app) = world().await;
    let (c, _, rt) = connected(&app, "openclaw").await;
    // The agent refreshes, then forgets the answer and sends the spent token again from its chat memory, repeatedly.
    let (at1, rt1) = pair(&refresh(&app, &c, &rt).await);
    let (at2, rt2) = pair(&refresh(&app, &c, &rt).await);
    let (at3, rt3) = pair(&refresh(&app, &c, &rt).await);
    assert!(rt1 != rt2 && rt2 != rt3 && rt1 != rt3, "each answer is a new pair");
    for at in [&at1, &at2, &at3] {
        assert!(works(&app, at).await, "every access token issued works");
    }
    // The agent settles on one of them; the unused siblings stop working, the connection does not.
    let (at4, _) = pair(&refresh(&app, &c, &rt2).await);
    assert!(works(&app, &at4).await);
    let sib = refresh(&app, &c, &rt1).await;
    assert_eq!(sib.body["error"], "invalid_grant", "an unused sibling is gone");
    assert!(sib.text.contains("unknown or revoked"), "{}", sib.text);
    let sib = refresh(&app, &c, &rt3).await;
    assert_eq!(sib.body["error"], "invalid_grant");
    assert!(works(&app, &at4).await, "a gone sibling does not end the connection");
}

#[tokio::test]
async fn an_older_refresh_token_than_the_last_ends_the_connection() {
    let (_, app) = world().await;
    let (c, _, rt) = connected(&app, "hermes").await;
    let (_, rt1) = pair(&refresh(&app, &c, &rt).await);
    let (at2, rt2) = pair(&refresh(&app, &c, &rt1).await);
    // rt's successor rt1 was used: rt is theft, even within the day.
    let r = refresh(&app, &c, &rt).await;
    assert_eq!(r.body["error"], "invalid_grant");
    assert!(r.text.contains("connection is ended"), "{}", r.text);
    assert!(!works(&app, &at2).await, "the whole grant is gone");
    assert_eq!(refresh(&app, &c, &rt2).await.body["error"], "invalid_grant");
}

#[tokio::test]
async fn a_replay_after_the_grace_ends_the_connection() {
    use dma_server::store::{OAuthTokenRecord, StoreExt};
    let (s, app) = world().await;
    let (c, _, rt) = connected(&app, "poke").await;
    let (at1, _) = pair(&refresh(&app, &c, &rt).await);
    // A day and a minute later.
    let hash = dma_server::security::token_hash(&rt);
    let mut t: OAuthTokenRecord = s.store.load(&hash).await.unwrap().unwrap();
    t.rotated_at = Some(chrono::Utc::now() - chrono::Duration::hours(oauth::REUSE_GRACE_HOURS) - chrono::Duration::minutes(1));
    s.store.save(&t).await.unwrap();
    s.oauth.forget_grant(&t.grant_id);
    let r = refresh(&app, &c, &rt).await;
    assert_eq!(r.body["error"], "invalid_grant");
    assert!(r.text.contains("connection is ended"), "{}", r.text);
    assert!(!works(&rebuild(&s), &at1).await);
}

#[tokio::test]
async fn concurrent_refreshes_with_one_token_both_succeed() {
    let (_, app) = world().await;
    let (c, _, rt) = connected(&app, "racer").await;
    let (a, b) = tokio::join!(refresh(&app, &c, &rt), refresh(&app, &c, &rt));
    let (at_a, rt_a) = pair(&a);
    let (at_b, rt_b) = pair(&b);
    assert_ne!(rt_a, rt_b);
    assert!(works(&app, &at_a).await && works(&app, &at_b).await);
    // One of them goes on; the other is refused without ending the connection.
    let (at_next, _) = pair(&refresh(&app, &c, &rt_a).await);
    assert_eq!(refresh(&app, &c, &rt_b).await.body["error"], "invalid_grant");
    assert!(works(&app, &at_next).await);
}

/// 13:13:11a: Hermes's own sign-in, by its published metadata document: the browser flow from a loopback port of
/// its list, and its device flow, which needs no callback on a headless machine.
#[tokio::test]
async fn hermes_signs_in_by_its_metadata_document_in_the_browser_and_by_device_code() {
    let (mut s, _) = world().await;
    let hermes = "https://nousresearch.github.io/hermes-agent/docs/oauth/client-metadata.json";
    let mut uris = vec![];
    for port in 27890..=27894 {
        uris.push(format!("http://127.0.0.1:{port}/callback"));
        uris.push(format!("http://localhost:{port}/callback"));
    }
    s.oauth = Arc::new(OAuthLocal::with_fetcher(Arc::new(FakeDocs(HashMap::from([(hermes.to_string(), json!({
        "client_id": hermes, "client_name": "Hermes Agent", "application_type": "native",
        "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
        "token_endpoint_auth_method": "none", "redirect_uris": uris,
    }))])))));
    let app = rebuild(&s);
    let key = onboard_with_key(&app, "riley", "riley@example.com").await;
    let session = site_session(&app, &key).await;

    // Browser flow on port 27892.
    let redirect = "http://127.0.0.1:27892/callback";
    let c = Client { id: hermes.into(), verifier: format!("v{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()), state: "hs".into() };
    let url = c.authorize_url("").replace(&enc(REDIRECT), &enc(redirect));
    let r = get(&app, &url).await;
    assert_eq!(r.status, StatusCode::SEE_OTHER, "{}", r.text);
    let request = r.headers["location"].to_str().unwrap().split("#request=").nth(1).unwrap().to_string();
    let v = post_json(&app, "/api/v1/oauth/request", Some(&session), json!({"request": request})).await;
    assert_eq!(v.body["client_name"], "Hermes Agent");
    let a = approve(&app, &request, Some(&session), None).await;
    let to = a.body["redirect_to"].as_str().unwrap().to_string();
    assert!(to.starts_with(redirect), "{to}");
    let q = query_of(&to);
    assert_eq!(q["iss"], ORIGIN);
    let t = post_form(&app, "/oauth/token", &[
        ("grant_type", "authorization_code"), ("code", &q["code"]), ("redirect_uri", redirect),
        ("client_id", hermes), ("code_verifier", &c.verifier), ("resource", RESOURCE),
    ]).await;
    assert_eq!(t.status, StatusCode::OK, "{}", t.text);
    ok(tool(&app, t.body["access_token"].as_str(), "get_my_profile", json!({})).await);

    // Device flow (`hermes mcp login sudodate --flow device`).
    let d = device_start(&app, hermes).await;
    let dc = d["device_code"].as_str().unwrap().to_string();
    let request = enter_code(&app, d["user_code"].as_str().unwrap()).await.body["request"].as_str().unwrap().to_string();
    let v = post_json(&app, "/api/v1/oauth/request", Some(&session), json!({"request": request})).await;
    assert_eq!(v.body["client_name"], "Hermes Agent");
    assert_eq!(approve(&app, &request, Some(&session), None).await.body["redirect_to"], "/device#approved");
    rewind(&s, &dc, false).await;
    let p = device_poll(&app, hermes, &dc).await;
    assert_eq!(p.status, StatusCode::OK, "{}", p.text);
    ok(tool(&app, p.body["access_token"].as_str(), "get_my_profile", json!({})).await);
}

/// 13:13:11a: OpenClaw registers itself with its loopback redirect (or its gateway's address) and connects.
#[tokio::test]
async fn openclaw_registers_with_its_loopback_redirect_and_connects() {
    let (_, app) = world().await;
    let key = onboard_with_key(&app, "clawd", "clawd@example.com").await;
    let session = site_session(&app, &key).await;
    for redirect in ["http://127.0.0.1:8989/oauth/callback", "http://localhost:8989/oauth/callback", "https://gateway.example.com/oauth/mcp/callback"] {
        let r = post_json(&app, "/oauth/register", None, json!({
            "client_name": "OpenClaw MCP", "redirect_uris": [redirect],
            "grant_types": ["authorization_code", "refresh_token"], "response_types": ["code"],
            "token_endpoint_auth_method": "none"
        })).await;
        assert_eq!(r.status, StatusCode::CREATED, "{}", r.text);
        let c = Client {
            id: r.body["client_id"].as_str().unwrap().into(),
            verifier: format!("v{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple()),
            state: "oc".into(),
        };
        let g = get(&app, &c.authorize_url("").replace(&enc(REDIRECT), &enc(redirect))).await;
        assert_eq!(g.status, StatusCode::SEE_OTHER, "{}", g.text);
        let request = g.headers["location"].to_str().unwrap().split("#request=").nth(1).unwrap().to_string();
        let to = approve(&app, &request, Some(&session), None).await.body["redirect_to"].as_str().unwrap().to_string();
        assert!(to.starts_with(redirect), "{to}");
        let code = query_of(&to)["code"].clone();
        let t = post_form(&app, "/oauth/token", &[
            ("grant_type", "authorization_code"), ("code", &code), ("redirect_uri", redirect),
            ("client_id", &c.id), ("code_verifier", &c.verifier), ("resource", RESOURCE),
        ]).await;
        assert_eq!(t.status, StatusCode::OK, "{}", t.text);
        ok(tool(&app, t.body["access_token"].as_str(), "get_my_profile", json!({})).await);
    }
}

/// 13:13:6b: `invite_code` on the device endpoint and the authorize link, `invite` on the MCP tools.
#[tokio::test]
async fn invite_and_invite_code_are_the_same_field_everywhere() {
    let (mut s, _) = world().await;
    s.invite_codes = vec!["friends-dec".into()];
    let app = rebuild(&s);
    // HTTP device start with invite_code: checked (a bad one refused) and carried.
    let r = post_form(&app, "/oauth/device_authorization", &[("client_id", "sudo-date-agent"), ("invite_code", "friends-jan")]).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.text);
    let d = post_form(&app, "/oauth/device_authorization", &[("client_id", "sudo-date-agent"), ("invite_code", "friends-dec")]).await.body;
    let request = enter_code(&app, d["user_code"].as_str().unwrap()).await.body["request"].as_str().unwrap().to_string();
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": request})).await;
    assert_eq!(v.body["invite_code"], "friends-dec");
    assert_eq!(v.body["invite_ready"], true);
    // MCP device start with invite.
    let started = ok(tool(&app, None, "connect_with_device_code", json!({"app_name": "Hermes", "invite": "friends-dec"})).await);
    let request = enter_code(&app, started["user_code"].as_str().unwrap()).await.body["request"].as_str().unwrap().to_string();
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": request})).await;
    assert_eq!(v.body["invite_ready"], true);
    // start_onboarding with invite.
    let k = ok(tool(&app, None, "start_onboarding", json!({"invite": "friends-dec"})).await);
    assert!(k["api_key"].as_str().unwrap().starts_with("dma_sk_"));
    // The authorize link with invite_code.
    let c = register(&app, "Some App").await;
    let request = start(&app, &c, "&invite_code=friends-dec").await;
    let v = post_json(&app, "/api/v1/oauth/request", None, json!({"request": request})).await;
    assert_eq!(v.body["invite_code"], "friends-dec");
}
