// Implements 13:5:8, 13:5:8a, 13:5:8b, 13:5:8c, 13:5:8d, 13:5:8e, 13:5:8i — extras are taken from the human's credit
// wallet; a date's extras are one `buy` with at most one checkout, a credit pack, whose payment credits the wallet
// and then takes every item, once.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_server::comp::CompList;
use dma_server::purchases::Prices;
use dma_server::store::{
    AgentRecord, DateRecord, LedgerRecord, PurchaseRecord, Query, StoreExt, TopUpRecord,
    WalletRecord,
};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use tower::ServiceExt;

const SECRET: &str = "whsec_fixture_only";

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
fn err(r: Value) -> String {
    assert_eq!(r["isError"], true, "{r}");
    r.to_string()
}
async fn onboard(
    app: &Router,
    user: &str,
    gender: &str,
    seeking: &str,
    card_email: &str,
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
        "contact_card":{"full_name":"Test Person","email":card_email,"phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    ok(mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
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
/// `from` asks `to` for a date, asking nothing up front (a yes would buy at once, 13:5:7b), and `to` accepts; the
/// live date's id.
async fn date(app: &Router, from: &str, to: (&str, &str)) -> String {
    date_asking(app, from, to, false).await
}
async fn date_asking(app: &Router, from: &str, to: (&str, &str), yes: bool) -> String {
    let req = ok(mcp(
        app,
        from,
        "request_date",
        json!({"target_username":to.0,"live_stream":yes,"voiced":yes}),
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
/// 13:7:6e: the human behind `username` proves their address.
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
            .unwrap()
    );
}
async fn set_balance(s: &AppState, username: &str, cents: i64) {
    let human = agent(s, username).await.human;
    s.store
        .save(&WalletRecord {
            human_id: human,
            balance: cents,
            reserved: 0,
        })
        .await
        .unwrap();
}
async fn balance(s: &AppState, username: &str) -> i64 {
    let human = agent(s, username).await.human;
    s.store
        .load::<WalletRecord>(&human.to_string())
        .await
        .unwrap()
        .map_or(0, |w| w.balance)
}
async fn top_ups(s: &AppState) -> Vec<TopUpRecord> {
    s.store.find(Query::of::<TopUpRecord>()).await.unwrap()
}
async fn ledger(s: &AppState, username: &str) -> Vec<Value> {
    let human = agent(s, username).await.human;
    let l: Vec<LedgerRecord> = s
        .store
        .find(Query::of::<LedgerRecord>().eq("human_id", human.to_string()))
        .await
        .unwrap();
    l.into_iter().map(|l| l.entry).collect()
}
/// A signed `checkout.session.completed` for a top-up, as Stripe sends it.
async fn pay_top_up(app: &Router, evt: &str, top_up: &Value) -> u16 {
    use hmac::{Hmac, Mac};
    let session = top_up["checkout_url"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap();
    let body = json!({"id":evt,"type":"checkout.session.completed","data":{"object":{"id":session,"mode":"payment",
        "payment_status":"paid","amount_total":top_up["pay_cents"],"currency":"usd","metadata":{"top_up_id":top_up["top_up_id"]}}}})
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
/// Ada and Bram, verified, with Ada's free voiced dates and streams used up; a live date between them.
async fn world(s: &AppState) -> (Router, String, String, String) {
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    for u in ["ada", "bram"] {
        verify_email(s, u).await;
    }
    dma_server::testkit::spend_free_voiced(s, "ada").await;
    dma_server::testkit::spend_free_stream(s, "ada").await;
    let d = date(&app, &ada, ("bram", &bram)).await;
    (app, ada, bram, d)
}
fn both(d: &str) -> Value {
    json!({"date_id":d,"items":["voiced_date","live_stream"]})
}

#[tokio::test]
async fn a_dates_extras_take_effect_at_once_owed_until_one_top_up_settles_them() {
    let s = state().await;
    let (app, ada, _bram, d) = world(&s).await;

    // One buy with an empty wallet: both are in effect at once, the wallet owes $3.99, one checkout settles it.
    let r = ok(mcp(&app, &ada, "buy", both(&d)).await);
    let ps = r["purchases"].as_array().unwrap();
    assert_eq!(ps.len(), 2, "{r}");
    for p in ps {
        assert_eq!(
            (
                p["status"].as_str(),
                p["paid_from_wallet"].as_bool(),
                p["checkout_url"].as_str()
            ),
            (Some("paid"), Some(true), Some("")),
            "{p}"
        );
    }
    let dr: DateRecord = s.store.load(&d).await.unwrap().unwrap();
    assert!(
        dr.narrated && dr.stream.is_some(),
        "both in effect, neither unlock overwriting the other"
    );
    assert_eq!(
        (r["wallet_balance_cents"].as_i64(), r["owed_cents"].as_i64()),
        (Some(-399), Some(399)),
        "{r}"
    );
    let t = r["top_up"].clone();
    assert_eq!(
        (
            t["pay_cents"].as_i64(),
            t["credit_cents"].as_i64(),
            t["price"].as_str()
        ),
        (Some(1000), Some(1000), Some("$10.00")),
        "{r}"
    );
    assert!(
        r["note"].as_str().unwrap().contains("owes $3.99")
            && r["note"]
                .as_str()
                .unwrap()
                .contains("one payment of $10.00"),
        "{r}"
    );
    assert_eq!(top_ups(&s).await.len(), 1);
    for p in ps {
        let rec: PurchaseRecord = s
            .store
            .load(p["purchase_id"].as_str().unwrap())
            .await
            .unwrap()
            .unwrap();
        assert!(
            rec.status == dma_proto::PurchaseStatus::Paid && rec.paid_from_wallet && rec.optimistic,
            "{rec:?}"
        );
    }
    let me = ok(mcp(&app, &ada, "get_my_profile", json!({})).await);
    assert_eq!(
        (me["owed_cents"].as_i64(), me["owed"].as_str()),
        (Some(399), Some("$3.99")),
        "{me}"
    );
    assert!(
        me["paid_extras"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["owed"] == "$3.99"),
        "{me}"
    );

    // While owed, a paid extra for another date waits for its payment, on the same checkout (13:5:8j).
    let cleo = onboard(&app, "cleo", "man", "woman", "cleo@example.com").await;
    let d2 = date(&app, &ada, ("cleo", &cleo)).await;
    let blocked = ok(mcp(
        &app,
        &ada,
        "buy",
        json!({"item":"live_stream","date_id":d2}),
    )
    .await);
    assert_eq!(
        (blocked["status"].as_str(), blocked["owed_cents"].as_i64()),
        (Some("pending"), Some(399)),
        "{blocked}"
    );
    let d2r: DateRecord = s.store.load(&d2).await.unwrap().unwrap();
    assert!(d2r.stream.is_none(), "not on until paid");
    assert_eq!(
        blocked["top_up"]["top_up_id"], t["top_up_id"],
        "one debt, one link"
    );
    assert!(
        blocked["note"]
            .as_str()
            .unwrap()
            .starts_with("Waiting for its payment"),
        "{blocked}"
    );
    let dr2: DateRecord = s.store.load(&d2).await.unwrap().unwrap();
    assert!(dr2.stream.is_none());
    assert_eq!(balance(&s, "ada").await, -399);
    assert_eq!(top_ups(&s).await.len(), 1);

    // The pack is paid: what is owed is settled first, then the second date's stream that waited on it is taken.
    assert_eq!(pay_top_up(&app, "evt_pack", &t).await, 200);
    assert_eq!(balance(&s, "ada").await, 501);
    let dr2: DateRecord = s.store.load(&d2).await.unwrap().unwrap();
    assert!(dr2.stream.is_some(), "on once paid");
    let tr: TopUpRecord = s
        .store
        .load(t["top_up_id"].as_str().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(tr.status, dma_proto::PurchaseStatus::Paid);
    // The same event again, or another event for the same session, changes nothing.
    assert_eq!(pay_top_up(&app, "evt_pack", &t).await, 200);
    assert_eq!(pay_top_up(&app, "evt_pack_retry", &t).await, 200);
    assert_eq!(balance(&s, "ada").await, 501);
    let l = ledger(&s, "ada").await;
    let kinds = |k: &str| {
        l.iter()
            .filter(|e| e["entry_kind"] == k)
            .map(|e| e["delta_credits"].as_i64().unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(kinds("purchase_credit"), vec![1000]);
    let mut debits = kinds("extra_debit");
    debits.sort_unstable();
    assert_eq!(debits, vec![-299, -100, -100]);
    assert_eq!(kinds("extra_offset").iter().sum::<i64>(), 499);
    let me = ok(mcp(&app, &ada, "get_my_profile", json!({})).await);
    assert!(me["owed_cents"] == 0 && me.get("owed").is_none(), "{me}");

    // Settled, the next extra is taken from the credit with no checkout.
    let next = ok(mcp(
        &app,
        &ada,
        "buy",
        json!({"item":"voiced_date","date_id":d2}),
    )
    .await);
    assert_eq!(
        (
            next["status"].as_str(),
            next["wallet_balance_cents"].as_i64()
        ),
        (Some("paid"), Some(202)),
        "{next}"
    );
    assert!(
        next.get("top_up").is_none_or(Value::is_null) && next.get("owed_cents").is_none(),
        "{next}"
    );
}

#[tokio::test]
async fn yeses_asked_up_front_are_one_order_with_one_link_when_the_date_is_agreed() {
    let s = state().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    for u in ["ada", "bram"] {
        verify_email(&s, u).await;
    }
    dma_server::testkit::spend_free_voiced(&s, "ada").await;
    dma_server::testkit::spend_free_stream(&s, "ada").await;
    let d = date_asking(&app, &ada, ("bram", &bram), true).await;
    let dr: DateRecord = s.store.load(&d).await.unwrap().unwrap();
    assert!(dr.narrated && dr.stream.is_some(), "both on from the start");
    let view = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":d})).await);
    let (v, l) = (
        &view["extras"]["voiced"]["purchase"],
        &view["extras"]["live_stream"]["purchase"],
    );
    assert_eq!(
        (v["optimistic"].as_bool(), l["optimistic"].as_bool()),
        (Some(true), Some(true)),
        "{view}"
    );
    assert_eq!(
        v["top_up"]["top_up_id"], l["top_up"]["top_up_id"],
        "one payment for the date: {view}"
    );
    assert_eq!(v["wallet_balance_cents"].as_i64(), Some(-399), "{view}");
    assert_eq!(top_ups(&s).await.len(), 1);
    assert_eq!(pay_top_up(&app, "evt_up_front", &v["top_up"]).await, 200);
    assert_eq!(
        dma_server::wallet::balance(&s, agent(&s, "ada").await.human)
            .await
            .unwrap(),
        601
    );
}

#[tokio::test]
async fn a_wallet_that_covers_the_order_takes_it_with_no_checkout() {
    let mut s = state().await;
    // A wallet that covers the order needs no Stripe at all.
    s.checkout = None;
    let (app, ada, bram, d) = world(&s).await;
    set_balance(&s, "ada", 500).await;
    let r = ok(mcp(&app, &ada, "buy", both(&d)).await);
    assert!(r["top_up"].is_null(), "{r}");
    for p in r["purchases"].as_array().unwrap() {
        assert_eq!(
            (
                p["status"].as_str(),
                p["checkout_url"].as_str(),
                p["paid_from_wallet"].as_bool()
            ),
            (Some("paid"), Some(""), Some(true)),
            "{p}"
        );
    }
    assert_eq!(r["wallet_balance_cents"], 101);
    assert!(r["note"].as_str().unwrap().contains("$1.01"), "{r}");
    assert_eq!(balance(&s, "ada").await, 101);
    assert!(top_ups(&s).await.is_empty());
    let dr: DateRecord = s.store.load(&d).await.unwrap().unwrap();
    assert!(dr.narrated && dr.stream.is_some());
    // The other side's buy of the same is already paid and takes nothing.
    let other = ok(mcp(
        &app,
        &bram,
        "buy",
        json!({"item":"live_stream","date_id":d}),
    )
    .await);
    assert_eq!(other["already_paid"], true, "{other}");
    assert_eq!(balance(&s, "bram").await, 0);
    // One item answers its own view with the balance after it; short with no checkout is 503 as before.
    let cleo = onboard(&app, "cleo", "man", "woman", "cleo@example.com").await;
    let dex = onboard(&app, "dex", "man", "woman", "dex@example.com").await;
    let d2 = date(&app, &ada, ("cleo", &cleo)).await;
    let one = ok(mcp(
        &app,
        &ada,
        "buy",
        json!({"item":"live_stream","date_id":d2}),
    )
    .await);
    assert_eq!(
        (one["status"].as_str(), one["wallet_balance_cents"].as_i64()),
        (Some("paid"), Some(1)),
        "{one}"
    );
    let d3 = date(&app, &ada, ("dex", &dex)).await;
    assert!(
        err(mcp(
            &app,
            &ada,
            "buy",
            json!({"item":"live_stream","date_id":d3})
        )
        .await)
        .contains("not available")
    );
    assert_eq!(balance(&s, "ada").await, 1);
}

#[tokio::test]
async fn racing_buys_never_overdraw_the_wallet_or_run_into_debt_twice() {
    let mut s = state().await;
    s.checkout = None;
    let (app, ada, _bram, d1) = world(&s).await;
    let cleo = onboard(&app, "cleo", "man", "woman", "cleo@example.com").await;
    let dex = onboard(&app, "dex", "man", "woman", "dex@example.com").await;
    let d2 = date(&app, &ada, ("cleo", &cleo)).await;
    let d3 = date(&app, &ada, ("dex", &dex)).await;
    // Enough for two of the three streams.
    set_balance(&s, "ada", 250).await;
    let buy = |d: String| {
        let (app, ada) = (app.clone(), ada.clone());
        async move { mcp(&app, &ada, "buy", json!({"item":"live_stream","date_id":d})).await }
    };
    let (a, b, c) = tokio::join!(buy(d1), buy(d2), buy(d3));
    let paid = [a, b, c].iter().filter(|r| r["isError"] == false).count();
    assert_eq!(paid, 2);
    assert_eq!(balance(&s, "ada").await, 50);
    let debits = ledger(&s, "ada")
        .await
        .iter()
        .filter(|e| e["entry_kind"] == "extra_debit")
        .count();
    assert_eq!(debits, 2);

    // With checkout, an empty wallet lets one order run into debt, never two at once.
    let s = state().await;
    let (app, ada, _bram, d1) = world(&s).await;
    let cleo = onboard(&app, "cleo", "man", "woman", "cleo@example.com").await;
    let d2 = date(&app, &ada, ("cleo", &cleo)).await;
    let buy = |d: String| {
        let (app, ada) = (app.clone(), ada.clone());
        async move { ok(mcp(&app, &ada, "buy", json!({"item":"live_stream","date_id":d})).await) }
    };
    let (a, b) = tokio::join!(buy(d1), buy(d2));
    let given = [&a, &b].iter().filter(|r| r["status"] == "paid").count();
    let waiting = [&a, &b].iter().filter(|r| r["status"] == "pending").count();
    assert_eq!((given, waiting), (1, 1), "{a} {b}");
    assert_eq!(balance(&s, "ada").await, -100);
}

#[tokio::test]
async fn free_and_comped_extras_take_nothing_from_the_wallet() {
    let s = state().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    let bram = onboard(&app, "bram", "man", "woman", "bram@example.com").await;
    let op = onboard(&app, "opal", "woman", "man", "operator@example.com").await;
    for u in ["ada", "bram", "opal"] {
        verify_email(&s, u).await;
    }
    // Ada even owes: free extras are never blocked.
    set_balance(&s, "ada", -150).await;
    set_balance(&s, "opal", 500).await;
    // Ada's first voiced date and first stream are free: one buy, nothing taken, no checkout.
    let d = date(&app, &ada, ("bram", &bram)).await;
    let r = ok(mcp(&app, &ada, "buy", both(&d)).await);
    assert!(r["top_up"].is_null(), "{r}");
    for p in r["purchases"].as_array().unwrap() {
        assert_eq!(
            (p["free_first"].as_bool(), p["amount_cents"].as_i64()),
            (Some(true), Some(0)),
            "{p}"
        );
    }
    assert_eq!(balance(&s, "ada").await, -150);
    assert_eq!(r["owed_cents"], 150, "{r}");
    // A comped operator's extras are comped, and their wallet untouched.
    let cleo = onboard(&app, "cleo", "man", "woman", "cleo@example.com").await;
    let d2 = date(&app, &op, ("cleo", &cleo)).await;
    let r = ok(mcp(&app, &op, "buy", both(&d2)).await);
    for p in r["purchases"].as_array().unwrap() {
        assert_eq!(p["comped"], true, "{p}");
    }
    assert_eq!(balance(&s, "opal").await, 500);
    assert!(ledger(&s, "ada").await.is_empty() && ledger(&s, "opal").await.is_empty());
}

#[tokio::test]
async fn items_are_checked_before_anything_is_bought() {
    let s = state().await;
    let (app, ada, _bram, d) = world(&s).await;
    for (args, says) in [
        (
            json!({"date_id":d,"items":["voiced_date","long_video"]}),
            "leave out long_video",
        ),
        (
            json!({"date_id":d,"items":["live_stream","live_stream"]}),
            "each item once",
        ),
        (
            json!({"date_id":d,"items":["live_stream","premium_voice"]}),
            "may only combine",
        ),
        (
            json!({"date_id":d,"item":"live_stream","items":["voiced_date"]}),
            "not both",
        ),
    ] {
        assert!(
            err(mcp(&app, &ada, "buy", args.clone()).await).contains(says),
            "{args}"
        );
    }
    assert!(top_ups(&s).await.is_empty());
}

#[test]
fn the_pack_is_the_smallest_whose_credit_covers_the_shortfall() {
    let p = Prices::default();
    assert_eq!(p.packs, vec![(1000, 1000), (2000, 2100), (5000, 5300)]);
    for (short, pack) in [
        (1, (1000, 1000)),
        (399, (1000, 1000)),
        (1000, (1000, 1000)),
        (1001, (2000, 2100)),
        (2100, (2000, 2100)),
        (2101, (5000, 5300)),
        (5300, (5000, 5300)),
        (5301, (5400, 5400)),
    ] {
        assert_eq!(p.pack_for(short), pack, "{short}");
    }
    let env = |v: &'static str| move |k: &str| (k == "DMA_CREDIT_PACKS").then(|| v.to_string());
    assert_eq!(
        Prices::from_vars(env("2000:2100/1000:1000")).packs,
        vec![(1000, 1000), (2000, 2100)]
    );
    assert_eq!(
        Prices::from_vars(env("1000:1000,2000:2100")).packs,
        vec![(1000, 1000), (2000, 2100)]
    );
    // A malformed list, or credit below the price, keeps the defaults.
    assert_eq!(Prices::from_vars(env("1000:900")).packs, p.packs);
    assert_eq!(Prices::from_vars(env("ten")).packs, p.packs);
}

#[tokio::test]
async fn top_up_adds_a_pack_and_the_profile_shows_the_balance() {
    let s = state().await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "woman", "man", "ada@example.com").await;
    let me = ok(mcp(&app, &ada, "get_my_profile", json!({})).await);
    assert_eq!(
        (
            me["wallet_balance_cents"].as_i64(),
            me["wallet_balance"].as_str()
        ),
        (Some(0), Some("$0.00")),
        "{me}"
    );
    let packs = me["credit_packs"].as_array().unwrap();
    assert_eq!(packs.len(), 3);
    assert_eq!(
        (packs[1]["price"].as_str(), packs[1]["credit"].as_str()),
        (Some("$20.00"), Some("$21.00"))
    );
    assert!(
        err(mcp(&app, &ada, "top_up", json!({"pack_cents":1500})).await)
            .contains("1000, 2000, 5000")
    );
    let r = ok(mcp(&app, &ada, "top_up", json!({"pack_cents":2000})).await);
    let t = r["top_up"].clone();
    assert_eq!(
        (
            t["pay_cents"].as_i64(),
            t["credit_cents"].as_i64(),
            t["status"].as_str()
        ),
        (Some(2000), Some(2100), Some("pending")),
        "{r}"
    );
    assert_eq!(pay_top_up(&app, "evt_twenty", &t).await, 200);
    let me = ok(mcp(&app, &ada, "get_my_profile", json!({})).await);
    assert_eq!(
        (
            me["wallet_balance_cents"].as_i64(),
            me["wallet_balance"].as_str()
        ),
        (Some(2100), Some("$21.00")),
        "{me}"
    );
    // The smallest pack when none is named; a wrong amount is refused and credits nothing.
    let r = ok(mcp(&app, &ada, "top_up", json!({})).await);
    let mut t = r["top_up"].clone();
    assert_eq!(t["pay_cents"], 1000);
    t["pay_cents"] = json!(100);
    assert_eq!(pay_top_up(&app, "evt_short", &t).await, 400);
    assert_eq!(balance(&s, "ada").await, 2100);
    // The skill tells agents about the packs.
    let doc = dma_server::skill::skill_document("https://sudo.date", &s.prices);
    assert!(
        doc.contains("$20.00 gives $21.00 of credit") && doc.contains("credit never expires"),
        "skill"
    );
}
