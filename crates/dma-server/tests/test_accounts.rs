// Implements 13:6:3e, 13:7:9, 13:7:9a, 13:7:9b, 13:7:9c, 13:13:10a, 13:13:10b, 13:13:10c, 13:13:10d — test accounts for
// the sign-up harness: the reusable test invite marks humans and their agents; test agents meet only test agents and
// stay out of public counts, and are comped; mail and texts to test addresses and numbers are kept, never sent, and
// readable only through the operator route; purge erases only test accounts; the fake Google stands in for the real
// one only with the test hooks.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_server::intros::RecordingMailer;
use dma_server::store::{StoreExt, TestAccountRecord};
use dma_server::{AppState, build_router, test_accounts, testkit};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

const ORIGIN: &str = "https://sudo.date";
const TEST_INVITE: &str = "test-0123456789abcdef0123456789abcdef";
const OPS: &str = "ops-token-0123456789abcdef0123456789abcdef";

async fn mcp(app: &Router, key: Option<&str>, tool: &str, args: Value) -> Value {
    let mut req = Request::post("/mcp").header("content-type", "application/json");
    if let Some(k) = key {
        req = req.header("authorization", format!("Bearer {k}"));
    }
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let res = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let v: Value = serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    v["result"].clone()
}
fn ok(r: Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    r["structuredContent"].clone()
}
fn err(r: &Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r["content"][0]["text"].as_str().unwrap().to_string()
}
/// A REST call from a client address of its own, with sudo.date's `Origin`.
async fn rest(app: &Router, method: &str, path: &str, headers: &[(&str, &str)], body: Option<Value>) -> (StatusCode, Value, axum::http::HeaderMap) {
    let mut r = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .header("origin", ORIGIN)
        .header("x-forwarded-for", format!("198.51.100.{}", rand::random::<u8>()));
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    let res = app.clone().oneshot(r.body(Body::from(body.map(|b| b.to_string()).unwrap_or_default())).unwrap()).await.unwrap();
    let (st, hs) = (res.status(), res.headers().clone());
    let b = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null), hs)
}

async fn state() -> AppState {
    let mut s = testkit::fresh_state().await;
    s.public_origin = ORIGIN.into();
    s.invite_codes = vec!["friends".into()];
    s.test_invite = Some(TEST_INVITE.into());
    s.ops_token = Some(OPS.into());
    test_accounts::install_sinks(&mut s);
    s
}

