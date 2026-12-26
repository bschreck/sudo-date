// Implements 13:7:3n, 13:7:3h, 13:7:6b, 13:7:8d, 13:11:7a, 13:5:5a — exact sign-in addresses: plus-addresses and
// Gmail's dotted spellings of one mailbox are distinct accounts that each sign in by code to their own human, while
// bans and free-voiced claims still collapse them; the guarded transition from the normalised lookups written before
// 2026-12-10 never crosses accounts; and the backfill writes once, then nothing.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use dma_domain::HumanId;
use dma_server::intros::RecordingMailer;
use dma_server::store::{LoginEmailRecord, SessionRecord, StoreExt};
use dma_server::{AppState, build_router, login_link, security, testkit};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn call(app: &Router, path: &str, addr: &str, body: Value, bearer: Option<&str>) -> (StatusCode, Value) {
    let mut req = Request::post(path)
        .header("content-type", "application/json")
        .header("x-forwarded-for", format!("203.0.113.9, {addr}"));
    if let Some(k) = bearer {
        req = req.header("authorization", format!("Bearer {k}"));
    }
    let res = app.clone().oneshot(req.body(Body::from(body.to_string())).unwrap()).await.unwrap();
    let status = res.status();
    let bytes = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}
async fn mcp(app: &Router, key: &str, tool: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let (_, v) = call(app, "/mcp", "198.51.100.200", body, Some(key)).await;
    assert_eq!(v["result"]["isError"], false, "{tool}: {v}");
    v["result"]["structuredContent"].clone()
}
async fn onboard(app: &Router, user: &str, email: &str) -> String {
    let key = mcp(app, "none", "start_onboarding", json!({})).await["api_key"].as_str().unwrap().to_string();
    mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":"Xy","agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":{"display_first_name":"Xy","age":31,"gender_identity":"woman","seeking_genders":["man"],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Xy","age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":email,"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    }))
    .await;
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await;
    key
}
async fn world() -> (AppState, Router, Arc<RecordingMailer>) {
    let mut s = testkit::fresh_state().await;
    let mailer = Arc::new(RecordingMailer::default());
    s.mailer = Some(mailer.clone());
    s.public_origin = "https://sudo.date".into();
    let app = build_router(s.clone());
    (s, app, mailer)
}
fn sent(m: &RecordingMailer) -> Vec<(String, String, String, String)> {
    m.0.lock().unwrap().clone()
}
/// The email goes out after the answer; wait until `n` have been sent, or a little while when expecting none.
async fn settle(m: &RecordingMailer, n: usize) {
    for _ in 0..100 {
        if sent(m).len() >= n {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
}
/// The 6-digit code in a sign-in email (13:7:6a).
fn email_code(text: &str) -> String {
    let code = text.split("Your sign-in code is ").nth(1).expect("a code in the email")[..6].to_string();
    assert!(code.chars().all(|c| c.is_ascii_digit()), "{code}");
    code
}

/// The four spellings of one Gmail mailbox, each a separate account (13:7:3n).
const ADDRESSES: [(&str, &str); 4] =
    [("xyplain", "xy@gmail.com"), ("xyplusa", "xy+a@gmail.com"), ("xyplusb", "xy+b@gmail.com"), ("xdoty", "x.y@gmail.com")];

/// Onboards the four, returning each human with their agent key.
async fn four(s: &AppState, app: &Router) -> Vec<(HumanId, String)> {
    let mut out = vec![];
    for (user, email) in ADDRESSES {
        let key = onboard(app, user, email).await;
        let found: LoginEmailRecord =
            s.store.load(&login_link::email_hash(s, email).unwrap()).await.unwrap().expect("written at activation");
        out.push((found.human_id, key));
    }
    let mut ids: Vec<_> = out.iter().map(|(h, _)| h.to_string()).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), 4, "four humans");
    out
}

/// Asks for a sign-in email for `email` and returns the code, when one was sent; mail only ever goes to the address
/// typed.
async fn ask(app: &Router, mailer: &RecordingMailer, email: &str, from: &str) -> Option<String> {
    let before = sent(mailer).len();
    let (st, _) = call(app, "/api/v1/site/login-link", from, json!({"email":email}), None).await;
    assert_eq!(st, StatusCode::OK);
    settle(mailer, before + 1).await;
    let mails = sent(mailer);
    let new = &mails[before..];
    assert!(new.iter().all(|m| m.0 == email), "mail only ever goes to the address typed: {new:?}");
    new.iter().find(|m| m.2.contains("Your sign-in code is ")).map(|m| email_code(&m.2))
}

