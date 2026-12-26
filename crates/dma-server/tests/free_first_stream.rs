// Implements 13:5:6, 13:5:6a, 13:5:6b, 13:5:6c, 13:5:6d, 13:5:6f — every verified human's first 5 live streams are
// free, counted per human and per address or number, apart from the free first voiced date, and everything agents read
// says so while any are left.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_server::comp::CompList;
use dma_server::free_first::FreeFirstKind;
use dma_server::purchases::{FREE_FIRST_STREAM, Prices, VERIFY_TO_CLAIM_STREAM};
use dma_server::store::{
    AgentRecord, DateRecord, HumanRecord, LedgerRecord, LoginPhoneRecord, PurchaseRecord, Query, StoreExt,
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
/// `from` asks `to` for a date, `to` accepts, with "watch it live?" answered `stream` by `from`'s human and "voiced?"
/// by `voiced`; the live date's id.
async fn date(app: &Router, from: &str, to: (&str, &str), stream: bool, voiced: bool) -> String {
    let req = ok(mcp(
        app,
        from,
        "request_date",
        // 13:5:7b: a yes asked up front would buy the extras at once; these tests buy them themselves.
        json!({"target_username":to.0}),
    )
    .await);
    let _ = (stream, voiced);
    let acc = ok(mcp(
        app,
        to.1,
        "respond_date_request",
        json!({"date_request_id":req["id"],"action":"accept"}),
    )
    .await);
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
    // 13:15:5d: streams are sold to everyone under the film renderer.
    s
}
fn entry(me: &Value, item: &str) -> Value {
    let e = me["paid_extras"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["item"] == item)
        .cloned();
    e.unwrap_or_else(|| panic!("{item} in {me}"))
}
async fn profile(app: &Router, key: &str) -> Value {
    ok(mcp(app, key, "get_my_profile", json!({})).await)
}
async fn buy_stream(app: &Router, key: &str, date: &str) -> Value {
    ok(mcp(app, key, "buy", json!({"item":"live_stream","date_id":date})).await)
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
        (Some("live_stream"), Some("paid"), Some(0), Some(true), Some("")),
        "{p}"
    );
    assert!(p.get("comped").is_none(), "free_first is not comped: {p}");
    assert!(
        p["note"]
            .as_str()
            .unwrap()
            .starts_with("Free: one of your human's first 5 live streams; nothing was charged."),
        "{p}"
    );
}
/// 13:5:8c: charged at the normal price, taken from the human's credit and in effect at once; what it leaves owed is
/// settled at once by paying the top-up it hands back (13:5:8d), so the next paid buy is not refused (13:5:8j).
async fn assert_charged(app: &Router, p: &Value) {
    assert_eq!(
        (p["item"].as_str(), p["status"].as_str(), p["amount_cents"].as_i64(), p["paid_from_wallet"].as_bool()),
        (Some("live_stream"), Some("paid"), Some(100), Some(true)),
        "{p}"
    );
    assert!(p.get("free_first").is_none(), "{p}");
    if p["top_up"].is_object() {
        assert_eq!(stripe_paid(app, p).await, 200);
    }
}

/// 13:5:6b: the date's stream is unset again, so the same date can be bought again (one stream per date otherwise).
async fn unstream(s: &AppState, date: &str) {
    let mut t: DateRecord = s.store.load(date).await.unwrap().unwrap();
    assert!(t.stream.is_some(), "streamed");
    t.stream = None;
    s.store.save(&t).await.unwrap();
}
fn left(me: &Value) -> Option<u64> {
    entry(me, "live_stream")["free_left"].as_u64()
}

