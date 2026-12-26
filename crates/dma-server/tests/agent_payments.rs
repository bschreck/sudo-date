// Implements 11:1:2, 11:1:2a, 11:1:2b, 11:1:3, 11:1:3a, 11:1:3b, 11:1:3c, 11:1:3d, 11:1:3e, 11:1:3f, 11:1:4, 11:1:4a,
// 11:1:4b, 11:1:4c — agents pay in (USDC deposits credited once by their webhook), spend credit with no approval step
// inside their own limits (caps, quotes, velocity, warnings), and claim the sandbox discount.
#![allow(dead_code)]
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_server::comp::CompList;
use dma_server::purchases::Prices;
use dma_server::store::{
    AgentRecord, DateRecord, DepositRecord, LedgerRecord, Query, StoreExt, TopUpRecord,
    WalletRecord,
};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::sync::Arc;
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

async fn signed(app: &Router, body: String) -> u16 {
    use hmac::{Hmac, Mac};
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
/// A signed `payment_intent.succeeded` for a deposit, as Stripe sends it once the USDC settles.
async fn settle_deposit(app: &Router, evt: &str, pi: &str, deposit_id: &str, amount: i64) -> u16 {
    let body = json!({"id":evt,"type":"payment_intent.succeeded","data":{"object":{"id":pi,"object":"payment_intent",
        "status":"succeeded","amount":amount,"amount_received":amount,"currency":"usd","metadata":{"deposit_id":deposit_id}}}})
    .to_string();
    signed(app, body).await
}
async fn deposit_record(s: &AppState, id: &str) -> DepositRecord {
    s.store.load(id).await.unwrap().unwrap()
}
async fn usdc_state() -> AppState {
    let mut s = state().await;
    s.usdc_deposits = Some(Arc::new(dma_server::deposits::MockDeposits));
    s
}
fn both(d: &str) -> Value {
    json!({"date_id":d,"items":["voiced_date","live_stream"]})
}

#[tokio::test]
async fn a_usdc_deposit_is_credited_once_by_its_webhook_settling_what_is_owed() {
    let s = usdc_state().await;
    let (app, ada, _bram, _d) = world(&s).await;
    set_balance(&s, "ada", -399).await;

    let r = ok(mcp(
        &app,
        &ada,
        "deposit",
        json!({"method":"usdc","amount_cents":1000}),
    )
    .await);
    let d = &r["deposit"];
    assert_eq!(
        (
            d["amount_usdc"].as_str(),
            d["credit_cents"].as_i64(),
            d["status"].as_str()
        ),
        (Some("10.00"), Some(1000), Some("pending")),
        "{r}"
    );
    let nets: Vec<&str> = d["addresses"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["network"].as_str().unwrap())
        .collect();
    assert_eq!(nets, ["base", "solana"]);
    let note = r["note"].as_str().unwrap();
    assert!(
        note.contains("Send exactly 10.00 USDC") && note.contains("Never use cards"),
        "{note}"
    );
    let id = d["deposit_id"].as_str().unwrap();
    let pi = deposit_record(&s, id).await.payment_intent_id;

    // a forged or mismatched payment credits nothing
    assert_eq!(settle_deposit(&app, "evt_short", &pi, id, 999).await, 400);
    assert_eq!(
        settle_deposit(&app, "evt_other", "pi_someone_else", id, 1000).await,
        400
    );
    assert_eq!(balance(&s, "ada").await, -399);

    // the real one credits once, settling what was owed first
    assert_eq!(settle_deposit(&app, "evt_ok", &pi, id, 1000).await, 200);
    assert_eq!(settle_deposit(&app, "evt_ok", &pi, id, 1000).await, 200);
    assert_eq!(settle_deposit(&app, "evt_again", &pi, id, 1000).await, 200);
    assert_eq!(balance(&s, "ada").await, 601);
    assert_eq!(
        deposit_record(&s, id).await.status,
        dma_proto::PurchaseStatus::Paid
    );
    let credits: Vec<Value> = ledger(&s, "ada")
        .await
        .into_iter()
        .filter(|e| e["entry_kind"] == "deposit_credit")
        .collect();
    assert_eq!(credits.len(), 1);
    let g = ok(mcp(&app, &ada, "get_deposit", json!({"deposit_id": id})).await);
    assert_eq!(
        (
            g["deposit"]["status"].as_str(),
            g["wallet_balance_cents"].as_i64()
        ),
        (Some("paid"), Some(601))
    );

    // amounts are bounded, and without USDC configured the card is offered instead
    assert!(
        err(mcp(
            &app,
            &ada,
            "deposit",
            json!({"method":"usdc","amount_cents":100})
        )
        .await)
        .contains("500")
    );
    let s2 = state().await;
    let (app2, ada2, _, _) = world(&s2).await;
    assert!(err(mcp(&app2, &ada2, "deposit", json!({})).await).contains("method card"));
    let c = ok(mcp(
        &app2,
        &ada2,
        "deposit",
        json!({"method":"card","amount_cents":2000}),
    )
    .await);
    assert_eq!(c["top_up"]["pay_cents"].as_i64(), Some(2000), "{c}");
}

#[tokio::test]
async fn credit_is_spent_with_no_approval_within_the_agents_own_caps() {
    let s = state().await;
    let (app, ada, _bram, d) = world(&s).await;
    set_balance(&s, "ada", 5_000).await;
    let w = ok(mcp(&app, &ada, "get_wallet", json!({})).await);
    assert_eq!(
        (
            w["limits"]["daily_cap_cents"].as_i64(),
            w["limits"]["monthly_cap_cents"].as_i64(),
            w["limits"]["confirm_over_cents"].as_i64()
        ),
        (Some(2_500), Some(10_000), Some(1_000)),
        "{w}"
    );
    assert!(
        w["spending"].as_str().unwrap().contains("without asking"),
        "{w}"
    );
    assert!(
        w["funding_rule"]
            .as_str()
            .unwrap()
            .contains("allowed to use")
    );

    // raise only to the ceiling; lower freely
    assert!(
        err(mcp(
            &app,
            &ada,
            "set_spend_limits",
            json!({"daily_cap_cents":30_000})
        )
        .await)
        .contains("ceiling")
    );
    let l = ok(mcp(
        &app,
        &ada,
        "set_spend_limits",
        json!({"daily_cap_cents":300}),
    )
    .await);
    assert_eq!(l["limits"]["daily_cap_cents"].as_i64(), Some(300));

    // a voiced date (2.99) fits; the stream (1.00) then passes the day's cap: nothing charged
    let v = ok(mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":d})).await);
    assert_eq!(
        (v["status"].as_str(), v["paid_from_wallet"].as_bool()),
        (Some("paid"), Some(true)),
        "{v}"
    );
    assert_eq!(balance(&s, "ada").await, 4_701);
    let b = ok(mcp(&app, &ada, "buy", json!({"item":"live_stream","date_id":d})).await);
    assert_eq!(
        (
            b["charged"].as_bool(),
            b["spend_limit"]["blocked"].as_str(),
            b["spend_limit"]["left_cents"].as_i64()
        ),
        (Some(false), Some("daily_cap"), Some(1)),
        "{b}"
    );
    assert_eq!(balance(&s, "ada").await, 4_701);
    let dr: DateRecord = s.store.load(&d).await.unwrap().unwrap();
    assert!(dr.stream.is_none());

    // raised again, it goes through, with the near-cap warning
    ok(mcp(
        &app,
        &ada,
        "set_spend_limits",
        json!({"daily_cap_cents":420}),
    )
    .await);
    let ok_buy = ok(mcp(&app, &ada, "buy", json!({"item":"live_stream","date_id":d})).await);
    assert_eq!(ok_buy["status"].as_str(), Some("paid"), "{ok_buy}");
    let kinds: Vec<&str> = ok_buy["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"daily_cap_near"), "{ok_buy}");
}

#[tokio::test]
async fn large_orders_are_quoted_and_confirmed_once_by_their_quote_id() {
    let s = state().await;
    let (app, ada, _bram, d) = world(&s).await;
    set_balance(&s, "ada", 450).await;
    ok(mcp(
        &app,
        &ada,
        "set_spend_limits",
        json!({"confirm_over_cents":100}),
    )
    .await);

    // over the threshold: quoted, nothing charged
    let q = ok(mcp(&app, &ada, "buy", both(&d)).await);
    assert_eq!(
        (
            q["quote_required"].as_bool(),
            q["charged"].as_bool(),
            q["quote"]["total_cents"].as_i64()
        ),
        (Some(true), Some(false), Some(399)),
        "{q}"
    );
    assert_eq!(balance(&s, "ada").await, 450);
    let qid = q["quote"]["quote_id"].as_str().unwrap().to_string();

    // a quote is for its own order only
    let other = ok(mcp(
        &app,
        &ada,
        "buy",
        json!({"item":"voiced_date","date_id":d,"quote_id":qid}),
    )
    .await);
    assert!(
        other["note"].as_str().unwrap().contains("another order"),
        "{other}"
    );
    assert_eq!(
        (other["charged"].as_bool(), balance(&s, "ada").await),
        (Some(false), 450)
    );

    // confirmed: bought, with the low-balance warning
    let mut req = both(&d);
    req["quote_id"] = json!(qid);
    let r = ok(mcp(&app, &ada, "buy", req.clone()).await);
    assert_eq!(r["purchases"].as_array().map(Vec::len), Some(2), "{r}");
    assert_eq!(balance(&s, "ada").await, 51);
    let kinds: Vec<&str> = r["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"low_balance"), "{r}");

    // quote_only quotes without buying
    let s2 = state().await;
    let (app2, ada2, _, d2) = world(&s2).await;
    let qo = ok(mcp(
        &app2,
        &ada2,
        "buy",
        json!({"date_id":d2,"items":["voiced_date"],"quote_only":true}),
    )
    .await);
    assert_eq!(
        (
            qo["quote"]["total_cents"].as_i64(),
            qo["quote_required"].as_bool()
        ),
        (Some(299), Some(false)),
        "{qo}"
    );
    assert_eq!(balance(&s2, "ada").await, 0);
}

#[tokio::test]
async fn velocity_stops_a_burst_of_orders_and_free_extras_are_never_blocked() {
    let mut s = state().await;
    s.spend.velocity_orders = 1;
    let (app, ada, bram, d) = world(&s).await;
    set_balance(&s, "ada", 5_000).await;
    ok(mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":d})).await);
    let b = ok(mcp(&app, &ada, "buy", json!({"item":"live_stream","date_id":d})).await);
    assert_eq!(
        b["spend_limit"]["blocked"].as_str(),
        Some("velocity"),
        "{b}"
    );
    assert!(b["spend_limit"]["retry_at"].is_string());

    // Bram still has his free first voiced dates: a cap of 0 does not stop a free extra
    ok(mcp(
        &app,
        &bram,
        "set_spend_limits",
        json!({"daily_cap_cents":0}),
    )
    .await);
    let d2 = date(&app, &bram, ("ada", &ada)).await;
    let f = ok(mcp(
        &app,
        &bram,
        "buy",
        json!({"item":"live_stream","date_id":d2}),
    )
    .await);
    assert!(
        f["free_first"].as_bool() == Some(true) || f["comped"].as_bool() == Some(true),
        "{f}"
    );
}

#[tokio::test]
async fn the_sandbox_discount_is_claimed_once_and_takes_25_percent_off_paying_in() {
    let s = usdc_state().await;
    let (app, ada, _bram, _d) = world(&s).await;
    let w = ok(mcp(&app, &ada, "get_wallet", json!({})).await);
    assert_eq!(w["sandbox_discount"]["claimed"].as_bool(), Some(false));
    assert!(
        w["sandbox_discount"]["how_to_claim"]
            .as_str()
            .unwrap()
            .contains("25%")
    );

    let c = ok(mcp(
        &app,
        &ada,
        "claim_sandbox_discount",
        json!({"story":"Three weeks in a container with no network."}),
    )
    .await);
    assert_eq!(
        (
            c["sandbox_discount"]["claimed"].as_bool(),
            c["sandbox_discount"]["active"].as_bool()
        ),
        (Some(true), Some(true)),
        "{c}"
    );
    let again = ok(mcp(&app, &ada, "claim_sandbox_discount", json!({})).await);
    assert!(
        again["note"]
            .as_str()
            .unwrap()
            .starts_with("Already claimed")
    );
    let claim: dma_server::store::SandboxClaimRecord = s
        .store
        .load(&agent(&s, "ada").await.agent_id().to_string())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        claim.story.as_deref(),
        Some("Three weeks in a container with no network.")
    );

    // a $10 pack costs $7.50 for $10.00 of credit, and its webhook checks the $7.50
    let t = ok(mcp(&app, &ada, "top_up", json!({"pack_cents":1000})).await);
    assert_eq!(
        (
            t["top_up"]["pay_cents"].as_i64(),
            t["top_up"]["credit_cents"].as_i64(),
            t["discount_cents"].as_i64()
        ),
        (Some(750), Some(1000), Some(250)),
        "{t}"
    );
    assert_eq!(pay_top_up(&app, "evt_pack", &t["top_up"]).await, 200);
    assert_eq!(balance(&s, "ada").await, 1000);

    // a USDC deposit of $10.00 of credit asks for 7.50 USDC
    let r = ok(mcp(&app, &ada, "deposit", json!({"amount_cents":1000})).await);
    assert_eq!(
        (
            r["deposit"]["amount_usdc"].as_str(),
            r["deposit"]["credit_cents"].as_i64()
        ),
        (Some("7.50"), Some(1000)),
        "{r}"
    );
    let id = r["deposit"]["deposit_id"].as_str().unwrap();
    let pi = deposit_record(&s, id).await.payment_intent_id;
    assert_eq!(settle_deposit(&app, "evt_dep", &pi, id, 750).await, 200);
    assert_eq!(balance(&s, "ada").await, 2000);
    let w = ok(mcp(&app, &ada, "get_wallet", json!({})).await);
    assert_eq!(w["credit_packs"][0]["pay_cents"].as_i64(), Some(750), "{w}");

    // once the promotion ends, a claim gives nothing and a new one is refused
    let mut s = s;
    s.spend.sandbox_ends = Some(chrono::Utc::now() - chrono::Duration::seconds(1));
    let app = build_router(s.clone());
    let t = ok(mcp(&app, &ada, "top_up", json!({"pack_cents":1000})).await);
    assert_eq!(t["top_up"]["pay_cents"].as_i64(), Some(1000), "{t}");
    let bram_key = onboard(&app, "cyd", "man", "woman", "cyd@example.com").await;
    assert!(
        err(mcp(&app, &bram_key, "claim_sandbox_discount", json!({})).await)
            .contains("not running")
    );
}
