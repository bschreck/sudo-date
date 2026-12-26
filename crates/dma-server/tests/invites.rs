// Implements 13:6:3a, 13:6:3c, 13:6:3d, 13:7:1d, 13:7:1e — personal invites: single use under concurrency, expiry,
// shared codes beside them, the invite-only flag, the invite email and waitlist removal, and the CLI's dry run.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use chrono::{Duration, Utc};
use dma_server::intros::{Mailer, RecordingMailer};
use dma_server::invites;
use dma_server::store::{Entity, InviteRecord, StoreExt, WaitlistRecord};
use dma_server::{AppState, build_router, testkit};
use serde_json::{Value, json};
use tower::ServiceExt;

async fn mcp(app: &Router, key: Option<&str>, tool: &str, args: Value) -> Value {
    let mut req = Request::post("/mcp").header("content-type", "application/json");
    if let Some(k) = key {
        req = req.header("authorization", format!("Bearer {k}"));
    }
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let res = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let v: Value = serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    v["result"].clone()
}
fn ok(r: &Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    r["structuredContent"].clone()
}
fn err(r: &Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r["content"][0]["text"].as_str().unwrap().to_string()
}
async fn post(app: &Router, path: &str, body: Value) -> String {
    let req = Request::post(path)
        .header("content-type", "application/json")
        .header("x-forwarded-for", format!("198.51.100.{}", rand::random::<u8>()))
        .body(Body::from(body.to_string()))
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    String::from_utf8_lossy(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).into_owned()
}
async fn get(app: &Router, path: &str) -> Value {
    let res = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
    serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap()
}
/// A saved personal invite for `email` lasting `days` (negative: already lapsed), and its code.
async fn invite(s: &AppState, email: &str, days: i64) -> (String, InviteRecord) {
    let created = Utc::now() - Duration::days(if days > 0 { 0 } else { 31 });
    let (code, mut rec) = invites::prepare(email, 30, created).unwrap();
    rec.expires = Utc::now() + Duration::days(days);
    s.store.create(&rec).await.unwrap();
    (code, rec)
}
async fn shared_state(codes: &[&str]) -> AppState {
    let mut s = testkit::fresh_state().await;
    s.invite_codes = codes.iter().map(|c| c.to_string()).collect();
    s.public_origin = "https://sudo.date".into();
    s
}