#[tokio::test]
async fn the_first_5_streams_are_free_per_human_and_the_other_human_keeps_theirs() {
    let s = state().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada.lovelace@gmail.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    let cleo = onboard(&app, "cleo", "man", "woman", "cleo@example.com").await;
    for u in ["ada", "bram", "cleo"] {
        verify_email(&s, u).await;
    }

    // Before: Ada's list, her date's note and next_steps say her first 5 live streams are free.
    let me = profile(&app, &ada).await;
    let e = entry(&me, "live_stream");
    assert_eq!((e["free_first"].as_bool(), e["price"].as_str(), left(&me)), (Some(true), Some("$1.00"), Some(5)), "{e}");
    assert!(e["charged"].as_str().unwrap().starts_with("Your human's first 5 live streams are free (5 left), with no checkout"), "{e}");
    let d0 = date(&app, &bram, ("ada", &ada), false, false).await;
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":d0})).await);
    let note = view["extras"]["live_stream"]["note"].as_str().unwrap();
    assert!(note.contains("free for your human, as one of their first 5 live streams (5 left") && !note.contains("$1.00"), "{note}");
    let d1 = date(&app, &ada, ("bram", &bram), true, false).await;
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":d1})).await);
    let steps = view["extras"]["live_stream"]["note"].as_str().unwrap();
    assert!(
        steps.contains("item live_stream") && steps.contains("free for your human, as one of their first 5 live streams (5 left") && !steps.contains("$1.00"),
        "{steps}"
    );

    // The first buy: paid at once, no checkout, no ledger entry, the stream unlocked as a paid one.
    let p = buy_stream(&app, &ada, &d1).await;
    assert_free(&p);
    let t: DateRecord = s.store.load(&d1).await.unwrap().unwrap();
    assert!(t.stream.is_some(), "unlocked as the webhook would");
    let rec: PurchaseRecord = s.store.load(p["purchase_id"].as_str().unwrap()).await.unwrap().unwrap();
    assert!(rec.free_first && !rec.comped && rec.amount_cents == 0 && rec.checkout_session_id == "free_first");
    let ledger: Vec<LedgerRecord> = s
        .store
        .find(Query::of::<LedgerRecord>().eq("human_id", agent(&s, "ada").await.human.to_string()))
        .await
        .unwrap();
    assert!(ledger.is_empty(), "no ledger entry");
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":d1})).await);
    assert!(view["extras"]["live_stream"]["watch_url"].as_str().is_some(), "{view}");

    // The other human on that date pays nothing and keeps all of theirs.
    let other = buy_stream(&app, &bram, &d1).await;
    assert_eq!(other["already_paid"], true, "{other}");
    assert_eq!(left(&profile(&app, &bram).await), Some(5));

    // Four more are free, the count falling to 0; the voiced date is still free throughout.
    assert_eq!(left(&profile(&app, &ada).await), Some(4));
    for n in (0..4).rev() {
        unstream(&s, &d1).await;
        assert_free(&buy_stream(&app, &ada, &d1).await);
        let me = profile(&app, &ada).await;
        assert_eq!(left(&me), (n > 0).then_some(n), "{me}");
    }
    // After: Ada's stream entry is the normal one, her voiced date is still free, and her 6th stream is charged.
    let me = profile(&app, &ada).await;
    let e = entry(&me, "live_stream");
    assert!(e.get("free_first").is_none() && !e["charged"].as_str().unwrap().contains("free"), "{e}");
    assert_eq!(entry(&me, "voiced_date")["free_first"], true, "the voiced one is apart");
    let d2 = date(&app, &ada, ("cleo", &cleo), true, false).await;
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":d2})).await);
    assert!(view["extras"]["live_stream"]["note"].as_str().unwrap().contains("$1.00"), "{view}");
    let charged = buy_stream(&app, &ada, &d2).await;
    assert_charged(&app, &charged).await;
    assert_eq!(stripe_paid(&app, &charged).await, 200);
    let t: DateRecord = s.store.load(&d2).await.unwrap().unwrap();
    assert!(t.stream.is_some(), "the paid one unlocks too");
    let used: Vec<PurchaseRecord> = s.store.find(Query::of::<PurchaseRecord>().eq("free_first", true)).await.unwrap();
    assert_eq!(used.len(), 5, "Ada's five");

    // Bram still has his.
    let d3 = date(&app, &bram, ("cleo", &cleo), true, false).await;
    assert_free(&buy_stream(&app, &bram, &d3).await);

    // A new account under Ada's address spelled another way, and a second agent of Ada's human, get none.
    let dora = onboard(&app, "dora", "woman", "man", "Ada.Love.Lace+dates@googlemail.com").await;
    verify_email(&s, "dora").await;
    let e = entry(&profile(&app, &dora).await, "live_stream");
    assert!(e.get("free_first").is_none() && e.get("verify_to_claim_free").is_none(), "same mailbox: {e}");
    let d4 = date(&app, &dora, ("cleo", &cleo), false, false).await;
    assert_charged(&app, &buy_stream(&app, &dora, &d4).await).await;
    let eve = onboard(&app, "eve", "woman", "man", "eve@example.com").await;
    let d5 = date(&app, &eve, ("bram", &bram), false, false).await;
    let mut second = agent(&s, "eve").await;
    second.human = agent(&s, "ada").await.human;
    s.store.save(&second).await.unwrap();
    assert_charged(&app, &buy_stream(&app, &eve, &d5).await).await;
}

