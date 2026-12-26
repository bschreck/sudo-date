// Implements 13:15:1, 13:15:1a, 13:15:1b, 13:15:1c, 13:15:1d, 13:15:5, 13:15:5a, 13:15:5d — asking up front whether
// a date is voiced and watched live, telling each side what to buy, one payment for both, and the stream's price
// stacked with the others. Tested as `paid_extras.rs` tests the other extras.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_server::purchases::Prices;
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use tower::ServiceExt;

const SECRET: &str = "whsec_fixture_only";
const LINE: &str = "I love how the light falls across these old shelves in the evening, and I keep wondering which of these books you would pick up first.";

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
async fn onboard(app: &Router, user: &str, name: &str, gender: &str, seeking: &str) -> String {
    let start = ok(mcp(app, "none", "start_onboarding", json!({})).await);
    let key = start["api_key"].as_str().unwrap().to_string();
    ok(mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":name,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":{"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""},
        "match_profile":{"display_first_name":name,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":name,"age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":"t@example.com","phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await);
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    ok(mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await);
    key
}
async fn state(film: bool) -> AppState {
    let mut s = dma_server::testkit::fresh_state().await;
    s.stripe_secret = Some(SECRET.into());
    s.prices = Prices::default();
    if film {
    }
    // 13:5:7a, 13:5:8j: nothing on credit here, so a wished extra waits for its payment as these tests pay it (the
    // optimistic path is tests/optimistic_extras.rs and tests/wallet.rs).
    s.optimistic_unpaid_dates = 0;
    s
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

#[tokio::test]
async fn both_humans_are_asked_up_front_and_one_payment_covers_both() {
    let s = state(true).await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    // 13:5:5a: both humans' first voiced dates already used, so voices are charged.
    dma_server::testkit::spend_free_voiced(&s, "ada").await;
    dma_server::testkit::spend_free_voiced(&s, "bram").await;
    // 13:5:6: these humans pay for their streams.
    dma_server::testkit::spend_free_stream(&s, "ada").await;
    dma_server::testkit::spend_free_stream(&s, "bram").await;
    // 13:15:1a: the requester's answers travel with the request, unseen by the other side.
    let req = ok(mcp(
        &app,
        &ada,
        "request_date",
        json!({"target_username":"bram","voiced":true,"live_stream":true}),
    )
    .await);
    let inbox = ok(mcp(&app, &bram, "list_date_requests", json!({})).await);
    assert!(
        !inbox.to_string().contains("live_stream"),
        "the requester's answers stay private: {inbox}"
    );
    let acc = ok(mcp(
        &app,
        &bram,
        "respond_date_request",
        json!({"date_request_id":req["id"],"action":"accept","voiced":false,"live_stream":true}),
    )
    .await);
    let date = acc["date_id"].as_str().unwrap().to_string();

    // 13:15:1b: the accepter is told in its answer.
    let x = &acc["extras"];
    assert_eq!(
        (
            x["voiced"]["you"].as_str(),
            x["voiced"]["partner"].as_str(),
            x["voiced"]["paid"].as_bool()
        ),
        (Some("no"), Some("yes"), Some(false))
    );
    assert_eq!(
        (
            x["live_stream"]["you"].as_str(),
            x["live_stream"]["partner"].as_str()
        ),
        (Some("yes"), Some("yes"))
    );
    let steps = acc["next_steps"]
        .as_str()
        .expect("next_steps for a wished extra");
    assert!(
        steps.contains("item live_stream") && steps.contains(&date) && steps.contains("$1.00"),
        "{steps}"
    );
    assert!(
        !steps.contains("voiced_date"),
        "Bram said no to voices: {steps}"
    );
    assert!(
        steps.contains("one payment"),
        "both want the stream: {steps}"
    );

    // The requester, in the date's views.
    let v = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":date})).await);
    let steps = v["next_steps"].as_str().unwrap();
    assert!(
        steps.contains("item voiced_date")
            && steps.contains("$2.99")
            && steps.contains("item live_stream"),
        "{steps}"
    );
    assert!(
        v["extras"]["live_stream"]["note"]
            .as_str()
            .unwrap()
            .contains("Their human wants it too"),
        "{v}"
    );
    assert_eq!(v["extras"]["voiced"]["partner"], "no");
    let w = ok(mcp(
        &app,
        &ada,
        "wait_for_my_turn",
        json!({"date_id":date,"max_wait_secs":1}),
    )
    .await);
    assert_eq!(w["extras"], v["extras"]);

    // Ada pays the stream: 1.00, once, for both.
    let p = ok(mcp(
        &app,
        &ada,
        "buy",
        json!({"item":"live_stream","date_id":date}),
    )
    .await);
    assert_eq!(
        (p["item"].as_str(), p["amount_cents"].as_i64()),
        (Some("live_stream"), Some(100))
    );
    assert_eq!(stripe_paid(&app, &p).await, 200);
    let paid = ok(mcp(
        &app,
        &ada,
        "get_purchase",
        json!({"purchase_id":p["purchase_id"]}),
    )
    .await);
    assert!(
        paid["note"]
            .as_str()
            .unwrap()
            .contains("watch the date live"),
        "{paid}"
    );
    for key in [&ada, &bram] {
        let v = ok(mcp(&app, key, "get_date_turn", json!({"date_id":date})).await);
        assert_eq!(v["extras"]["live_stream"]["paid"], true, "{v}");
        assert!(
            !v["next_steps"]
                .as_str()
                .unwrap_or("")
                .contains("live_stream"),
            "{v}"
        );
    }
    // Bram's buy of the same answers that it is already his, and charges nothing.
    let again = ok(mcp(
        &app,
        &bram,
        "buy",
        json!({"item":"live_stream","date_id":date}),
    )
    .await);
    assert_eq!(
        (again["already_paid"].as_bool(), again["item"].as_str()),
        (Some(true), Some("live_stream"))
    );
    assert!(
        again.get("purchase_id").is_none() && again.get("checkout_url").is_none(),
        "{again}"
    );

    // Voices: Ada's yes asked up front waited on the same top-up (13:5:8j), so that one payment voiced the date
    // too, taken from its credit; her buy and Bram's are free.
    let p = ok(mcp(
        &app,
        &ada,
        "buy",
        json!({"item":"voiced_date","date_id":date}),
    )
    .await);
    assert_eq!(p["already_paid"], true, "{p}");
    use dma_server::store::StoreExt;
    let human = s.store.load::<dma_server::store::DateRecord>(&date).await.unwrap().unwrap().humans[0];
    assert_eq!(dma_server::wallet::balance(&s, human).await.unwrap(), 1000 - 100 - 299);
    let again = ok(mcp(
        &app,
        &bram,
        "buy",
        json!({"item":"voiced_date","date_id":date}),
    )
    .await);
    assert_eq!(again["already_paid"], true, "{again}");
    let v = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":date})).await);
    assert!(v.get("next_steps").is_none(), "nothing left to buy: {v}");

    // 13:15:1c: a stream can no longer be bought once the date has ended.
    let ada2 = onboard(&app, "cleo", "Cleo", "woman", "man").await;
    let dan = onboard(&app, "dan", "Dan", "man", "woman").await;
    let req = ok(mcp(
        &app,
        &ada2,
        "request_date",
        json!({"target_username":"dan","live_stream":true}),
    )
    .await);
    let acc = ok(mcp(
        &app,
        &dan,
        "respond_date_request",
        json!({"date_request_id":req["id"],"action":"accept"}),
    )
    .await);
    assert_eq!(acc["extras"]["live_stream"]["you"], "not_asked");
    assert!(acc.get("next_steps").is_none(), "Dan was not asked: {acc}");
    let d2 = acc["date_id"].as_str().unwrap().to_string();
    for i in 0..2 {
        ok(mcp(
            &app,
            [&ada2, &dan][i],
            "submit_date_line",
            json!({"date_id":d2,"say":LINE,"tone":"warm","wants_to_end":true}),
        )
        .await);
    }
    let v = ok(mcp(&app, &ada2, "get_date_turn", json!({"date_id":d2})).await);
    assert_eq!(v["status"], "completed");
    assert!(
        v["extras"]["live_stream"]["note"]
            .as_str()
            .unwrap()
            .contains("no longer be bought"),
        "{v}"
    );
    // 13:17:4c: an ended date's next steps hold at most the week's share suggestion.
    assert!(v["next_steps"].as_str().is_none_or(|s| s.starts_with("If your human enjoyed this date")), "{v}");
    let e = err(mcp(
        &app,
        &ada2,
        "buy",
        json!({"item":"live_stream","date_id":d2}),
    )
    .await);
    assert!(e.contains("no longer be bought"), "{e}");
    // Someone else's date is not theirs to buy.
    let e = err(mcp(
        &app,
        &dan,
        "buy",
        json!({"item":"live_stream","date_id":date}),
    )
    .await);
    assert!(!e.contains("already"), "{e}");
}

#[tokio::test]
async fn the_stream_stacks_with_the_other_prices() {
    // 13:15:5: a 15-minute voiced date watched live is 2.99 + 10.00 + 1.00.
    let s = state(true).await;
    let app = build_router(s.clone());
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    // 13:5:5a: both humans' first voiced dates already used, so voices are charged.
    dma_server::testkit::spend_free_voiced(&s, "ada").await;
    dma_server::testkit::spend_free_voiced(&s, "bram").await;
    // 13:5:6: these humans pay for their streams.
    dma_server::testkit::spend_free_stream(&s, "ada").await;
    dma_server::testkit::spend_free_stream(&s, "bram").await;
    let req = ok(mcp(
        &app,
        &ada,
        "request_date",
        json!({"target_username":"bram","minutes":15,"voiced":true,"live_stream":true}),
    )
    .await);
    let acc = ok(mcp(
        &app,
        &bram,
        "respond_date_request",
        json!({"date_request_id":req["id"],"action":"accept"}),
    )
    .await);
    let date = acc["date_id"].as_str().unwrap();
    let v = ok(mcp(&app, &ada, "get_date_turn", json!({"date_id":date})).await);
    assert!(v["next_steps"].as_str().unwrap().contains("$12.99"), "{v}");
    // 13:5:8c: both in one buy, one payment.
    let both = ok(mcp(
        &app,
        &ada,
        "buy",
        json!({"items":["voiced_date","live_stream"],"date_id":date}),
    )
    .await);
    let (voiced, live) = (&both["purchases"][0], &both["purchases"][1]);
    assert_eq!(both["top_up"]["pay_cents"], 2000, "$13.99 owed: the $20 pack covers it: {both}");
    assert_eq!(
        (
            voiced["amount_cents"].as_i64(),
            live["amount_cents"].as_i64()
        ),
        (Some(1299), Some(100))
    );
    // The price is configuration.
    let mut p = Prices::default();
    assert_eq!(p.live_stream_cents, 100);
    p = Prices::from_vars(|k| (k == "DMA_PRICE_LIVE_STREAM_CENTS").then(|| "150".to_string()));
    assert_eq!(p.words(p.live_stream_cents), "$1.50");
}