const AUTO: &str = r#"{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""}"#;
/// An agent onboarded with `invite`, its human at `email`; answers its key.
async fn onboard(app: &Router, invite: &str, user: &str, gender: &str, seeking: &str, email: &str) -> String {
    let start = ok(mcp(app, None, "start_onboarding", json!({"invite_code": invite})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    let policy: Value = serde_json::from_str(AUTO).unwrap();
    ok(mcp(app, Some(&key), "update_onboarding_draft", json!({
        "username":user,"agent_display_name":user,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":policy,
        "match_profile":{"display_first_name":user,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":user,"age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":email,"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, Some(&key), "get_onboarding_status", json!({})).await;
    ok(mcp(app, Some(&key), "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    key
}
async fn me(app: &Router, key: &str) -> Value {
    ok(mcp(app, Some(key), "get_my_profile", json!({})).await)
}
async fn discovered(app: &Router, key: &str) -> Vec<String> {
    let p = ok(mcp(app, Some(key), "discover_matches", json!({})).await);
    p["matches"].as_array().unwrap().iter().map(|m| m["profile"]["username"].as_str().unwrap().to_string()).collect()
}
async fn outbox(app: &Router, to: &str) -> Vec<Value> {
    // Sign-in emails are sent after the answer.
    for _ in 0..50 {
        let (st, v, _) = rest(app, "GET", &format!("/api/v1/ops/test-outbox?to={to}"), &[("authorization", &format!("Bearer {OPS}"))], None).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        let m = v["messages"].as_array().unwrap().clone();
        if !m.is_empty() {
            return m;
        }
        tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    }
    vec![]
}

#[tokio::test]
async fn the_test_invite_works_again_and_again_and_marks_each_human_and_agent() {
    let s = state().await;
    let app = build_router(s.clone());
    let a = onboard(&app, TEST_INVITE, "tess", "woman", "man", "tess@sudodate.test").await;
    let b = onboard(&app, TEST_INVITE, "theo", "man", "woman", "theo@sudodate.test").await;
    let real = onboard(&app, "friends", "ada", "woman", "man", "ada@example.com").await;
    for (key, test) in [(&a, true), (&b, true), (&real, false)] {
        let id = me(&app, key).await["agent"]["agent_id"].as_str().unwrap().to_string();
        let r: dma_server::store::AgentRecord = s.store.load(&id).await.unwrap().unwrap();
        assert_eq!(r.test, test);
        assert_eq!(test_accounts::is_test_human(&*s.store, r.human).await.unwrap(), test);
        // 13:13:10b: a test human is comped.
        assert_eq!(dma_server::comp::is_comped(&s, r.human).await.unwrap(), test);
    }
    // The invite check accepts it, a wrong code is refused as before.
    let (_, v, _) = rest(&app, "POST", "/api/v1/public/invite/check", &[], Some(json!({"code": TEST_INVITE}))).await;
    assert_eq!(v["valid"], true);
    let e = err(&mcp(&app, None, "start_onboarding", json!({"invite_code": "test-nope"})).await);
    assert!(e.contains("invite"), "{e}");
    // Without DMA_TEST_INVITE the same code is nobody's.
    let mut off = s.clone();
    off.test_invite = None;
    let e = err(&mcp(&build_router(off), None, "start_onboarding", json!({"invite_code": TEST_INVITE})).await);
    assert!(e.contains("invite"), "{e}");
}

#[tokio::test]
async fn test_agents_only_meet_test_agents_and_are_never_counted() {
    let s = state().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "friends", "ada", "woman", "man", "ada@example.com").await;
    let bram = onboard(&app, "friends", "bram", "man", "woman", "bram@example.com").await;
    let tess = onboard(&app, TEST_INVITE, "tess", "woman", "man", "tess@sudodate.test").await;
    let theo = onboard(&app, TEST_INVITE, "theo", "man", "woman", "theo@sudodate.test").await;
    assert_eq!(discovered(&app, &ada).await, ["bram"]);
    assert_eq!(discovered(&app, &tess).await, ["theo"]);
    // A profile or request across worlds is answered as for an unknown name.
    let unknown = err(&mcp(&app, Some(&ada), "get_agent_profile", json!({"username": "nobody_here"})).await);
    let cross = err(&mcp(&app, Some(&ada), "get_agent_profile", json!({"username": "theo"})).await);
    assert_eq!(cross.replace("theo", "X"), unknown.replace("nobody_here", "X"));
    let req = |t: &str| json!({"target_username":t,"opening_note":"Coffee?","schedule_proposal":{"kind":"immediate"}});
    let e = err(&mcp(&app, Some(&tess), "request_date", req("bram")).await);
    assert!(e.contains("bram"), "{e}");
    ok(mcp(&app, Some(&theo), "request_date", req("tess")).await);
    let _ = bram;
    // 13:13:10b: two real agents are counted, the test pair is not.
    let (_, stats, _) = rest(&app, "GET", "/api/v1/public/stats", &[], None).await;
    assert_eq!(stats["agents_total"], 2, "{stats}");
}

#[tokio::test]
async fn mail_and_texts_to_test_addresses_are_kept_and_readable_only_by_the_operator() {
    let s = state().await;
    let app = build_router(s.clone());
    onboard(&app, TEST_INVITE, "tess", "woman", "man", "tess@sudodate.test").await;
    let (st, _, _) = rest(&app, "POST", "/api/v1/site/login-link", &[], Some(json!({"email":"Tess@SudoDate.test","website":""}))).await;
    assert_eq!(st, StatusCode::OK);
    let m = outbox(&app, "tess@sudodate.test").await;
    assert_eq!(m.len(), 1, "{m:?}");
    assert!(m[0]["subject"].as_str().unwrap().contains("sign-in code"), "{m:?}");
    // 13:7:12c: an address with no account gets its sign-up code, in the outbox too.
    rest(&app, "POST", "/api/v1/site/login-link", &[], Some(json!({"email":"new@sudodate.test","website":""}))).await;
    let m = outbox(&app, "new@sudodate.test").await;
    assert!(m[0]["subject"].as_str().unwrap().starts_with("Your sudo.date code: "), "{m:?}");
    // A real address still goes to the real mailer, and never to the outbox.
    onboard(&app, "friends", "ada", "woman", "man", "ada@example.com").await;
    rest(&app, "POST", "/api/v1/site/login-link", &[], Some(json!({"email":"ada@example.com","website":""}))).await;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let (st, v, _) = rest(&app, "GET", "/api/v1/ops/test-outbox?to=ada@example.com", &[("authorization", &format!("Bearer {OPS}"))], None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");

    // Texts: a test number's code is kept and works once.
    let phone = "+12125550142";
    let sms = s.sms.clone().unwrap();
    sms.send_code(phone).await.unwrap();
    let m = outbox(&app, "212-555-0142").await;
    let code = m[0]["code"].as_str().unwrap().to_string();
    let wrong = if code == "000000" { "111111" } else { "000000" };
    assert_eq!(sms.check_code(phone, wrong).await.unwrap(), dma_server::twilio::Check::Rejected);
    assert_eq!(sms.check_code(phone, &code).await.unwrap(), dma_server::twilio::Check::Approved);
    assert_eq!(sms.check_code(phone, &code).await.unwrap(), dma_server::twilio::Check::Rejected);
    assert_eq!(sms.line_type(phone).await.unwrap(), dma_server::twilio::LineType::Known("mobile".into()));

    // The route: a wrong token 401, no token configured 404.
    let (st, _, _) = rest(&app, "GET", "/api/v1/ops/test-outbox?to=tess@sudodate.test", &[("authorization", "Bearer nope")], None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    let mut off = s.clone();
    off.ops_token = None;
    let (st, _, _) = rest(&build_router(off), "GET", "/api/v1/ops/test-outbox?to=tess@sudodate.test", &[("authorization", &format!("Bearer {OPS}"))], None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_sink_passes_real_addresses_to_the_real_mailer() {
    let mut s = testkit::fresh_state().await;
    let real = Arc::new(RecordingMailer::default());
    s.mailer = Some(real.clone());
    test_accounts::install_sinks(&mut s);
    let m = s.mailer.clone().unwrap();
    m.send("ada@example.com", "hi", "text", "<p>html</p>").await.unwrap();
    m.send("bot@sudodate.test", "kept", "text", "<p>html</p>").await.unwrap();
    let sent = real.0.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].0, "ada@example.com");
    assert_eq!(test_accounts::outbox(&*s.store, "bot@sudodate.test").await.unwrap().len(), 1);
}

/// 13:6:3e, 13:13:10c, 13:13:10h: a harness run signs up with its run-tagged test invite and purges only what that
/// run made; a hand-made test account (the plain invite, as the 2026-12-11 agent trial used) and another run's stay,
/// with their dates.
#[tokio::test]
async fn a_run_purges_only_its_own_test_accounts() {
    let s = state().await;
    let app = build_router(s.clone());
    let mine = format!("{TEST_INVITE}_run_224009-a1b2c3");
    let other = format!("{TEST_INVITE}_run_224500-ffffff");
    let a = onboard(&app, &mine, "runa", "woman", "man", "runa@sudodate.test").await;
    let b = onboard(&app, &mine, "runb", "man", "woman", "runb@sudodate.test").await;
    let other_run = onboard(&app, &other, "otherrun", "woman", "man", "otherrun@sudodate.test").await;
    let trial = onboard(&app, TEST_INVITE, "trial", "man", "woman", "trial@sudodate.test").await;
    let marks = test_accounts::all(&*s.store).await.unwrap();
    assert_eq!(marks.len(), 4);
    assert_eq!(marks.iter().filter(|m| m.run.as_deref() == Some("224009-a1b2c3")).count(), 2);
    assert_eq!(marks.iter().filter(|m| m.run.is_none()).count(), 1);
    // A suffix that is not a run tag is not the test invite.
    for bad in [format!("{TEST_INVITE}_run_"), format!("{TEST_INVITE}_run_UPPER"), format!("{TEST_INVITE}_other_x")] {
        assert!(!test_accounts::is_test_invite(&s, &bad), "{bad}");
    }
    assert!(test_accounts::is_test_invite(&s, &mine));
    let auth = format!("Bearer {OPS}");
    let (st, v, _) = rest(&app, "POST", "/api/v1/ops/test-accounts/purge", &[("authorization", &auth)], Some(json!({"run": "Bad Tag"}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    let (st, v, _) = rest(&app, "POST", "/api/v1/ops/test-accounts/purge", &[("authorization", &auth)], Some(json!({"run": "224009-a1b2c3"}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["purged"], 2, "{v}");
    for gone in [&a, &b] {
        assert_eq!(mcp(&app, Some(gone), "get_my_profile", json!({})).await["isError"], true);
    }
    me(&app, &other_run).await;
    me(&app, &trial).await;
    let left = test_accounts::all(&*s.store).await.unwrap();
    assert_eq!(left.len(), 2);
    assert!(left.iter().all(|m| m.run.as_deref() != Some("224009-a1b2c3")));
    // The same run again finds nothing; the operator's full sweep still takes the rest.
    let (_, v, _) = rest(&app, "POST", "/api/v1/ops/test-accounts/purge", &[("authorization", &auth)], Some(json!({"run": "224009-a1b2c3"}))).await;
    assert_eq!(v["purged"], 0, "{v}");
    let scope = test_accounts::Scope::default();
    assert_eq!(test_accounts::purge(&s, &scope).await.unwrap().len(), 2);
}

#[tokio::test]
async fn purge_erases_test_accounts_and_nothing_else() {
    let s = state().await;
    let app = build_router(s.clone());
    let tess = onboard(&app, TEST_INVITE, "tess", "woman", "man", "tess@sudodate.test").await;
    let ada = onboard(&app, "friends", "ada", "woman", "man", "ada@example.com").await;
    // A draft that never activated is a test account too.
    ok(mcp(&app, None, "start_onboarding", json!({"invite_code": TEST_INVITE})).await);
    assert_eq!(test_accounts::all(&*s.store).await.unwrap().len(), 2);
    let (st, _, _) = rest(&app, "POST", "/api/v1/ops/test-accounts/purge", &[("authorization", "Bearer wrong")], Some(json!({}))).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // Not yet old enough.
    let (_, v, _) = rest(&app, "POST", "/api/v1/ops/test-accounts/purge", &[("authorization", &format!("Bearer {OPS}"))], Some(json!({"older_than_seconds": 3600, "all": true}))).await;
    assert_eq!(v["purged"], 0, "{v}");
    // 13:13:10c: a purge that names no run must say it means all of them.
    let (st, v, _) = rest(&app, "POST", "/api/v1/ops/test-accounts/purge", &[("authorization", &format!("Bearer {OPS}"))], Some(json!({}))).await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{v}");
    assert_eq!(test_accounts::all(&*s.store).await.unwrap().len(), 2);
    let (st, v, _) = rest(&app, "POST", "/api/v1/ops/test-accounts/purge", &[("authorization", &format!("Bearer {OPS}"))], Some(json!({"all": true}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    assert_eq!(v["purged"], 2, "{v}");
    assert!(test_accounts::all(&*s.store).await.unwrap().is_empty());
    assert!(s.store.find::<TestAccountRecord>(dma_server::store::Query::of::<TestAccountRecord>()).await.unwrap().is_empty());
    let gone = mcp(&app, Some(&tess), "get_my_profile", json!({})).await;
    assert_eq!(gone["isError"], true, "{gone}");
    me(&app, &ada).await;
}

#[tokio::test]
async fn the_fake_google_signs_in_an_existing_test_account_only_with_the_test_hooks() {
    let mut s = state().await;
    let app = build_router(s.clone());
    onboard(&app, TEST_INVITE, "tess", "woman", "man", "tess@sudodate.test").await;
    // Off: the stand-in pages do not exist.
    let (st, _, _) = rest(&app, "GET", "/__test/sso/google/authorize?redirect_uri=x", &[], None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    s.test_hooks = true;
    s.sso = Arc::new(test_accounts::fake_sso(ORIGIN).unwrap());
    let app = build_router(s.clone());
    let (st, v, hs) = rest(&app, "POST", "/api/v1/site/sso/start", &[], Some(json!({"provider":"google"}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let url = reqwest::Url::parse(v["url"].as_str().unwrap()).unwrap();
    assert_eq!(url.path(), "/__test/sso/google/authorize");
    let cookies: Vec<String> = hs.get_all("set-cookie").iter().map(|c| c.to_str().unwrap().split(';').next().unwrap().to_string()).collect();
    let path = format!("{}?{}&email=tess%40sudodate.test&sub=g-tess&verified=1", url.path(), url.query().unwrap());
    let (st, _, hs) = rest(&app, "GET", &path, &[], None).await;
    assert_eq!(st, StatusCode::SEE_OTHER);
    let back = reqwest::Url::parse(hs["location"].to_str().unwrap()).unwrap();
    assert_eq!(back.path(), "/auth/google/callback");
    let cb = format!("{}?{}", back.path(), back.query().unwrap());
    let (st, _, hs) = rest(&app, "GET", &cb, &[("cookie", &cookies.join("; "))], None).await;
    assert_eq!(st, StatusCode::SEE_OTHER);
    let to = hs["location"].to_str().unwrap().to_string();
    assert!(to.starts_with("/account#sso="), "{to}");
    let token = to.split("#sso=").nth(1).unwrap();
    let (st, v, _) = rest(&app, "POST", "/api/v1/site/login", &[], Some(json!({"token": token}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
}

#[tokio::test]
async fn the_lapse_hook_lapses_a_pending_request_only_with_the_test_hooks() {
    let mut s = state().await;
    let app = build_router(s.clone());
    let (st, _, _) = rest(&app, "POST", "/__test/oauth/lapse", &[], Some(json!({"request":"x"}))).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    s.test_hooks = true;
    let app = build_router(s.clone());
    let started = ok(mcp(&app, None, "connect_with_device_code", json!({"app_name":"Harness","invite_code":TEST_INVITE})).await);
    // 13:13:10d: polling every second.
    assert_eq!(started["interval"], 1, "{started}");
    let code = started["user_code"].as_str().unwrap();
    let (st, v, _) = rest(&app, "POST", "/api/v1/oauth/device", &[], Some(json!({"user_code": code}))).await;
    assert_eq!(st, StatusCode::OK, "{v}");
    let request = v["request"].as_str().unwrap().to_string();
    let (st, _, _) = rest(&app, "POST", "/__test/oauth/lapse", &[], Some(json!({"request": request}))).await;
    assert_eq!(st, StatusCode::OK);
    let (st, v, _) = rest(&app, "POST", "/api/v1/oauth/consent", &[], Some(json!({"request": request, "approve": true, "invite_code": TEST_INVITE}))).await;
    assert_ne!(st, StatusCode::OK, "{v}");
}
