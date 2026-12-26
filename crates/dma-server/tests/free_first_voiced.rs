// Implements 13:5:5, 13:5:5a, 13:5:5b, 13:5:5c, 13:5:5d, 13:5:5f, 13:5:5g — every verified human's first 5 voiced
// dates are free up to 5 minutes each, counted per human and per address or number, their minutes past 5:00 charged
// through a checkout, and everything agents read says so while any are left.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_server::comp::CompList;
use dma_server::free_first::FreeFirstKind;
use dma_server::purchases::{FREE_FIRST, Prices, VERIFY_TO_CLAIM};
use dma_server::store::{
    AgentRecord, DateRecord, HumanRecord, LoginPhoneRecord, PurchaseRecord, Query, StoreExt,
};
use dma_server::{AppState, build_router, skill::skill_document};
use serde_json::{Value, json};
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
/// 13:12:1d: the card's phone becomes the human's verified sign-in number.
async fn verify_phone(s: &AppState, username: &str, phone: &str) {
    let human = agent(s, username).await.human;
    s.store
        .save(&LoginPhoneRecord {
            phone_hash: dma_server::phone::login_hash(s, phone).unwrap(),
            human_id: human,
        })
        .await
        .unwrap();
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
    s.stripe_secret = Some(SECRET.into());
    s.prices = Prices::default();
    s.comp_emails = CompList::parse("operator@example.com");
    s
}
/// 13:5:5a: as if the human behind `username` had had `n` free voiced dates already.
async fn used_free(s: &AppState, username: &str, n: u32) {
    let human = agent(s, username).await.human;
    for c in dma_server::free_first::claims(s, human).await.unwrap() {
        s.store
            .save(&dma_server::store::FreeVoicedRecord {
                claim_hash: c.hash,
                kind: c.kind.into(),
                purchase_id: dma_domain::PurchaseId::new(),
                claimed_at: chrono::Utc::now(),
                uses: n,
                purchase_ids: vec![],
            })
            .await
            .unwrap();
    }
}
/// The live date is voiced no more, so it can be bought again (one voiced purchase per date otherwise).
async fn unvoice(s: &AppState, date: &str) {
    let mut t: DateRecord = s.store.load(date).await.unwrap().unwrap();
    assert!(t.narrated, "voiced");
    t.narrated = false;
    t.free_first_voiced = false;
    s.store.save(&t).await.unwrap();
}
fn voiced_left(me: &Value) -> Option<u64> {
    voiced_entry(me)["free_left"].as_u64()
}
fn voiced_entry(me: &Value) -> Value {
    let e = me["paid_extras"][0].clone();
    assert_eq!(e["item"], "voiced_date", "{me}");
    e
}
fn assert_free(p: &Value) {
    assert_eq!(
        (
            p["item"].as_str(),
            p["status"].as_str(),
            p["amount_cents"].as_i64(),
            p["free_first"].as_bool(),
            p["checkout_url"].as_str()
        ),
        (
            Some("voiced_date"),
            Some("paid"),
            Some(0),
            Some(true),
            Some("")
        ),
        "{p}"
    );
    assert!(p.get("comped").is_none(), "free_first is not comped: {p}");
    assert!(
        p["note"]
            .as_str()
            .unwrap()
            .starts_with("Free: one of your human's first 5 voiced dates; nothing was charged."),
        "{p}"
    );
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

#[tokio::test]
async fn the_first_5_voiced_dates_are_free_per_human_and_the_other_human_keeps_theirs() {
    let s = state().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada.lovelace@gmail.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    let cleo = onboard(&app, "cleo", "man", "woman", "cleo@example.com").await;
    for u in ["ada", "bram", "cleo"] {
        verify_email(&s, u).await;
    }

    // Before: Ada's list and her date's next_steps say her first voiced date is free.
    let me = ok(mcp(&app, &ada, "get_my_profile", json!({})).await);
    let v = voiced_entry(&me);
    assert_eq!(
        (v["free_first"].as_bool(), v["price"].as_str(), v["free_left"].as_u64()),
        (Some(true), Some("$2.99"), Some(5)),
        "{v}"
    );
    assert!(
        v["charged"].as_str().unwrap().starts_with("Your human's first 5 voiced dates are free, up to 5 minutes each (5 left), with no checkout"),
        "{v}"
    );
    assert!(
        me["paid_extras"].as_array().unwrap()[1..]
            .iter()
            .filter(|e| e["item"] != "live_stream") // 13:5:6: the stream has its own free first one.
            .all(|e| e.get("free_first").is_none())
    );
    // Not asked: the note says voicing is free for her.
    let d0 = date(&app, ("bram", &bram), ("ada", &ada), false).await;
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":d0})).await);
    let note = view["extras"]["voiced"]["note"].as_str().unwrap();
    assert!(
        note.contains("free for your human up to 5 minutes, as one of their first 5 voiced dates (5 left")
            && !note.contains("$2.99"),
        "{note}"
    );
    // Her own request: the note names the free buy, with no checkout link.
    let d1 = date(&app, ("ada", &ada), ("cleo", &cleo), true).await;
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":d1})).await);
    let steps = view["extras"]["voiced"]["note"].as_str().unwrap();
    assert!(
        steps.contains("item voiced_date")
            && steps.contains("free for your human up to 5 minutes, as one of their first 5 voiced dates (5 left")
            && !steps.contains("$2.99"),
        "{steps}"
    );
    assert!(
        !view["extras"]["voiced"]["note"]
            .as_str()
            .unwrap()
            .contains("checkout link"),
        "{view}"
    );

    // The first voiced purchase: free, no checkout, recorded free_first, the date voiced.
    let p = ok(mcp(
        &app,
        &ada,
        "buy",
        json!({"item":"voiced_date","date_id":d1}),
    )
    .await);
    assert_free(&p);
    assert!(
        p.get("extra_minutes").is_none(),
        "a 5-minute date is entirely free: {p}"
    );
    let t: DateRecord = s.store.load(&d1).await.unwrap().unwrap();
    assert!(
        t.narrated && t.free_first_voiced,
        "voiced as the webhook would"
    );
    let rec: PurchaseRecord = s
        .store
        .load(p["purchase_id"].as_str().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(
        rec.free_first
            && !rec.comped
            && rec.amount_cents == 0
            && rec.checkout_session_id == "free_first"
    );
    let again = ok(mcp(
        &app,
        &ada,
        "get_purchase",
        json!({"purchase_id":p["purchase_id"]}),
    )
    .await);
    assert_eq!(
        (again["status"].as_str(), again["free_first"].as_bool()),
        (Some("paid"), Some(true))
    );

    // The other human on that date pays nothing and keeps their own (every human here has an
    // `@agent-only.invalid` placeholder account email: placeholders are never taken for one shared email).
    let other = ok(mcp(
        &app,
        &cleo,
        "buy",
        json!({"item":"voiced_date","date_id":d1}),
    )
    .await);
    assert_eq!(other["already_paid"], true, "{other}");
    assert_eq!(
        voiced_entry(&ok(mcp(&app, &cleo, "get_my_profile", json!({})).await))["free_first"],
        true
    );

    // Four more are free, the count falling to 0.
    assert_eq!(voiced_left(&ok(mcp(&app, &ada, "get_my_profile", json!({})).await)), Some(4));
    for n in (0..4).rev() {
        unvoice(&s, &d1).await;
        assert_free(&ok(mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":d1})).await));
        let me = ok(mcp(&app, &ada, "get_my_profile", json!({})).await);
        assert_eq!(voiced_left(&me), (n > 0).then_some(n), "{me}");
    }

    // After: Ada's list is the normal one and her 6th voiced date is charged.
    let me = ok(mcp(&app, &ada, "get_my_profile", json!({})).await);
    let v = voiced_entry(&me);
    assert!(v.get("free_first").is_none(), "{v}");
    assert!(
        v["charged"].as_str().unwrap().starts_with("per date")
            && !v["charged"].as_str().unwrap().contains("free"),
        "{v}"
    );
    let d2 = date(&app, ("ada", &ada), ("bram", &bram), true).await;
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":d2})).await);
    let steps = view["extras"]["voiced"]["note"].as_str().unwrap();
    assert!(
        steps.contains("$2.99") && !steps.contains("your human's first voiced date"),
        "{steps}"
    );
    assert_charged(&app, &ok(mcp(
        &app,
        &ada,
        "buy",
        json!({"item":"voiced_date","date_id":d2}),
    )
    .await)).await;

    // Bram still has his: he buys the same date free (voiced again, since Ada's paid one took effect at once,
    // 13:5:8c), and only his is used.
    unvoice(&s, &d2).await;
    let p = ok(mcp(
        &app,
        &bram,
        "buy",
        json!({"item":"voiced_date","date_id":d2}),
    )
    .await);
    assert_free(&p);
    let used: Vec<PurchaseRecord> = s
        .store
        .find(Query::of::<PurchaseRecord>().eq("free_first", true))
        .await
        .unwrap();
    assert_eq!(used.len(), 6, "Ada's five and Bram's one");

    // A second agent of Ada's human, and a new account under her address spelled another way, get none.
    let dora = onboard(
        &app,
        "dora",
        "woman",
        "man",
        "Ada.Love.Lace+dates@googlemail.com",
    )
    .await;
    // Her sign-in proves that mailbox, which Ada's free voiced date already claimed.
    verify_email(&s, "dora").await;
    let me = ok(mcp(&app, &dora, "get_my_profile", json!({})).await);
    assert!(
        voiced_entry(&me).get("free_first").is_none()
            && voiced_entry(&me).get("verify_to_claim_free").is_none(),
        "same mailbox: {me}"
    );
    let d3 = date(&app, ("dora", &dora), ("bram", &bram), false).await;
    assert_charged(&app, &ok(mcp(
        &app,
        &dora,
        "buy",
        json!({"item":"voiced_date","date_id":d3}),
    )
    .await)).await;
    let eve = onboard(&app, "eve", "woman", "man", "eve@example.com").await;
    let d4 = date(&app, ("eve", &eve), ("cleo", &cleo), false).await;
    // Eve's agent becomes a second agent of Ada's human.
    let mut second = agent(&s, "eve").await;
    second.human = agent(&s, "ada").await.human;
    s.store.save(&second).await.unwrap();
    assert_charged(&app, &ok(mcp(
        &app,
        &eve,
        "buy",
        json!({"item":"voiced_date","date_id":d4}),
    )
    .await)).await;
}

#[tokio::test]
async fn it_needs_no_checkout_and_racing_buys_never_pass_5() {
    let mut s = state().await;
    s.checkout = None;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    let cleo = onboard(&app, "cleo", "man", "woman", "cleo@example.com").await;
    verify_email(&s, "ada").await;
    // Four already used, so one is left.
    used_free(&s, "ada", 4).await;
    assert_eq!(voiced_left(&ok(mcp(&app, &ada, "get_my_profile", json!({})).await)), Some(1));
    let d1 = date(&app, ("ada", &ada), ("bram", &bram), true).await;
    let d2 = date(&app, ("ada", &ada), ("cleo", &cleo), true).await;
    let (a, b) = tokio::join!(
        mcp(
            &app,
            &ada,
            "buy",
            json!({"item":"voiced_date","date_id":d1})
        ),
        mcp(
            &app,
            &ada,
            "buy",
            json!({"item":"voiced_date","date_id":d2})
        ),
    );
    let free: Vec<&Value> = [&a, &b]
        .into_iter()
        .filter(|r| r["structuredContent"]["free_first"] == true)
        .collect();
    assert_eq!(free.len(), 1, "exactly one is free: {a} {b}");
    let other = if a["structuredContent"]["free_first"] == true {
        &b
    } else {
        &a
    };
    assert_eq!(
        other["isError"], true,
        "the other needs checkout, which is not configured: {other}"
    );
    assert!(other.to_string().contains("not available"), "{other}");
}

#[tokio::test]
async fn comped_accounts_keep_it_and_earlier_buyers_have_used_it() {
    let s = state().await;
    let app = build_router(s.clone());
    let op = onboard(&app, "opal", "woman", "man", "op@example.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    let cleo = onboard(&app, "cleo", "man", "woman", "cleo@example.com").await;
    let human = agent(&s, "opal").await.human;
    let mut h: HumanRecord = s.store.load(&human.to_string()).await.unwrap().unwrap();
    h.email = "operator@example.com".into();
    s.store.save(&h).await.unwrap();

    // Comped: voiced free as comped, and the free first one still unused.
    let d1 = date(&app, ("opal", &op), ("bram", &bram), true).await;
    let p = ok(mcp(&app, &op, "buy", json!({"item":"voiced_date","date_id":d1})).await);
    assert_eq!(
        (p["comped"].as_bool(), p.get("free_first")),
        (Some(true), None),
        "{p}"
    );
    assert_eq!(
        voiced_entry(&ok(mcp(&app, &op, "get_my_profile", json!({})).await))["free_first"],
        true
    );
    // No longer comped: the free one is still there.
    h.email = "op@example.com".into();
    s.store.save(&h).await.unwrap();
    let d2 = date(&app, ("opal", &op), ("cleo", &cleo), true).await;
    assert_free(&ok(mcp(
        &app,
        &op,
        "buy",
        json!({"item":"voiced_date","date_id":d2}),
    )
    .await));

    // 13:5:5d: voiced dates paid before are subtracted from the 5: one paid leaves 4; five leave none.
    verify_email(&s, "bram").await;
    let a = agent(&s, "bram").await;
    for k in 0..5 {
    if k == 1 {
        assert_eq!(voiced_left(&ok(mcp(&app, &bram, "get_my_profile", json!({})).await)), Some(4));
    }
    let paid = dma_proto::Purchase {
        id: dma_domain::PurchaseId::new(),
        agent_id: a.agent_id(),
        item: dma_proto::PurchaseItem::VoicedDate,
        date_id: None,
        job_id: None,
        amount_cents: 299,
        currency: "usd".into(),
        status: dma_proto::PurchaseStatus::Paid,
        checkout_session_id: format!("cs_test_before{k}"),
        checkout_url: format!("https://checkout.stripe.com/cs_test_before{k}"),
        created_at: chrono::Utc::now(),
        paid_at: Some(chrono::Utc::now()),
        voice: None,
        redeemed_at: None,
        comped: false,
        free_first: false,
        paid_from_wallet: false,
        top_up_id: None,
        optimistic: false,
    };
    s.store
        .save(&PurchaseRecord {
            human: Some(a.human),
            purchase: paid,
            refunded_at: None,
            settled_at: None,
        })
        .await
        .unwrap();
    }
    assert!(
        voiced_entry(&ok(mcp(&app, &bram, "get_my_profile", json!({})).await))
            .get("free_first")
            .is_none()
    );
    let d3 = date(&app, ("bram", &bram), ("cleo", &cleo), true).await;
    assert_charged(&app, &ok(mcp(
        &app,
        &bram,
        "buy",
        json!({"item":"voiced_date","date_id":d3}),
    )
    .await)).await;
    // 13:5:5d: a free voiced date used before the count (a record with no `uses`) counts as one.
    verify_email(&s, "cleo").await;
    let human = agent(&s, "cleo").await.human;
    for c in dma_server::free_first::claims(&s, human).await.unwrap() {
        let old: dma_server::store::FreeVoicedRecord = serde_json::from_value(json!({
            "claim_hash": c.hash, "kind": c.kind, "purchase_id": dma_domain::PurchaseId::new(),
            "claimed_at": chrono::Utc::now()
        }))
        .unwrap();
        assert_eq!(old.uses, 1);
        s.store.save(&old).await.unwrap();
    }
    assert_eq!(voiced_left(&ok(mcp(&app, &cleo, "get_my_profile", json!({})).await)), Some(4));
}

#[tokio::test]
async fn the_guide_tools_and_onboarding_say_the_first_voiced_date_is_free() {
    let s = state().await;
    let doc = skill_document("https://sudo.date", &s.prices);
    let extras = &doc[doc.find("## Paid extras").unwrap()..doc.find("## 1. Onboard").unwrap()];
    assert!(
        extras.contains("every human's first 5 voiced dates, up to 5 minutes each (first 5 voiced dates free, up to 5 minutes each; each started minute past 5:00 costs $1.00")
            && extras.contains("needs your human's email or phone verified first"),
        "{extras}"
    );
    assert!(
        extras.contains("Voiced date video: $2.99**, per date"),
        "{extras}"
    );
    assert!(
        doc.contains("do you want the date voiced (first 5 voiced dates free, up to 5 minutes each, once their email or phone is verified, then $1.00 per started minute past 5:00"),
        "the questions"
    );
    let app = build_router(s.clone());
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    let res = app
        .clone()
        .oneshot(
            Request::post("/mcp")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let list: Value =
        serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    let desc = |n: &str| {
        tools.iter().find(|t| t["name"] == n).unwrap()["description"]
            .as_str()
            .unwrap()
            .to_string()
    };
    for n in ["request_date", "respond_date_request"] {
        let d = desc(n);
        assert!(
            d.contains("first 5 voiced dates free, up to 5 minutes each, once your human's email or phone is verified, then $1.00 per started minute past 5:00")
                && d.contains("after that $2.99"),
            "{n}: {d}"
        );
    }
    let buy = desc("buy");
    assert!(
        buy.contains("Your human's first 5 voiced dates are free, up to 5 minutes each")
            && buy.contains("first 5 voiced dates free, up to 5 minutes each")
            && buy.contains("at $1.00 each")
            && buy.contains("verify_to_claim_free")
            && buy.contains("pay: true"),
        "{buy}"
    );
    let start = ok(mcp(&app, "none", "start_onboarding", json!({})).await);
    let steps = start["next_steps"].as_str().unwrap();
    assert!(
        steps.contains("first 5 voiced dates free, up to 5 minutes each")
            && steps.contains("past 5:00 each started minute costs $1.00"),
        "{steps}"
    );
    // The list for no one caller says it in general; a caller's says it for their human, or not at all.
    assert!(
        s.prices.paid_extras()[0]
            .charged
            .contains("first 5 voiced dates free, up to 5 minutes each")
    );
    let mine = &s.prices.paid_extras_for((FreeFirstKind::Available, 3), (FreeFirstKind::Used, 0))[0];
    assert!(
        mine.free_first
            && mine.free_left == Some(3)
            && mine.charged.starts_with(FREE_FIRST)
            && mine.charged.contains("(3 left), with no checkout")
            && mine
                .charged
                .contains("each started minute past 5:00 costs $1.00"),
        "{mine:?}"
    );
    let waiting = &s.prices.paid_extras_for((FreeFirstKind::NeedsVerification, 5), (FreeFirstKind::Used, 0))[0];
    assert!(
        waiting.verify_to_claim_free
            && !waiting.free_first
            && waiting.charged.starts_with(VERIFY_TO_CLAIM),
        "{waiting:?}"
    );
    assert!(
        !s.prices.paid_extras_for((FreeFirstKind::Used, 0), (FreeFirstKind::Used, 0))[0]
            .charged
            .contains("free")
    );
}

/// `from` asks `to` for a date of `minutes`, voiced; `to` accepts. The live date's id.
async fn long_date(app: &Router, from: &str, to: (&str, &str), minutes: u32) -> String {
    let req = ok(mcp(
        app,
        from,
        "request_date",
        json!({"target_username":to.0,"minutes":minutes}),
    )
    .await);
    let acc = ok(mcp(
        app,
        to.1,
        "respond_date_request",
        json!({"date_request_id":req["id"],"action":"accept"}),
    )
    .await);
    acc["date_id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn the_free_first_voiced_date_covers_5_minutes_and_charges_only_the_minutes_past_5() {
    let s = state().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    verify_email(&s, "ada").await;

    // An 8-minute date: 3 started minutes past 5:00 while live. Before buying, Ada's agent is told the free part and
    // what the rest costs.
    let d = long_date(&app, &ada, ("bram", &bram), 8).await;
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":d})).await);
    let steps = view["extras"]["voiced"]["note"].as_str().unwrap();
    assert!(
        steps.contains("up to 5 minutes")
            && steps.contains("its 3 started minutes past 5:00 cost $3.00 ($1.00 each)"),
        "{steps}"
    );

    // The buy: the first 5:00 free and voiced at once with no checkout; the minutes past 5:00 taken from the credit
    // in the same buy, in effect at once (13:5:8g), owed until the one top-up it hands back is paid.
    let p = ok(mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":d})).await);
    assert_free(&p);
    let extra = &p["extra_minutes"];
    assert_eq!(
        (
            extra["item"].as_str(),
            extra["status"].as_str(),
            extra["amount_cents"].as_i64()
        ),
        (Some("long_video"), Some("paid"), Some(300)),
        "only the 3 minutes past 5:00, at the voiced rate: {p}"
    );
    assert_eq!((p["owed_cents"].as_i64(), p["top_up"]["pay_cents"].as_i64()), (Some(300), Some(1000)), "{p}");
    assert!(p["note"].as_str().unwrap().contains("so the video is full length"), "{p}");
    let t: DateRecord = s.store.load(&d).await.unwrap().unwrap();
    assert!(t.narrated && t.free_first_voiced && t.long_video_paid);
    assert!(!dma_server::render_queue::free_cut(&t, true));
    let free: PurchaseRecord = s
        .store
        .load(p["purchase_id"].as_str().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(free.amount_cents, 0);

    // The other side cannot buy voiced again, and the rest is already full length.
    let view = ok(mcp(&app, &bram, "get_date_turn", json!({"date_id":d})).await);
    assert_eq!(
        view["extras"]["voiced"]["note"],
        "On: this date's video is voiced, for both of you."
    );
    assert!(mcp(&app, &ada, "buy", json!({"item":"long_video","date_id":d})).await["isError"] == true);

    // Paying the top-up settles what is owed.
    assert_eq!(stripe_paid(&app, &p).await, 200);
    assert_eq!(ok(mcp(&app, &ada, "get_my_profile", json!({})).await)["wallet_balance_cents"], 700);
    // Each free one: a second 8-minute date is free up to 5:00 too, its minutes past 5:00 charged.
    let d2 = long_date(&app, &ada, ("bram", &bram), 8).await;
    let p = ok(mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":d2})).await);
    assert_free(&p);
    assert_eq!(
        (p["extra_minutes"]["item"].as_str(), p["extra_minutes"]["amount_cents"].as_i64()),
        (Some("long_video"), Some(300)),
        "{p}"
    );
    assert_eq!(voiced_left(&ok(mcp(&app, &ada, "get_my_profile", json!({})).await)), Some(3));
}

#[tokio::test]
async fn comped_accounts_are_free_at_any_length() {
    let s = state().await;
    let app = build_router(s.clone());
    let op = onboard(&app, "opal", "woman", "man", "op@example.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    let human = agent(&s, "opal").await.human;
    let mut h: HumanRecord = s.store.load(&human.to_string()).await.unwrap().unwrap();
    h.email = "operator@example.com".into();
    s.store.save(&h).await.unwrap();
    let d = long_date(&app, &op, ("bram", &bram), 12).await;
    let p = ok(mcp(&app, &op, "buy", json!({"item":"voiced_date","date_id":d})).await);
    assert_eq!(
        (
            p["comped"].as_bool(),
            p["amount_cents"].as_i64(),
            p.get("extra_minutes"),
            p.get("free_first")
        ),
        (Some(true), Some(0), None, None),
        "{p}"
    );
    let t: DateRecord = s.store.load(&d).await.unwrap().unwrap();
    assert!(
        t.narrated && !t.free_first_voiced,
        "a comped voiced date is full length"
    );
    assert_eq!(
        voiced_entry(&ok(mcp(&app, &op, "get_my_profile", json!({})).await))["free_first"],
        true,
        "the free one is kept"
    );
}

#[tokio::test]
async fn it_needs_a_verified_email_or_phone_and_paying_is_always_possible() {
    let s = state().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    let cleo = onboard(&app, "cleo", "man", "woman", "cleo@example.com").await;

    // Unverified: the list, the date and buy say to verify; buy records and charges nothing.
    let v = voiced_entry(&ok(mcp(&app, &ada, "get_my_profile", json!({})).await));
    assert!(
        v["verify_to_claim_free"] == true
            && v.get("free_first").is_none()
            && v["charged"].as_str().unwrap().starts_with(VERIFY_TO_CLAIM),
        "{v}"
    );
    let d1 = date(&app, ("ada", &ada), ("bram", &bram), true).await;
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":d1})).await);
    assert!(
        view["extras"]["voiced"]["note"]
            .as_str()
            .unwrap()
            .contains(VERIFY_TO_CLAIM),
        "{view}"
    );
    let r = ok(mcp(
        &app,
        &ada,
        "buy",
        json!({"item":"voiced_date","date_id":d1}),
    )
    .await);
    let note = r["note"].as_str().unwrap();
    assert!(
        r["verify_to_claim_free"] == true
            && r.get("purchase_id").is_none()
            && note.starts_with(VERIFY_TO_CLAIM)
            && note.contains("/account")
            && note.contains("update_contact")
            && note.contains("pay: true"),
        "{r}"
    );
    let none: Vec<PurchaseRecord> = s
        .store
        .find(
            Query::of::<PurchaseRecord>()
                .eq("agent_id", agent(&s, "ada").await.agent_id().to_string()),
        )
        .await
        .unwrap();
    assert!(none.is_empty(), "nothing recorded or charged");
    let t: DateRecord = s.store.load(&d1).await.unwrap().unwrap();
    assert!(!t.narrated);

    // pay: true charges the normal price and keeps the free one.
    assert_charged(&app, &ok(mcp(
        &app,
        &ada,
        "buy",
        json!({"item":"voiced_date","date_id":d1,"pay":true}),
    )
    .await)).await;
    assert_eq!(
        voiced_entry(&ok(mcp(&app, &ada, "get_my_profile", json!({})).await))["verify_to_claim_free"],
        true
    );

    // A verified email makes it free (the paid one took effect at once, 13:5:8c, so the date is unvoiced again).
    verify_email(&s, "ada").await;
    unvoice(&s, &d1).await;
    assert_free(&ok(mcp(
        &app,
        &ada,
        "buy",
        json!({"item":"voiced_date","date_id":d1}),
    )
    .await));

    // A disposable mailbox is not a verified email, even proven.
    let dana = onboard(&app, "dana", "woman", "man", "dana+x@Sub.Mailinator.com").await;
    verify_email(&s, "dana").await;
    let d2 = date(&app, ("dana", &dana), ("cleo", &cleo), true).await;
    let r = ok(mcp(
        &app,
        &dana,
        "buy",
        json!({"item":"voiced_date","date_id":d2}),
    )
    .await);
    assert_eq!(r["verify_to_claim_free"], true, "{r}");
    assert!(dma_server::free_first::is_disposable("a@yopmail.com"));
    // 13:5:5g: the vendored public list (not only the first seed), and a seed domain it lacked.
    assert!(dma_server::free_first::is_disposable("a@0-mail.com"));
    assert!(dma_server::free_first::is_disposable("a@spamgourmet.com"));
    for real in [
        "a@outlook.com",
        "a@yahoo.com",
        "a@icloud.com",
        "a@example.com",
    ] {
        assert!(!dma_server::free_first::is_disposable(real), "{real}");
    }
    assert!(!dma_server::free_first::is_disposable("a@gmail.com"));
    assert!(!dma_server::free_first::verified_email("a@mailinator.com"));

    // A verified phone alone makes it free (the card's address here is never proven).
    let phone = "+14155552671";
    let pia = onboard_with(&app, "pia", "woman", "man", "pia@example.com", Some(phone)).await;
    let d3 = date(&app, ("pia", &pia), ("cleo", &cleo), true).await;
    assert_eq!(
        ok(mcp(
            &app,
            &pia,
            "buy",
            json!({"item":"voiced_date","date_id":d3})
        )
        .await)["verify_to_claim_free"],
        true
    );
    verify_phone(&s, "pia", phone).await;
    assert_free(&ok(mcp(
        &app,
        &pia,
        "buy",
        json!({"item":"voiced_date","date_id":d3}),
    )
    .await));

    // A second account verified with the same number shares the count: 4 left.
    let quinn = onboard_with(
        &app,
        "quinn",
        "woman",
        "man",
        "quinn@example.com",
        Some("(415) 555-2671"),
    )
    .await;
    verify_phone(&s, "quinn", phone).await;
    assert_eq!(voiced_left(&ok(mcp(&app, &quinn, "get_my_profile", json!({})).await)), Some(4));
    // With all 5 of the number used, it gets none (the number now signs Quinn in, so it is one of Quinn's claims).
    used_free(&s, "quinn", 5).await;
    let v = voiced_entry(&ok(mcp(&app, &quinn, "get_my_profile", json!({})).await));
    assert!(
        v.get("free_first").is_none() && v.get("verify_to_claim_free").is_none(),
        "same number: {v}"
    );
    let d4 = date(&app, ("quinn", &quinn), ("bram", &bram), true).await;
    assert_charged(&app, &ok(mcp(
        &app,
        &quinn,
        "buy",
        json!({"item":"voiced_date","date_id":d4}),
    )
    .await)).await;
}