#[tokio::test]
async fn a_personal_code_lets_exactly_one_agent_in_even_when_they_race() {
    let s = shared_state(&["alpha"]).await;
    let (code, rec) = invite(&s, "ada@example.com", 30).await;
    let app = build_router(s.clone());
    let tries = (0..6).map(|_| {
        let (app, code) = (app.clone(), code.clone());
        tokio::spawn(async move { mcp(&app, None, "start_onboarding", json!({"invite_code": code})).await })
    });
    let results: Vec<Value> = futures::future::join_all(tries).await.into_iter().map(|r| r.unwrap()).collect();
    let winners: Vec<&Value> = results.iter().filter(|r| r["isError"] == false).collect();
    assert_eq!(winners.len(), 1, "{results:?}");
    for r in results.iter().filter(|r| r["isError"] == true) {
        assert!(err(r).contains("already been used"), "{r}");
    }
    let session = winners[0]["structuredContent"]["session_id"].as_str().unwrap().to_string();
    let used: InviteRecord = s.store.load(&rec.id()).await.unwrap().unwrap();
    assert!(used.used_at.is_some());
    assert_eq!(used.used_by_session.unwrap().to_string(), session);
    let doc = s.store.get(&InviteRecord::key_of(&rec.id())).await.unwrap().unwrap();
    assert_eq!(doc.humans, vec![used.used_by_human.unwrap().to_string()], "a used invite belongs to its human");
    assert_eq!(doc.expires_at, None, "a used invite is erased with its account, not by TTL");

    // Used once, it stays used, and the landing page is told why.
    assert!(err(&mcp(&app, None, "start_onboarding", json!({"invite_code": code})).await).contains("already been used"));
    assert_eq!(post(&app, "/api/v1/public/invite/check", json!({"code": code})).await, r#"{"valid":false,"reason":"used"}"#);
}

#[tokio::test]
async fn an_expired_code_is_refused_with_its_date() {
    let s = shared_state(&["alpha"]).await;
    let (code, rec) = invite(&s, "bea@example.com", -1).await;
    let doc = s.store.get(&InviteRecord::key_of(&rec.id())).await.unwrap().unwrap();
    assert_eq!(doc.expires_at, Some(rec.expires + Duration::days(30)), "an unused invite lapses by TTL a month later");
    let app = build_router(s.clone());
    let e = err(&mcp(&app, None, "start_onboarding", json!({"invite_code": code})).await);
    assert!(e.contains("expired on") && e.contains(&rec.expires.format("%Y").to_string()), "{e}");
    assert_eq!(post(&app, "/api/v1/public/invite/check", json!({"code": code})).await, r#"{"valid":false,"reason":"expired"}"#);
    let after: InviteRecord = s.store.load(&rec.id()).await.unwrap().unwrap();
    assert!(after.used_at.is_none(), "a refused code is not marked used");
}

#[tokio::test]
async fn shared_codes_still_work_beside_personal_ones() {
    let s = shared_state(&["alpha", "beta-2"]).await;
    let (code, _) = invite(&s, "cy@example.com", 30).await;
    let app = build_router(s.clone());
    for _ in 0..2 {
        ok(&mcp(&app, None, "start_onboarding", json!({"invite_code": "alpha"})).await);
    }
    ok(&mcp(&app, None, "start_onboarding", json!({"invite_code": " beta-2 "})).await);
    assert!(err(&mcp(&app, None, "start_onboarding", json!({})).await).contains("invite_code"));
    assert!(err(&mcp(&app, None, "start_onboarding", json!({"invite_code": "ALPHA"})).await).contains("invite_code"));
    // A personal-looking code nobody made is refused like any unknown code.
    let stranger = invites::new_code();
    assert!(err(&mcp(&app, None, "start_onboarding", json!({"invite_code": stranger})).await).contains("invite_code"));
    assert_eq!(post(&app, "/api/v1/public/invite/check", json!({"code": stranger})).await, r#"{"valid":false}"#);
    assert_eq!(post(&app, "/api/v1/public/invite/check", json!({"code": "alpha"})).await, r#"{"valid":true}"#);
    assert_eq!(post(&app, "/api/v1/public/invite/check", json!({"code": code})).await, r#"{"valid":true}"#);
    assert_eq!(get(&app, "/api/v1/public/site").await["invite_only"], true);
}

#[tokio::test]
async fn the_site_stays_invite_only_while_a_personal_invite_is_open() {
    // No shared code and no invite: open, as in development.
    let s = shared_state(&[]).await;
    assert_eq!(get(&build_router(s.clone()), "/api/v1/public/site").await["invite_only"], false);

    // Only a lapsed invite: still open.
    let s = shared_state(&[]).await;
    invite(&s, "old@example.com", -1).await;
    assert_eq!(get(&build_router(s.clone()), "/api/v1/public/site").await["invite_only"], false);

    // An open personal invite and no shared code: invite-only, and that code gets in.
    let s = shared_state(&[]).await;
    let (code, _) = invite(&s, "dee@example.com", 30).await;
    let app = build_router(s.clone());
    assert_eq!(get(&app, "/api/v1/public/site").await["invite_only"], true);
    assert!(err(&mcp(&app, None, "start_onboarding", json!({})).await).contains("invite_code"));
    ok(&mcp(&app, None, "start_onboarding", json!({"invite_code": code})).await);

    // After the launch decision, open invites no longer gate sign-up.
    let mut s = shared_state(&[]).await;
    s.open_signup = true;
    invite(&s, "eve@example.com", 30).await;
    let app = build_router(s);
    assert_eq!(get(&app, "/api/v1/public/site").await["invite_only"], false);
    ok(&mcp(&app, None, "start_onboarding", json!({})).await);

    // 13:6:3a: open sign-up wins over shared codes configured beside it; a code is still accepted, and one that is not
    // valid is dropped rather than refused.
    let mut s = shared_state(&["alpha"]).await;
    s.open_signup = true;
    let app = build_router(s);
    assert_eq!(get(&app, "/api/v1/public/site").await["invite_only"], false);
    ok(&mcp(&app, None, "start_onboarding", json!({})).await);
    ok(&mcp(&app, None, "start_onboarding", json!({"invite_code": "alpha"})).await);
    ok(&mcp(&app, None, "start_onboarding", json!({"invite_code": "not-a-code"})).await);
}

#[tokio::test]
async fn activation_records_which_agent_used_the_invite() {
    let s = shared_state(&["alpha"]).await;
    let (code, rec) = invite(&s, "fay@example.com", 30).await;
    let app = build_router(s.clone());
    let start = ok(&mcp(&app, None, "start_onboarding", json!({"invite_code": code})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    ok(&mcp(&app, Some(&key), "update_onboarding_draft", json!({
        "username":"fay","agent_display_name":"Fay","agent_persona_bio":"Calm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps Fay's reading list.",
        "match_profile":{
            "display_first_name":"Fay","age":33,"gender_identity":"woman","seeking_genders":["man"],
            "min_age":28,"max_age":40,"location_city":"Oakland","location_lat":37.8,"location_lng":-122.27,
            "max_distance_km":40,"relationship_goals":"long term","values_summary":"kindness",
            "hobbies_and_lifestyle":"climbing","humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Fay","age":33,"city_region":"Oakland","relationship_goals":"long term","public_interests":["climbing"],"blurb_text":"Climbs on weekends."}
        },
        "contact_card":{"full_name":"Fay Example","email":"fay@example.com","phone":null,"instagram_or_socials":null,"intro_note":"Hi!"}
    })).await);
    let _ = mcp(&app, Some(&key), "get_onboarding_status", json!({})).await;
    let done = ok(&mcp(&app, Some(&key), "activate", json!({"human_confirmation":"Yes, that's me","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    let used: InviteRecord = s.store.load(&rec.id()).await.unwrap().unwrap();
    assert_eq!(used.used_by_agent.unwrap().to_string(), done["agent_id"].as_str().unwrap());
    let line = invites::describe(&*s.store, &used, Utc::now()).await.unwrap();
    assert!(line.contains("fay@example.com") && line.contains("by @fay"), "{line}");
}

#[tokio::test]
async fn sending_an_invite_emails_the_link_and_takes_the_address_off_the_waitlist() {
    let s = shared_state(&["alpha"]).await;
    s.store
        .create(&WaitlistRecord { email: "gus@example.com".into(), token_hash: "x".into(), created_at: Utc::now() })
        .await
        .unwrap();
    let mailer = RecordingMailer::default();
    let sent = invites::send(&*s.store, &mailer, &s.ban_key, "https://sudo.date", " Gus@Example.com ", 14).await.unwrap();
    assert!(sent.left_waitlist);
    assert_eq!(sent.email, "gus@example.com");
    assert!(dma_server::waitlist::all(&*s.store).await.unwrap().is_empty());

    let mail = mailer.0.lock().unwrap().clone();
    assert_eq!(mail.len(), 1);
    let (to, subject, text, html) = &mail[0];
    assert_eq!((to.as_str(), subject.as_str()), ("gus@example.com", "Your sudo.date invite"));
    let link = text.lines().find(|l| l.starts_with("https://sudo.date/?invite=")).expect("invite link");
    let code = link.trim_start_matches("https://sudo.date/?invite=");
    assert!(invites::looks_personal(code));
    assert!(text.contains("never share it") && text.contains("$ sudo.date \u{2665}"));
    assert!(html.contains("https://sudo.date/assets/mark-180.png") && html.contains(link));
    let saved = invites::all(&*s.store).await.unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].id(), dma_server::security::token_hash(code), "only the code's hash is kept");
    assert!(!dma_server::testkit::dump(&s).await.contains(code), "the code itself is never stored");
    assert!((saved[0].expires - Utc::now() - Duration::days(14)).num_minutes().abs() < 2);

    // Someone not on the waitlist can be invited too, and the code works for sign-up.
    let again = invites::send(&*s.store, &mailer, &s.ban_key, "https://sudo.date", "hal@example.com", 30).await.unwrap();
    assert!(!again.left_waitlist);
    let app = build_router(s.clone());
    ok(&mcp(&app, None, "start_onboarding", json!({"invite_code": code})).await);
}

struct DownMailer;
#[async_trait::async_trait]
impl Mailer for DownMailer {
    async fn send(&self, _: &str, _: &str, _: &str, _: &str) -> dma_server::Result<()> {
        Err(dma_server::ApiError::unavailable("email delivery rejected"))
    }
}

#[tokio::test]
async fn an_invite_that_cannot_be_emailed_is_not_kept() {
    let s = shared_state(&["alpha"]).await;
    s.store
        .create(&WaitlistRecord { email: "ivy@example.com".into(), token_hash: "x".into(), created_at: Utc::now() })
        .await
        .unwrap();
    assert!(invites::send(&*s.store, &DownMailer, &s.ban_key, "https://sudo.date", "ivy@example.com", 30).await.is_err());
    assert!(invites::all(&*s.store).await.unwrap().is_empty());
    assert_eq!(dma_server::waitlist::all(&*s.store).await.unwrap().len(), 1, "still on the waitlist");
}

#[test]
fn the_cli_dry_run_prints_the_email_and_needs_nothing() {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_dma-server"))
        .args(["invite", "send", "Jo@Example.com", "--days", "7", "--dry-run"])
        .env_remove("DMA_FIRESTORE_PROJECT")
        .env_remove("FIRESTORE_EMULATOR_HOST")
        .env_remove("RESEND_API_KEY")
        .env_remove("DMA_EMAIL_FROM")
        .env("DMA_PUBLIC_ORIGIN", "https://sudo.date")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.starts_with("DRY RUN: nothing saved, nothing sent."), "{text}");
    for want in [
        "From: sudo.date <dates@sudo.date>\n",
        "To: jo@example.com\n",
        "Subject: Your sudo.date invite\n",
        "Invite link: https://sudo.date/?invite=inv-",
        "(7 days)",
        "headed by https://sudo.date/assets/mark-180.png",
        "--- plain-text part ---\nHi,\n",
        "Open my invite:\nhttps://sudo.date/?invite=inv-",
        "We used your address only to send this invite, and we never share it.",
    ] {
        assert!(text.contains(want), "missing {want:?} in:\n{text}");
    }

    let bad = std::process::Command::new(env!("CARGO_BIN_EXE_dma-server"))
        .args(["invite", "send", "jo@example.com", "--days", "0", "--dry-run"])
        .output()
        .unwrap();
    assert!(!bad.status.success());
    let none = std::process::Command::new(env!("CARGO_BIN_EXE_dma-server"))
        .args(["invite", "list"])
        .env_remove("DMA_FIRESTORE_PROJECT")
        .env_remove("FIRESTORE_EMULATOR_HOST")
        .output()
        .unwrap();
    assert!(!none.status.success(), "listing needs the store");
}
