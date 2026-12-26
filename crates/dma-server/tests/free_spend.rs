// Implements 13:6:11e, 13:6:3g — the daily free-spend cap (an alert at 80%, freebies paused at the cap while paid
// usage still works, a fresh day and the operator's reset resuming them) and, while sign-up is open, the verified
// human that a free character upload and a free captioned date video need.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_server::comp::CompList;
use dma_server::free_spend::{self, Kind};
use dma_server::purchases::Prices;
use dma_server::store::{
    AgentRecord, DateRecord, PurchaseRecord, Query, StoreExt, records::FreeSpendRecord,
};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

async fn mcp(app: &Router, key: &str, tool: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let res = app
        .clone()
        .oneshot(
            Request::post("/mcp")
                .header("content-type", "application/json")
                .header("authorization", format!("Bearer {key}"))
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let v: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    v["result"].clone()
}
fn ok(r: Value) -> Value {
    assert_eq!(r["isError"], false, "{r}");
    r["structuredContent"].clone()
}
const SECRET: &str = "whsec_fixture_only";

/// An active agent whose human's contact card gives `card_email`.
async fn onboard(
    app: &Router,
    user: &str,
    gender: &str,
    seeking: &str,
    card_email: &str,
) -> String {
    onboard_with(app, user, gender, seeking, card_email, None).await
}
/// The same, with a phone on the card beside the address (not verified: it is a sign-in number only once
/// `login_phones` names the human).
async fn onboard_with(
    app: &Router,
    user: &str,
    gender: &str,
    seeking: &str,
    card_email: &str,
    phone: Option<&str>,
) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":user,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":{"display_first_name":"Sam","age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":"Sam","age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":card_email,"phone":phone,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    ok(mcp(
        app,
        &key,
        "activate",
        json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true}),
    )
    .await);
    key
}
async fn agent(s: &AppState, username: &str) -> AgentRecord {
    let a: Vec<AgentRecord> = s
        .store
        .find(Query::of::<AgentRecord>().eq("username", username))
        .await
        .unwrap();
    a.into_iter().next().unwrap()
}
/// `from` asks `to` for a date, `to` accepts, each with their human's answer to "voiced?"; the live date's id.
async fn date(app: &Router, from: (&str, &str), to: (&str, &str), voiced: bool) -> String {
    let req = ok(mcp(
        app,
        from.1,
        "request_date",
        // 13:5:7b: a yes asked up front would buy the voices at once; these tests buy them themselves.
        json!({"target_username":to.0}),
    )
    .await);
    let _ = voiced;
    let acc = ok(mcp(
        app,
        to.1,
        "respond_date_request",
        json!({"date_request_id":req["id"],"action":"accept"}),
    )
    .await);
    let _ = from.0;
    acc["date_id"].as_str().unwrap().to_string()
}
/// 13:7:6e: the human behind `username` signs in by emailed code, which records their proven address as the
/// account email.
async fn verify_email(s: &AppState, username: &str) {
    let human = agent(s, username).await.human;
    let card = s
        .store
        .load::<dma_server::store::ContactCardRecord>(&human.to_string())
        .await
        .unwrap()
        .unwrap();
    let card: dma_proto::HumanContactCard = s.cipher.decrypt(human.0, &card.encrypted).unwrap();
    let hash = dma_server::login_link::hash_with(&s.ban_key, &card.email).unwrap();
    assert!(
        dma_server::login_link::record_account_email(s, human, &hash)
            .await
            .unwrap(),
        "recorded"
    );
}
async fn stripe_paid(app: &Router, purchase: &Value) -> u16 {
    // 13:5:8c: taken from credit with nothing owed: there is no checkout to pay.
    if dma_server::testkit::nothing_to_pay(purchase) {
        return 200;
    }
    use hmac::{Hmac, Mac};
    let session = dma_server::testkit::checkout_of(purchase)
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap();
    let paid = dma_server::testkit::paid_by(purchase);
    let body = json!({"id":format!("evt_{session}"),"type":"checkout.session.completed","data":{"object":{"id":session,"mode":"payment",
        "payment_status":"paid","amount_total":paid.0,"currency":"usd","metadata":paid.1}}})
    .to_string();
    let ts = chrono::Utc::now().timestamp();
    let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(format!("{ts}.{body}").as_bytes());
    let sig = format!("t={ts},v1={}", hex::encode(mac.finalize().into_bytes()));
    app.clone()
        .oneshot(
            Request::post("/api/v1/webhooks/stripe")
                .header("stripe-signature", sig)
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
        .as_u16()
}
async fn state() -> AppState {
    let mut s = dma_server::testkit::fresh_state().await;
    s.mailer = Some(Arc::new(dma_server::intros::RecordingMailer::default()));
    s.alert_email = Some("operator@example.com".into());
    s.stripe_secret = Some(SECRET.into());
    s.prices = Prices::default();
    s.comp_emails = CompList::parse("operator@example.com");
    s
}
/// 13:5:8c: charged at the normal price, taken from the human's credit and in effect at once; what it leaves owed is
/// settled at once by paying the top-up it hands back (13:5:8d), so the next paid buy is not refused (13:5:8j).
async fn assert_charged(app: &Router, p: &Value) {
    assert_eq!(
        (p["status"].as_str(), p["amount_cents"].as_i64(), p["paid_from_wallet"].as_bool()),
        (Some("paid"), Some(299), Some(true)),
        "{p}"
    );
    assert!(p.get("free_first").is_none(), "{p}");
    if p["top_up"].is_object() {
        assert_eq!(stripe_paid(app, p).await, 200);
    }
}


fn err_text(r: &Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r["content"][0]["text"].as_str().unwrap_or_default().to_string()
}
async fn today(s: &AppState) -> FreeSpendRecord {
    s.store.load(&free_spend::day(chrono::Utc::now())).await.unwrap().expect("today's ledger")
}
async fn alerted(s: &AppState, kind: &str) -> bool {
    // the alert is sent after the charge, in the background for some kinds
    for _ in 0..50 {
        if s.store.load::<dma_server::store::records::AlertRecord>(kind).await.unwrap().is_some_and(|r| r.last_sent_at.is_some()) {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    false
}
async fn purchases_of(s: &AppState, username: &str) -> Vec<PurchaseRecord> {
    s.store
        .find(Query::of::<PurchaseRecord>().eq("agent_id", agent(s, username).await.agent_id().to_string()))
        .await
        .unwrap()
}

#[tokio::test]
async fn the_cap_alerts_at_80_then_pauses_free_voiced_dates_but_never_paid_ones() {
    let mut s = state().await;
    // 90 cents: one free voiced date (75) is past 80%, a second takes the day past the cap.
    s.free_spend_cap_cents = 90;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    let cleo = onboard(&app, "cleo", "man", "woman", "cleo@example.com").await;
    verify_email(&s, "ada").await;

    let d1 = date(&app, ("ada", &ada), ("bram", &bram), true).await;
    assert_eq!(ok(mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":d1})).await)["free_first"], true);
    let r = today(&s).await;
    assert_eq!((r.cents, r.counts.get("voiced_date").copied(), r.alerted_80, r.alerted_100), (75, Some(1), true, false));
    assert!(alerted(&s, free_spend::ALERT_80).await, "the 80% alert");
    assert!(!alerted(&s, free_spend::ALERT_CAP).await);
    assert!(!free_spend::paused(&s).await.unwrap());

    let d2 = date(&app, ("ada", &ada), ("cleo", &cleo), true).await;
    assert_eq!(ok(mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":d2})).await)["free_first"], true);
    let r = today(&s).await;
    assert_eq!((r.cents, r.alerted_100), (150, true));
    assert!(alerted(&s, free_spend::ALERT_CAP).await, "the cap alert");
    assert!(free_spend::paused(&s).await.unwrap());

    // Paused: a free buy buys nothing and says so plainly; paying still works.
    let mut t: DateRecord = s.store.load(&d2).await.unwrap().unwrap();
    t.narrated = false;
    t.free_first_voiced = false;
    s.store.save(&t).await.unwrap();
    let before = purchases_of(&s, "ada").await.len();
    let r = ok(mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":d2})).await);
    let note = r["note"].as_str().unwrap();
    assert!(
        r["free_paused_today"] == true
            && r.get("purchase_id").is_none()
            && note.starts_with(free_spend::PAUSED_VOICED)
            && note.contains("Nothing was bought or charged"),
        "{r}"
    );
    assert_eq!(purchases_of(&s, "ada").await.len(), before, "nothing recorded");
    assert_charged(&app, &ok(mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":d2,"pay":true})).await)).await;
    assert_eq!(today(&s).await.cents, 150, "a paid one is not counted");

    // The operator's reset resumes freebies the same day.
    free_spend::reset(&*s.store).await.unwrap();
    assert!(!free_spend::paused(&s).await.unwrap());
    let shown = free_spend::show(&*s.store, s.free_spend_cap_cents, None).await.unwrap();
    assert!(shown.contains("spent 0.00 USD of 0.90 USD (0%)") && shown.contains("freebies open"), "{shown}");
}

#[tokio::test]
async fn a_new_utc_day_starts_empty() {
    let s = state().await;
    let now = chrono::Utc::now();
    let yesterday = now - chrono::Duration::days(1);
    s.store
        .save(&FreeSpendRecord {
            day: free_spend::day(yesterday),
            cents: 10_000,
            counts: Default::default(),
            alerted_80: true,
            alerted_100: true,
            updated_at: Some(yesterday),
        })
        .await
        .unwrap();
    assert!(free_spend::paused_at(&s, yesterday).await.unwrap());
    assert!(!free_spend::paused_at(&s, now).await.unwrap(), "today is a new day");
    let shown = free_spend::show(&*s.store, s.free_spend_cap_cents, Some(yesterday.date_naive())).await.unwrap();
    assert!(shown.contains("spent 100.00 USD of 25.00 USD (400%)") && shown.contains("freebies paused"), "{shown}");
}

#[tokio::test]
async fn each_alert_is_sent_once_a_day_and_texts_are_counted() {
    let mut s = state().await;
    s.free_spend_cap_cents = 10;
    for _ in 0..5 {
        free_spend::charge(&s, Kind::Text).await;
    }
    let r = today(&s).await;
    assert_eq!((r.cents, r.counts.get("text").copied(), r.alerted_100), (30, Some(5), true));
    assert!(alerted(&s, free_spend::ALERT_CAP).await);
    let a: dma_server::store::records::AlertRecord = s.store.load(free_spend::ALERT_CAP).await.unwrap().unwrap();
    assert_eq!(a.suppressed, 0, "crossing the cap once asks once");
}

/// Answers every image check as allowed.
struct Allow;
#[async_trait::async_trait]
impl dma_server::characters::ImageSafety for Allow {
    async fn check(&self, _: &[u8], _: &str, _: dma_server::characters::ImagePurpose) -> Result<dma_server::characters::SafetyVerdict, String> {
        Ok(dma_server::characters::SafetyVerdict { allowed: true, reason: String::new() })
    }
}
fn png() -> String {
    use base64::Engine;
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png.resize(2048, 1);
    base64::engine::general_purpose::STANDARD.encode(&png)
}

#[tokio::test]
async fn while_sign_up_is_open_an_unverified_human_cannot_trigger_a_kit_build() {
    let mut s = state().await;
    s.open_signup = true;
    s.image_safety = Some(Arc::new(Allow));
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    let op = onboard(&app, "opal", "man", "woman", "opal@example.com").await;
    // 13:5:4b: the operator comps this human (unverified: the comp list matches only a proven account email).
    let opal = agent(&s, "opal").await.human;
    let mut h: dma_server::store::HumanRecord = s.store.load(&opal.to_string()).await.unwrap().unwrap();
    h.comped = true;
    s.store.save(&h).await.unwrap();
    let upload = |key: String| {
        let app = app.clone();
        async move { mcp(&app, &key, "upload_character_design", json!({"image_base64": png(), "description": "A fox"})).await }
    };

    // Unverified: refused before any check, nothing made or counted.
    let t = err_text(&upload(ada.clone()).await);
    assert!(t.starts_with("Verify your human's email or phone before uploading") && t.contains("/account") && t.contains("order_character_design"), "{t}");
    let jobs: Vec<dma_server::store::CharacterJobRecord> = s.store.find(Query::of::<dma_server::store::CharacterJobRecord>()).await.unwrap();
    assert!(jobs.is_empty(), "no job");
    assert!(s.store.load::<FreeSpendRecord>(&free_spend::day(chrono::Utc::now())).await.unwrap().is_none(), "nothing counted");

    // Verified: accepted and counted at 1 USD.
    verify_email(&s, "ada").await;
    let r = ok(upload(ada.clone()).await);
    assert_eq!(r["status"], "queued", "{r}");
    let d = today(&s).await;
    assert_eq!((d.cents, d.counts.get("character_upload").copied()), (100, Some(1)));

    // A comped human needs no verification and is never counted.
    assert_eq!(ok(upload(op.clone()).await)["status"], "queued");
    assert_eq!(today(&s).await.cents, 100);

    // At the cap: a free upload is paused with 429's words; the comped one is not.
    let mut d = today(&s).await;
    d.cents = s.free_spend_cap_cents;
    s.store.save(&d).await.unwrap();
    let t = err_text(&upload(ada.clone()).await);
    assert!(t.starts_with(free_spend::PAUSED_UPLOAD) && t.contains("$9.99"), "{t}");
    assert_eq!(ok(upload(op.clone()).await)["status"], "queued");
}

#[tokio::test]
async fn with_sign_up_closed_uploads_need_no_verification() {
    let mut s = state().await;
    s.image_safety = Some(Arc::new(Allow));
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    let r = ok(mcp(&app, &ada, "upload_character_design", json!({"image_base64": png(), "description": "A fox"})).await);
    assert_eq!(r["status"], "queued", "{r}");
    assert_eq!(today(&s).await.counts.get("character_upload").copied(), Some(1), "still counted");
}

/// `from` and `to` say two lines each, the last two saying goodbye; the date's id.
async fn full_date(app: &Router, from: (&str, &str), to: (&str, &str)) -> String {
    let id = date(app, from, to, false).await;
    for (k, say, end) in [(from.1, "Hi there!", false), (to.1, "Hello!", false), (from.1, "Bye now!", true), (to.1, "Bye then!", true)] {
        ok(mcp(app, k, "submit_date_line", json!({"date_id":id,"say":say,"tone":"warm","action":"sip","thought":"","compatibility_0_to_100":70,"wants_to_end":end})).await);
    }
    id
}
async fn video(app: &Router, key: &str, date: &str) -> Value {
    // the film start rules run in the background after each line
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    ok(mcp(app, key, "get_date_video", json!({"date_id": date})).await)
}

#[tokio::test]
async fn while_sign_up_is_open_a_free_captioned_video_needs_a_verified_side_and_pauses_at_the_cap() {
    let mut s = state().await;
    s.open_signup = true;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;

    // Neither verified: the date happens, its video is over the free allowance with the reason, nothing counted.
    let d1 = full_date(&app, ("ada", &ada), ("bram", &bram)).await;
    let v = video(&app, &ada, &d1).await;
    assert_eq!(v["status"], "over_free_limit", "{v}");
    assert!(v.to_string().contains("verified email or phone"), "{v}");
    assert!(s.store.load::<FreeSpendRecord>(&free_spend::day(chrono::Utc::now())).await.unwrap().is_none());

    // One side verified: drawn free and counted.
    verify_email(&s, "bram").await;
    let d2 = full_date(&app, ("ada", &ada), ("bram", &bram)).await;
    let v = video(&app, &ada, &d2).await;
    assert_ne!(v["status"], "over_free_limit", "{v}");
    assert_eq!(today(&s).await.counts.get("captioned_video").copied(), Some(1));

    // At the cap: paused, with the plain reason.
    let mut d = today(&s).await;
    d.cents = s.free_spend_cap_cents;
    s.store.save(&d).await.unwrap();
    let d3 = full_date(&app, ("ada", &ada), ("bram", &bram)).await;
    let v = video(&app, &ada, &d3).await;
    assert_eq!(v["status"], "over_free_limit", "{v}");
    assert!(v.to_string().contains("paused for today"), "{v}");
}