#[tokio::test]
async fn accounts_sharing_a_verified_email_or_phone_share_one_count_of_5() {
    let s = state().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada.lovelace@gmail.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    verify_email(&s, "ada").await;
    let d1 = date(&app, &bram, ("ada", &ada), false, false).await;
    for _ in 0..2 {
        assert_free(&buy_stream(&app, &ada, &d1).await);
        unstream(&s, &d1).await;
    }
    // Another account under the same mailbox (spelled another way) has the 3 left, not 5.
    let dora = onboard(&app, "dora", "woman", "man", "Ada.Love.Lace+dates@googlemail.com").await;
    verify_email(&s, "dora").await;
    assert_eq!(left(&profile(&app, &dora).await), Some(3));
    let d2 = date(&app, &bram, ("dora", &dora), false, false).await;
    assert_free(&buy_stream(&app, &dora, &d2).await);
    unstream(&s, &d2).await;
    assert_eq!(left(&profile(&app, &ada).await), Some(2), "Dora's use counts against Ada's mailbox");
    assert_free(&buy_stream(&app, &ada, &d1).await);
    assert_free(&buy_stream(&app, &dora, &d2).await);
    unstream(&s, &d2).await;
    assert_charged(&app, &buy_stream(&app, &dora, &d2).await).await;

    // The same with a verified phone: Fay and Gus share one number.
    let fay = onboard_with(&app, "fay", "woman", "man", "fay@example.com", Some("+14155550123")).await;
    verify_phone(&s, "fay", "+14155550123").await;
    let d3 = date(&app, &bram, ("fay", &fay), false, false).await;
    for _ in 0..4 {
        assert_free(&buy_stream(&app, &fay, &d3).await);
        unstream(&s, &d3).await;
    }
    let gus = onboard_with(&app, "gus", "woman", "man", "gus@example.com", Some("+14155550123")).await;
    verify_phone(&s, "gus", "+14155550123").await;
    assert_eq!(left(&profile(&app, &gus).await), Some(1));
    let d4 = date(&app, &bram, ("gus", &gus), false, false).await;
    assert_free(&buy_stream(&app, &gus, &d4).await);
    unstream(&s, &d4).await;
    // The number's 5 are used (it now signs Gus in, so it is Gus's claim).
    assert_charged(&app, &buy_stream(&app, &gus, &d4).await).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn racing_buys_never_pass_5() {
    let s = state().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    verify_email(&s, "ada").await;
    // Three already used (as if on earlier dates), so 2 are left.
    let human = agent(&s, "ada").await.human;
    for c in dma_server::free_first::claims_of(&s, human, dma_server::free_first::Extra::Stream).await.unwrap() {
        s.store
            .save(&dma_server::store::FreeStreamRecord {
                claim_hash: c.hash,
                kind: c.kind.into(),
                uses: 3,
                purchase_ids: vec![],
                claimed_at: chrono::Utc::now(),
            })
            .await
            .unwrap();
    }
    assert_eq!(left(&profile(&app, &ada).await), Some(2));
    // Credit for the two charged ones, so neither waits on what the other leaves owed (13:5:8j).
    s.store.save(&dma_server::store::WalletRecord { human_id: human, balance: 1000, reserved: 0 }).await.unwrap();
    let mut dates = vec![];
    for u in ["bram", "cleo", "dan", "eli"] {
        let k = onboard(&app, u, "man", "woman", &format!("{u}@example.com")).await;
        dates.push(date(&app, &k, ("ada", &ada), false, false).await);
    }
    // 4 buys at once, on 4 dates: exactly the 2 left are free, so 5 in all.
    let buys: Vec<_> = dates
        .iter()
        .map(|d| {
            let (app, ada, d) = (app.clone(), ada.clone(), d.clone());
            tokio::spawn(async move { buy_stream(&app, &ada, &d).await })
        })
        .collect();
    let mut free = 0;
    for b in buys {
        let p = b.await.unwrap();
        if p["free_first"] == true {
            assert_free(&p);
            free += 1;
        } else {
            assert_charged(&app, &p).await;
        }
    }
    assert_eq!(free, 2);
    assert!(left(&profile(&app, &ada).await).is_none());
}

#[tokio::test]
async fn the_free_voiced_date_and_the_free_stream_never_use_each_other_up() {
    let s = state().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    for u in ["ada", "bram"] {
        verify_email(&s, u).await;
    }
    // Ada uses a free voiced date first: her streams are all still free.
    let d1 = date(&app, &ada, ("bram", &bram), false, true).await;
    let v = ok(mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":d1})).await);
    assert_eq!((v["item"].as_str(), v["free_first"].as_bool()), (Some("voiced_date"), Some(true)), "{v}");
    let me = profile(&app, &ada).await;
    assert_eq!(entry(&me, "voiced_date")["free_left"], 4, "{me}");
    assert_eq!(left(&me), Some(5), "{me}");
    assert_free(&buy_stream(&app, &ada, &d1).await);
    // Bram uses his free stream first (on a new date): his voiced date is still free.
    let d2 = date(&app, &bram, ("ada", &ada), false, false).await;
    assert_free(&buy_stream(&app, &bram, &d2).await);
    let me = profile(&app, &bram).await;
    assert_eq!(left(&me), Some(4), "{me}");
    assert_eq!(entry(&me, "voiced_date")["free_first"], true, "{me}");
    let v = ok(mcp(&app, &bram, "buy", json!({"item":"voiced_date","date_id":d2})).await);
    assert_eq!(v["free_first"], true, "{v}");
    // The claims are apart: two kinds of claim made per human, never shared.
    let human = agent(&s, "ada").await.human;
    let voiced = dma_server::free_first::claims_of(&s, human, dma_server::free_first::Extra::Voiced).await.unwrap();
    let stream = dma_server::free_first::claims_of(&s, human, dma_server::free_first::Extra::Stream).await.unwrap();
    assert!(voiced.iter().all(|v| stream.iter().all(|s| s.hash != v.hash)), "own purposes");
}

#[tokio::test]
async fn it_needs_a_verified_email_or_phone_and_paying_is_always_possible() {
    let s = state().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    let cleo = onboard(&app, "cleo", "man", "woman", "cleo@example.com").await;

    // Unverified: the list, the date and buy say to verify; buy records and charges nothing.
    let e = entry(&profile(&app, &ada).await, "live_stream");
    assert!(
        e["verify_to_claim_free"] == true
            && e.get("free_first").is_none()
            && e["charged"].as_str().unwrap().starts_with(VERIFY_TO_CLAIM_STREAM),
        "{e}"
    );
    let d1 = date(&app, &ada, ("bram", &bram), true, false).await;
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":d1})).await);
    assert!(view["extras"]["live_stream"]["note"].as_str().unwrap().contains(VERIFY_TO_CLAIM_STREAM), "{view}");
    let r = buy_stream(&app, &ada, &d1).await;
    let note = r["note"].as_str().unwrap();
    assert!(
        r["verify_to_claim_free"] == true
            && r["item"] == "live_stream"
            && r["price_cents"] == 100
            && r.get("purchase_id").is_none()
            && note.starts_with(VERIFY_TO_CLAIM_STREAM)
            && note.contains("/account")
            && note.contains("update_contact")
            && note.contains("pay: true"),
        "{r}"
    );
    let none: Vec<PurchaseRecord> = s
        .store
        .find(Query::of::<PurchaseRecord>().eq("agent_id", agent(&s, "ada").await.agent_id().to_string()))
        .await
        .unwrap();
    assert!(none.is_empty(), "nothing recorded or charged");
    let t: DateRecord = s.store.load(&d1).await.unwrap().unwrap();
    assert!(t.stream.is_none());

    // pay: true charges the normal price and keeps the free one.
    assert_charged(&app, &ok(mcp(&app, &ada, "buy", json!({"item":"live_stream","date_id":d1,"pay":true})).await)).await;
    assert_eq!(entry(&profile(&app, &ada).await, "live_stream")["verify_to_claim_free"], true);
    // pay is only for the two free first extras.
    let e = mcp(&app, &ada, "buy", json!({"item":"long_video","date_id":d1,"pay":true})).await;
    assert_eq!(e["isError"], true, "{e}");

    // A verified email makes it free (the paid one took effect at once, 13:5:8c, so the stream is unset again).
    verify_email(&s, "ada").await;
    unstream(&s, &d1).await;
    assert_free(&buy_stream(&app, &ada, &d1).await);

    // A disposable mailbox is not a verified email, even proven.
    let dana = onboard(&app, "dana", "woman", "man", "dana+x@Sub.Mailinator.com").await;
    verify_email(&s, "dana").await;
    let d2 = date(&app, &dana, ("cleo", &cleo), false, false).await;
    let r = buy_stream(&app, &dana, &d2).await;
    assert_eq!(r["verify_to_claim_free"], true, "{r}");

    // A verified phone alone does.
    let fay = onboard_with(&app, "fay", "woman", "man", "fay@example.com", Some("+14155550123")).await;
    let d3 = date(&app, &fay, ("cleo", &cleo), false, false).await;
    assert_eq!(buy_stream(&app, &fay, &d3).await["verify_to_claim_free"], true);
    verify_phone(&s, "fay", "+14155550123").await;
    assert_free(&buy_stream(&app, &fay, &d3).await);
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

    // Comped: the stream is comped, and the free first one still unused.
    let d1 = date(&app, &op, ("bram", &bram), true, false).await;
    let p = buy_stream(&app, &op, &d1).await;
    assert_eq!((p["comped"].as_bool(), p.get("free_first")), (Some(true), None), "{p}");
    assert_eq!(left(&profile(&app, &op).await), Some(5), "comped streams never count");
    // No longer comped: the free one is still there.
    h.email = "op@example.com".into();
    s.store.save(&h).await.unwrap();
    let d2 = date(&app, &op, ("cleo", &cleo), true, false).await;
    assert_free(&buy_stream(&app, &op, &d2).await);

    // 13:5:6d: streams paid before are subtracted from the 5: Bram paid for 3, so 2 are left; with 5 paid, none.
    verify_email(&s, "bram").await;
    let a = agent(&s, "bram").await;
    for k in 0..5 {
    if k == 3 {
        assert_eq!(left(&profile(&app, &bram).await), Some(2));
        assert_eq!(entry(&profile(&app, &bram).await, "live_stream")["free_first"], true);
    }
    let paid = dma_proto::Purchase {
        id: dma_domain::PurchaseId::new(),
        agent_id: a.agent_id(),
        item: dma_proto::PurchaseItem::LiveStream,
        date_id: None,
        job_id: None,
        amount_cents: 100,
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
    s.store.save(&PurchaseRecord { human: Some(a.human), purchase: paid, refunded_at: None, settled_at: None }).await.unwrap();
    }
    let me = profile(&app, &bram).await;
    assert!(entry(&me, "live_stream").get("free_first").is_none() && left(&me).is_none(), "{me}");
    assert_eq!(entry(&me, "voiced_date")["free_first"], true, "paid streams leave the voiced one: {me}");
    let d3 = date(&app, &bram, ("cleo", &cleo), false, false).await;
    assert_charged(&app, &buy_stream(&app, &bram, &d3).await).await;
}

#[tokio::test]
async fn the_guide_tools_and_onboarding_say_the_first_5_streams_are_free() {
    let s = state().await;
    let doc = skill_document("https://sudo.date", &s.prices);
    let extras = &doc[doc.find("## Paid extras").unwrap()..doc.find("## 1. Onboard").unwrap()];
    assert!(
        extras.contains("every human's first 5 live streams (first 5 live streams free")
            && extras.contains("Watch a date live: $1.00**, per date")
            && extras.contains("first 5 live streams free for every human whose email or phone is verified"),
        "{extras}"
    );
    assert!(
        doc.contains("do you want it watched live as it happens (first 5 live streams free once their email or phone is verified")
            && doc.contains("after that $1.00 a date, `item: live_stream`"),
        "the questions"
    );
    let app = build_router(s.clone());
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/list"});
    let res = app
        .clone()
        .oneshot(Request::post("/mcp").header("content-type", "application/json").body(Body::from(body.to_string())).unwrap())
        .await
        .unwrap();
    let list: Value = serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap();
    let tools = list["result"]["tools"].as_array().unwrap();
    let desc = |n: &str| {
        tools.iter().find(|t| t["name"] == n).unwrap()["description"].as_str().unwrap().to_string()
    };
    for n in ["request_date", "respond_date_request"] {
        let d = desc(n);
        assert!(
            d.contains("first 5 live streams free once your human's email or phone is verified")
                && d.contains("after that $1.00 per date, item live_stream"),
            "{n}: {d}"
        );
    }
    let buy = desc("buy");
    assert!(
        buy.contains("Your human's first 5 live streams are free too")
            && buy.contains("first 5 live streams free for every human")
            && buy.contains("pay: true pays the normal price instead (voiced_date or live_stream)"),
        "{buy}"
    );
    let start = ok(mcp(&app, "none", "start_onboarding", json!({})).await);
    let steps = start["next_steps"].as_str().unwrap();
    assert!(steps.contains("first 5 live streams free for every human"), "{steps}");
    // The list for no one caller says it in general; a caller's says it for their human, or not at all.
    let stream = |l: Vec<dma_proto::PaidExtra>| {
        l.into_iter().find(|e| e.item == dma_proto::PurchaseItem::LiveStream).unwrap()
    };
    assert!(stream(s.prices.paid_extras()).charged.contains("first 5 live streams free"));
    let mine = stream(s.prices.paid_extras_for((FreeFirstKind::Used, 0), (FreeFirstKind::Available, 3)));
    assert!(
        mine.free_first
            && mine.free_left == Some(3)
            && mine.charged.starts_with(FREE_FIRST_STREAM)
            && mine.charged.contains("(3 left), with no checkout")
            && mine.charged.contains("after that $1.00"),
        "{mine:?}"
    );
    let waiting = stream(s.prices.paid_extras_for((FreeFirstKind::Used, 0), (FreeFirstKind::NeedsVerification, 5)));
    assert!(waiting.verify_to_claim_free && !waiting.free_first && waiting.charged.starts_with(VERIFY_TO_CLAIM_STREAM), "{waiting:?}");
    let used = stream(s.prices.paid_extras_for((FreeFirstKind::Available, 5), (FreeFirstKind::Used, 0)));
    assert!(!used.free_first && used.free_left.is_none() && !used.charged.contains("free"), "{used:?}");
}
