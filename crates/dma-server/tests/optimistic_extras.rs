// Implements 13:5:7, 13:5:7a, 13:5:7b, 13:4:4b — voices and the live stream given at once, before payment: on from
// `buy` (or from the human's yes when the date is agreed), owed until paid, at most one unpaid date per human, settled
// by the wallet's hook; and a voiced date never shown captioned.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_proto::PurchaseStatus;
use dma_server::film;
use dma_server::purchases::{self, Prices};
use dma_server::render_queue::MemoryVideoStore;
use dma_server::store::{self, DateRecord, PurchaseRecord, StoreExt};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::sync::Arc;
use tower::ServiceExt;

mod film_kit;
use film_kit::*;

const SECRET: &str = "whsec_fixture_only";

async fn world() -> (AppState, Router) {
    let videos = Arc::new(MemoryVideoStore::default());
    let mut s = dma_server::testkit::fresh_state().await;
    s.stripe_secret = Some(SECRET.into());
    s.prices = Prices::default();
    s.worker_token = Some(WORKER.into());
    s.videos = videos.clone();
    s.film.dispatch = Arc::new(film::Poll);
    publish_art(&videos).await;
    let app = build_router(s.clone());
    (s, app)
}

/// Ada asks Bram, with the given answers to the two questions; both free first voiced dates are used, so voices are
/// charged. Returns (ada, bram, date id, the accept's answer).
async fn date_with(s: &AppState, app: &Router, ada: &str, bram: &str, wishes: Value) -> (String, Value) {
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let mut args = json!({"target_username":"bram","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}});
    for (k, v) in wishes.as_object().unwrap() {
        args[k] = v.clone();
    }
    let _ = s;
    let req = mcp(app, ada, "request_date", args).await;
    let acc = mcp(app, bram, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await;
    (acc["date_id"].as_str().unwrap().to_string(), acc)
}

async fn pair(s: &AppState, app: &Router) -> (String, String) {
    let ada = onboard(app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(app, "bram", "Bram", "man", "woman").await;
    dma_server::testkit::spend_free_voiced(s, "ada").await;
    dma_server::testkit::spend_free_voiced(s, "bram").await;
    dma_server::testkit::spend_free_stream(s, "ada").await;
    dma_server::testkit::spend_free_stream(s, "bram").await;
    (ada, bram)
}

async fn settle_start_rules() {
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
}

async fn date(s: &AppState, d: &str) -> DateRecord {
    s.store.load::<DateRecord>(d).await.unwrap().unwrap()
}

async fn purchase(s: &AppState, id: &Value) -> PurchaseRecord {
    s.store.load::<PurchaseRecord>(id.as_str().unwrap()).await.unwrap().unwrap()
}

async fn webhook(app: &Router, p: &Value) -> Value {
    use hmac::{Hmac, Mac};
    // 13:5:8d: an owed extra is paid through the top-up its answer carries.
    let session = dma_server::testkit::checkout_of(p).as_str().unwrap().rsplit('/').next().unwrap();
    let (amount, metadata) = dma_server::testkit::paid_by(p);
    let body = json!({"id":format!("evt_{session}"),"type":"checkout.session.completed","data":{"object":{"id":session,"mode":"payment",
        "payment_status":"paid","amount_total":amount,"currency":"usd","metadata":metadata}}})
    .to_string();
    let ts = chrono::Utc::now().timestamp();
    let mut mac = <Hmac<sha2::Sha256> as Mac>::new_from_slice(SECRET.as_bytes()).unwrap();
    mac.update(format!("{ts}.{body}").as_bytes());
    let sig = format!("t={ts},v1={}", hex::encode(mac.finalize().into_bytes()));
    let res = app
        .clone()
        .oneshot(
            Request::post("/api/v1/webhooks/stripe")
                .header("stripe-signature", sig)
                .header("content-type", "application/json")
                .body(Body::from(body))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap()
}

#[tokio::test]
async fn buying_voices_voices_the_date_before_any_payment() {
    let (s, app) = world().await;
    let (ada, bram) = pair(&s, &app).await;
    let (d, _) = date_with(&s, &app, &ada, &bram, json!({})).await;
    let p = mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":d})).await;
    // 13:5:8c: taken from the empty wallet below zero, so given on credit.
    assert_eq!((p["status"].as_str(), p["paid_from_wallet"].as_bool()), (Some("paid"), Some(true)), "{p}");
    assert_eq!(p["optimistic"], true, "{p}");
    assert!(p["note"].as_str().unwrap().starts_with("Given now"), "{p}");
    assert!(date(&s, &d).await.narrated, "voiced at once, before the webhook");
    mcp(&app, &ada, "submit_date_line", line(&d, "Hello! The snow is lovely tonight, and the fire is warm.", false)).await;
    settle_start_rules().await;
    assert!(film_job(&s, &d).await.voiced, "the film job is made voiced");
    // What the human owes, until paid.
    let human = date(&s, &d).await.humans[0];
    assert_eq!(purchases::owed(&s, human).await.unwrap().len(), 1);
    let out = webhook(&app, &p).await;
    assert!(out.get("start_film").is_none(), "nothing is unlocked again: {out}");
    let settled = purchase(&s, &p["purchase_id"]).await;
    assert!(settled.status == PurchaseStatus::Paid && settled.settled_at.is_some());
    assert!(purchases::owed(&s, human).await.unwrap().is_empty());
    // The other side's buy finds it already on.
    let again = mcp(&app, &bram, "buy", json!({"item":"voiced_date","date_id":d})).await;
    assert_eq!(again["already_paid"], true);
}

#[tokio::test]
async fn buying_the_stream_starts_it_at_once() {
    let (s, app) = world().await;
    let (ada, bram) = pair(&s, &app).await;
    let (d, _) = date_with(&s, &app, &ada, &bram, json!({})).await;
    mcp(&app, &ada, "submit_date_line", line(&d, "Hello! The snow is lovely tonight, and the fire is warm.", false)).await;
    settle_start_rules().await;
    let p = mcp(&app, &ada, "buy", json!({"item":"live_stream","date_id":d})).await;
    assert_eq!(p["optimistic"], true, "{p}");
    assert!(date(&s, &d).await.stream.is_some(), "streamed before payment");
    settle_start_rules().await;
    assert_eq!(film_job(&s, &d).await.kind.as_deref(), Some(film::STAY), "drawing starts at once");
}

#[tokio::test]
async fn a_second_date_on_credit_waits_for_its_payment_until_the_first_is_paid() {
    let (s, app) = world().await;
    let (ada, bram) = pair(&s, &app).await;
    let (d1, _) = date_with(&s, &app, &ada, &bram, json!({})).await;
    let p1 = mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":d1})).await;
    assert_eq!(p1["optimistic"], true);
    // A stream for the same date is the same date on credit.
    let st = mcp(&app, &ada, "buy", json!({"item":"live_stream","date_id":d1})).await;
    assert_eq!(st["optimistic"], true, "{st}");
    // End the first date so a second can be asked for.
    mcp(&app, &ada, "submit_date_line", line(&d1, "Hello! It was lovely, but I have to go now.", true)).await;
    mcp(&app, &bram, "submit_date_line", line(&d1, "Of course. Goodnight, and thank you.", true)).await;
    let (d2, _) = date_with(&s, &app, &ada, &bram, json!({})).await;
    assert_ne!(d1, d2);
    let p2 = mcp(&app, &ada, "buy", json!({"item":"voiced_date","date_id":d2})).await;
    // 13:5:8j: past the limit, it waits for its payment, on the same one top-up.
    assert_eq!((p2["status"].as_str(), p2.get("optimistic")), (Some("pending"), None), "{p2}");
    assert!(p2["note"].as_str().unwrap().starts_with("Waiting for its payment"), "{p2}");
    assert!(!date(&s, &d2).await.narrated, "not on until paid");
    // The top-up settles the first date's two (13:5:8d, through tx_settle); the limit is then free again for a third
    // purchase, the second date's stream.
    let id: dma_domain::PurchaseId = p1["purchase_id"].as_str().unwrap().parse().unwrap();
    let sid: dma_domain::PurchaseId = st["purchase_id"].as_str().unwrap().parse().unwrap();
    assert_eq!(p2["top_up"]["top_up_id"], st["top_up"]["top_up_id"], "one debt, one link");
    webhook(&app, &st).await;
    for x in [id, sid] {
        assert!(s.store.load::<PurchaseRecord>(&x.to_string()).await.unwrap().unwrap().settled_at.is_some());
    }
    // The second date's voices, waiting on it, are taken from the credit and on.
    assert_eq!(purchase(&s, &p2["purchase_id"]).await.status, PurchaseStatus::Paid);
    assert!(date(&s, &d2).await.narrated, "on once paid");
    let again = store::transact(&*s.store, dma_server::txn!(tx => { purchases::tx_settle(tx, id).await })).await.unwrap();
    assert!(!again, "settled once");
    let p3 = mcp(&app, &ada, "buy", json!({"item":"live_stream","date_id":d2})).await;
    // The $10 pack, less the first date's $3.99 and the second's $2.99, left $3.02, so the stream is paid from it.
    assert_eq!((p3["status"].as_str(), p3["paid_from_wallet"].as_bool(), p3.get("optimistic")), (Some("paid"), Some(true), None), "{p3}");
}

#[tokio::test]
async fn a_yes_when_the_date_is_agreed_voices_it_from_its_first_line() {
    let (s, app) = world().await;
    let (ada, bram) = pair(&s, &app).await;
    let (d, acc) = date_with(&s, &app, &ada, &bram, json!({"voiced":true})).await;
    assert!(date(&s, &d).await.narrated, "voiced as the date is agreed, with no buy");
    assert!(acc.get("bought").is_none(), "the accepter bought nothing: {acc}");
    let view = mcp(&app, &ada, "get_date_turn", json!({"date_id":d})).await;
    let mine = &view["extras"]["voiced"]["purchase"];
    assert_eq!(mine["optimistic"], true, "{view}");
    // 13:5:8c: the one link that settles it is the top-up's.
    assert!(mine["top_up"]["checkout_url"].as_str().unwrap().starts_with("https://checkout.stripe.com/"), "{view}");
    mcp(&app, &ada, "submit_date_line", line(&d, "Hello! The snow is lovely tonight, and the fire is warm.", false)).await;
    settle_start_rules().await;
    assert!(film_job(&s, &d).await.voiced);
    // 13:4:4b: until the voiced video exists, both agents are told it is on its way with voices.
    for k in [&ada, &bram] {
        let v = mcp(&app, k, "get_date_video", json!({"date_id":d})).await;
        assert!(v["note"].as_str().unwrap().contains("with voices, is on its way"), "{v}");
    }
}

#[tokio::test]
async fn the_accepters_yes_buys_it_too() {
    let (s, app) = world().await;
    let (ada, bram) = pair(&s, &app).await;
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = mcp(&app, &ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}})).await;
    let acc = mcp(&app, &bram, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept","voiced":true,"live_stream":true})).await;
    let d = acc["date_id"].as_str().unwrap();
    // 13:5:8c: the accepter's two yeses are one order, one payment.
    assert_eq!(acc["bought"].as_array().map(Vec::len), Some(1), "{acc}");
    assert_eq!(acc["bought"][0]["purchases"].as_array().map(Vec::len), Some(2), "{acc}");
    assert!(acc["bought"][0]["top_up"]["checkout_url"].is_string(), "{acc}");
    let t = date(&s, d).await;
    assert!(t.narrated && t.stream.is_some());
}