/// Signs in with the code and returns the human the session belongs to.
async fn sign_in(s: &AppState, app: &Router, email: &str, code: &str, from: &str) -> HumanId {
    let (st, r) = call(app, "/api/v1/site/login-code", from, json!({"email":email,"code":code}), None).await;
    assert_eq!(st, StatusCode::OK, "{email}: {r}");
    let token = r["session_token"].as_str().unwrap();
    let session: SessionRecord = s.store.load(&security::token_hash(token)).await.unwrap().unwrap();
    session.human_id
}

#[tokio::test]
async fn plus_addresses_and_gmail_dots_each_sign_in_to_their_own_account_by_code() {
    let (s, app, mailer) = world().await;
    let humans = four(&s, &app).await;
    for (i, ((h, _), (_, email))) in humans.iter().zip(ADDRESSES).enumerate() {
        let code = ask(&app, &mailer, email, &format!("198.51.100.{}", 10 + i)).await.expect("a code for its own account");
        assert_eq!(sign_in(&s, &app, email, &code, &format!("198.51.100.{}", 20 + i)).await, *h, "{email}");
    }
    // A code sent to one spelling never signs in another.
    let code = ask(&app, &mailer, "xy+a@gmail.com", "198.51.100.30").await.unwrap();
    let (st, _) = call(&app, "/api/v1/site/login-code", "198.51.100.31", json!({"email":"xy@gmail.com","code":code}), None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    // An unregistered spelling of the same mailbox has no account.
    assert_eq!(ask(&app, &mailer, "xy+c@gmail.com", "198.51.100.32").await, None);
    // 13:7:12c: it gets the sign-up email, whose code leads into creating an account, not into another.
    assert!(sent(&mailer).last().unwrap().1.starts_with("Your sudo.date code: "));
}

#[tokio::test]
async fn one_mailbox_gets_at_most_ten_emails_an_hour_across_its_spellings() {
    let (_, app, mailer) = world().await;
    for i in 0..login_link::PER_MAILBOX {
        let (st, _) =
            call(&app, "/api/v1/site/login-link", &format!("192.0.2.{i}"), json!({"email":format!("zz+{i}@gmail.com")}), None).await;
        assert_eq!(st, StatusCode::OK);
    }
    let (st, _) = call(&app, "/api/v1/site/login-link", "192.0.2.200", json!({"email":"z.z@gmail.com"}), None).await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS, "the mailbox's budget is shared");
    settle(&mailer, login_link::PER_MAILBOX as usize).await;
}

#[tokio::test]
async fn a_ban_still_catches_every_spelling_of_the_mailbox() {
    let (s, app, mailer) = world().await;
    let humans = four(&s, &app).await;
    let agent = dma_server::db::agent_of_human(&s, humans[1].0).await.unwrap().unwrap().profile.agent_id;
    assert!(dma_server::strikes::record_strike(&s, agent, &[], true).await.unwrap(), "a critical strike suspends");
    for v in ["xy+a@gmail.com", "xy@gmail.com", "x.y@gmail.com", "XY+other@googlemail.com"] {
        assert!(dma_server::strikes::is_banned(&*s.store, &s.ban_key, v).await.unwrap(), "{v}");
    }
    let mailed = sent(&mailer).len();
    for (i, (_, email)) in ADDRESSES.iter().enumerate() {
        let (st, _) = call(&app, "/api/v1/site/login-link", &format!("198.51.100.{}", 40 + i), json!({"email":email}), None).await;
        assert_eq!(st, StatusCode::OK);
    }
    settle(&mailer, mailed + 1).await;
    assert_eq!(sent(&mailer).len(), mailed, "no spelling of a banned mailbox gets a link");
}

#[tokio::test]
async fn free_voiced_claims_still_collapse_the_spellings() {
    let (s, app, _) = world().await;
    let humans = four(&s, &app).await;
    let email_claim =
        |c: Vec<dma_server::free_first::Claim>| c.into_iter().find(|c| c.kind == "email").expect("an email claim").hash;
    let first = email_claim(dma_server::free_first::claims(&s, humans[0].0).await.unwrap());
    for (h, _) in &humans[1..] {
        assert_eq!(email_claim(dma_server::free_first::claims(&s, *h).await.unwrap()), first, "one claim per mailbox");
    }
}

/// Puts the store back as it was before 2026-12-10: no exact entries, and one normalised entry for the mailbox that
/// names the human activated third (`xy+b`).
async fn as_before(s: &AppState, humans: &[(HumanId, String)]) {
    for (_, email) in ADDRESSES {
        s.store.remove::<LoginEmailRecord>(&login_link::email_hash(s, email).unwrap()).await.unwrap();
    }
    let legacy = login_link::legacy_hash_with(&s.ban_key, "xy@gmail.com").unwrap();
    for (_, email) in ADDRESSES {
        assert_eq!(login_link::legacy_hash_with(&s.ban_key, email).unwrap(), legacy, "one legacy key for the mailbox");
        assert_ne!(login_link::email_hash(s, email).unwrap(), legacy, "never an exact key");
    }
    s.store.save(&LoginEmailRecord { email_hash: legacy, human_id: humans[2].0 }).await.unwrap();
}

#[tokio::test]
async fn the_legacy_lookup_never_signs_a_different_address_into_its_human() {
    let (s, app, mailer) = world().await;
    let humans = four(&s, &app).await;
    as_before(&s, &humans).await;
    // The legacy entry names xy+b's human: the other three spellings, the plain address among them, get no link.
    for (i, email) in ["xy@gmail.com", "xy+a@gmail.com", "x.y@gmail.com"].into_iter().enumerate() {
        assert_eq!(ask(&app, &mailer, email, &format!("198.51.100.{}", 50 + i)).await, None, "{email}");
        assert!(s.store.load::<LoginEmailRecord>(&login_link::email_hash(&s, email).unwrap()).await.unwrap().is_none());
    }
    // Nor does a Google login with one of them.
    let google = |e: &str| dma_server::sso::Identity {
        provider: "google",
        subject: format!("sub-{e}"),
        email: Some(e.to_string()),
        email_verified: true,
    };
    assert_eq!(dma_server::sso::account_for(&s, &google("xy@gmail.com")).await.unwrap(), None);
    // The address on that human's card signs in, and its exact entry is written on the way.
    let code = ask(&app, &mailer, "xy+b@gmail.com", "198.51.100.60").await.expect("the card's own address");
    assert_eq!(sign_in(&s, &app, "xy+b@gmail.com", &code, "198.51.100.61").await, humans[2].0);
    let exact: LoginEmailRecord = s
        .store
        .load(&login_link::email_hash(&s, "xy+b@gmail.com").unwrap())
        .await
        .unwrap()
        .expect("written by the transition");
    assert_eq!(exact.human_id, humans[2].0);
}

#[tokio::test]
async fn the_backfill_writes_each_exact_entry_once_and_then_nothing() {
    let (s, app, mailer) = world().await;
    let humans = four(&s, &app).await;
    as_before(&s, &humans).await;

    let dry = login_link::backfill(&s, true).await.unwrap();
    assert_eq!((dry.cards, dry.written, dry.present), (4, 4, 0));
    for (_, email) in ADDRESSES {
        let r = s.store.load::<LoginEmailRecord>(&login_link::email_hash(&s, email).unwrap()).await.unwrap();
        assert!(r.is_none(), "a dry run writes nothing");
    }
    let done = login_link::backfill(&s, false).await.unwrap();
    assert_eq!((done.cards, done.written, done.present, done.without_address), (4, 4, 0, 0));
    for ((h, _), (_, email)) in humans.iter().zip(ADDRESSES) {
        let r: LoginEmailRecord = s.store.load(&login_link::email_hash(&s, email).unwrap()).await.unwrap().unwrap();
        assert_eq!(r.human_id, *h, "{email} names its own human");
    }
    let again = login_link::backfill(&s, false).await.unwrap();
    assert_eq!((again.written, again.present), (0, 4), "idempotent");
    assert_eq!(login_link::backfill(&s, true).await.unwrap().written, 0);

    // And afterwards each spelling signs in to its own account.
    for (i, ((h, _), (_, email))) in humans.iter().zip(ADDRESSES).enumerate() {
        let code = ask(&app, &mailer, email, &format!("198.51.100.{}", 70 + i)).await.expect("a code");
        assert_eq!(sign_in(&s, &app, email, &code, &format!("198.51.100.{}", 80 + i)).await, *h, "{email}");
    }
}

#[tokio::test]
async fn the_backfill_keeps_the_human_the_legacy_entry_names_when_two_cards_share_an_address() {
    let (s, app, _) = world().await;
    onboard(&app, "first", "same@example.com").await;
    let hash = login_link::email_hash(&s, "same@example.com").unwrap();
    let first: LoginEmailRecord = s.store.load(&hash).await.unwrap().unwrap();
    onboard(&app, "second", "same@example.com").await;
    let second: LoginEmailRecord = s.store.load(&hash).await.unwrap().unwrap();
    assert_ne!(first.human_id, second.human_id, "a second account under the same address takes it over");
    // Before 2026-12-10 the legacy key was the only entry, and it named the second.
    s.store.remove::<LoginEmailRecord>(&hash).await.unwrap();
    let legacy = login_link::legacy_hash_with(&s.ban_key, "same@example.com").unwrap();
    s.store.save(&LoginEmailRecord { email_hash: legacy, human_id: second.human_id }).await.unwrap();
    let done = login_link::backfill(&s, false).await.unwrap();
    assert_eq!((done.written, done.present), (1, 1));
    assert_eq!(s.store.load::<LoginEmailRecord>(&hash).await.unwrap().unwrap().human_id, second.human_id);
}
