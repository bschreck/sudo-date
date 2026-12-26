// Implements 13:4:4, 13:14:5n, 13:14:5o — voices bought for a date the film renderer is already drawing: bought
// before the first line the job is made voiced; bought during the date the captioned try is over, its runs dropped and
// the next try voiced; bought after a captioned delivery the date is drawn again voiced; a captioned try of a voiced
// date never delivers; and a voiced date whose voicing fails for good is drawn captioned, its purchase refunded and
// both agents told.
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_proto::film::{FilmRun, FilmStatus};
use dma_server::film;
use dma_server::purchases::Prices;
use dma_server::render_queue::MemoryVideoStore;
use dma_server::store::{DateRecord, FilmJobRecord, PurchaseRecord, StoreExt};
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
    // A poll worker: the start rules mark the job ready and the worker token claims it (13:14:5k).
    s.film.dispatch = Arc::new(film::Poll);
    publish_art(&videos).await;
    let app = build_router(s.clone());
    (s, app)
}

/// Ada and Bram on a date neither has bought voices for yet; both free first voiced dates used, so voices are
/// charged through checkout: (ada, bram, date id).
async fn date(s: &AppState, app: &Router) -> (String, String, String) {
    let ada = onboard(app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(app, "bram", "Bram", "man", "woman").await;
    dma_server::testkit::spend_free_voiced(s, "ada").await;
    dma_server::testkit::spend_free_voiced(s, "bram").await;
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = mcp(app, &ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}})).await;
    let acc = mcp(
        app,
        &bram,
        "respond_date_request",
        json!({"date_request_id":req["id"],"action":"accept"}),
    )
    .await;
    (ada, bram, acc["date_id"].as_str().unwrap().to_string())
}

/// Says a line, then lets the start rules it runs in the background finish (13:14:5k).
async fn say(app: &Router, key: &str, date: &str, text: &str, end: bool) {
    mcp(app, key, "submit_date_line", line(date, text, end)).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
}

/// Buys voices for the date and has the provider's signed webhook say it is paid; returns the purchase.
async fn buy_voiced(app: &Router, key: &str, date: &str) -> Value {
    use hmac::{Hmac, Mac};
    let p = mcp(app, key, "buy", json!({"item":"voiced_date","date_id":date})).await;
    // 13:5:8c: taken from the wallet at once; the webhook pays the top-up that settles it.
    let session = dma_server::testkit::checkout_of(&p).as_str().unwrap().rsplit('/').next().unwrap();
    let (amount, metadata) = dma_server::testkit::paid_by(&p);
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
    let st = res.status().as_u16();
    let b = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    assert_eq!(st, 200, "{}", String::from_utf8_lossy(&b));
    p
}

/// A poll worker's claim: the work it is given.
async fn claim(app: &Router) -> Value {
    for _ in 0..100 {
        let (st, w) = call(app, "POST", "/api/v1/worker/film/claim", WORKER, Value::Null).await;
        if st == 200 {
            return w;
        }
        assert_eq!(st, 204, "{w}");
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("no try to claim");
}

/// The film job once the start rules, which a payment runs in the background, have marked it ready.
async fn until_ready(s: &AppState, date: &str) -> dma_proto::film::FilmJob {
    for _ in 0..100 {
        let j = film_job(s, date).await;
        if j.kind.is_some() {
            return j;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the film job was not started");
}

async fn record(s: &AppState, date: &str) -> FilmJobRecord {
    s.store.load::<FilmJobRecord>(date).await.unwrap().expect("a film job")
}

/// A captioned run kept by a try, as `POST .../runs` keeps one (13:14:5i).
async fn keep_captioned_run(s: &AppState, date: &str) {
    let mut j = record(s, date).await;
    j.job.runs.push(FilmRun {
        key: "c0ffee0000000000".into(),
        first: 0,
        frames: 120,
        lines: 1,
        lines_hash: "0000000000000000".into(),
    });
    s.store.save(&j).await.unwrap();
}

#[tokio::test]
async fn voices_paid_before_the_first_line_make_the_film_job_voiced() {
    let (s, app) = world().await;
    let (ada, bram, d) = date(&s, &app).await;
    buy_voiced(&app, &ada, &d).await;
    assert!(film::load(&*s.store, d.parse().unwrap()).await.unwrap().is_none(), "no job before the first line");
    say(&app, &ada, &d, "Hello! The snow is lovely tonight, and the fire makes the library warm.", false).await;
    let j = film_job(&s, &d).await;
    assert!(j.voiced, "the job is made voiced at the first line");
    say(&app, &bram, &d, "It is. I keep watching it fall past the shelves while my tea goes cold.", true).await;
    let w = claim(&app).await;
    assert_eq!(w["voiced"], true, "{w}");
}

#[tokio::test]
async fn voices_paid_during_the_date_end_the_captioned_try_and_redraw_from_the_first_line() {
    let (s, app) = world().await;
    let (ada, bram, d) = date(&s, &app).await;
    say(&app, &ada, &d, "Hello! The snow is lovely tonight, and the fire makes the library warm.", false).await;
    assert!(!film_job(&s, &d).await.voiced, "made captioned at the first line");
    // A captioned try is under way (a stream's `stay`, as Theo's date had) and has kept a run.
    say(&app, &bram, &d, "It is. I keep watching it fall past the shelves while my tea goes cold.", true).await;
    let w = claim(&app).await;
    assert_eq!(w["voiced"], false);
    let attempt = w["attempt"].as_u64().unwrap();
    keep_captioned_run(&s, &d).await;

    buy_voiced(&app, &ada, &d).await;

    let j = until_ready(&s, &d).await;
    assert!(j.voiced, "the purchase voices the job");
    assert!(j.runs.is_empty(), "the captioned runs are dropped");
    assert_eq!(j.status, FilmStatus::Queued, "queued again");
    assert_eq!(j.kind.as_deref(), Some(film::STAY), "and started at once by the purchase");
    // The captioned try is over: it can neither wait for lines nor deliver.
    let (st, _) = call(&app, "POST", &format!("/api/v1/worker/film/{d}/lines/wait?attempt={attempt}&have=2&wait=0"), WORKER, Value::Null).await;
    assert_eq!(st, 409);
    let (st, _) = call(&app, "POST", &format!("/api/v1/worker/film/{d}/finished?attempt={attempt}"), WORKER, json!({"size":4096})).await;
    assert_eq!(st, 409);
    // The next try draws the whole date voiced from its first line.
    let w = claim(&app).await;
    assert_eq!(w["voiced"], true, "{w}");
    assert_eq!(w["runs"], json!([]), "{w}");
    assert_eq!(w["lines"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn voices_paid_after_a_captioned_delivery_draw_the_date_again_voiced() {
    let (s, app) = world().await;
    let (ada, bram, d) = date(&s, &app).await;
    say(&app, &ada, &d, "Hello! The snow is lovely tonight, and the fire makes the library warm.", false).await;
    say(&app, &bram, &d, "It is. I keep watching it fall past the shelves while my tea goes cold.", true).await;
    // As if the captioned video was delivered.
    let mut j = record(&s, &d).await;
    j.job.status = FilmStatus::Done;
    j.job.video_object = Some(format!("dates/{d}/date.mp4"));
    s.store.save(&j).await.unwrap();
    keep_captioned_run(&s, &d).await;

    buy_voiced(&app, &ada, &d).await;

    let j = until_ready(&s, &d).await;
    assert!(j.voiced && j.status == FilmStatus::Queued && j.runs.is_empty(), "started again voiced: {j:?}");
    let w = claim(&app).await;
    assert_eq!(w["voiced"], true);
}

#[tokio::test]
async fn a_captioned_try_of_a_voiced_date_cannot_deliver() {
    let (s, app) = world().await;
    let (ada, bram, d) = date(&s, &app).await;
    say(&app, &ada, &d, "Hello! The snow is lovely tonight, and the fire makes the library warm.", false).await;
    say(&app, &bram, &d, "It is. I keep watching it fall past the shelves while my tea goes cold.", true).await;
    let w = claim(&app).await;
    let attempt = w["attempt"].as_u64().unwrap();
    // A date marked voiced by a path that left the job captioned (a job made before 13:14:5n).
    let mut t = s.store.load::<DateRecord>(&d).await.unwrap().unwrap();
    t.narrated = true;
    s.store.save(&t).await.unwrap();
    let (st, v) = call(&app, "POST", &format!("/api/v1/worker/film/{d}/finished?attempt={attempt}"), WORKER, json!({"size":4096})).await;
    assert_eq!(st, 409, "{v}");
    let j = film_job(&s, &d).await;
    assert!(j.voiced && j.status == FilmStatus::Queued, "{j:?}");
    assert_eq!(claim(&app).await["voiced"], true);
}

#[tokio::test]
async fn the_start_rules_voice_a_captioned_job_of_a_voiced_date() {
    let (s, app) = world().await;
    let (ada, bram, d) = date(&s, &app).await;
    say(&app, &ada, &d, "Hello! The snow is lovely tonight, and the fire makes the library warm.", false).await;
    let mut t = s.store.load::<DateRecord>(&d).await.unwrap().unwrap();
    t.narrated = true;
    s.store.save(&t).await.unwrap();
    say(&app, &bram, &d, "It is. I keep watching it fall past the shelves while my tea goes cold.", true).await;
    assert!(film_job(&s, &d).await.voiced, "the next line's start rules voice it");
    assert_eq!(claim(&app).await["voiced"], true);
}

#[tokio::test]
async fn voicing_that_fails_for_good_is_drawn_captioned_refunded_and_told() {
    let (s, app) = world().await;
    let (ada, bram, d) = date(&s, &app).await;
    let p = buy_voiced(&app, &ada, &d).await;
    say(&app, &ada, &d, "Hello! The snow is lovely tonight, and the fire makes the library warm.", false).await;
    say(&app, &bram, &d, "It is. I keep watching it fall past the shelves while my tea goes cold.", true).await;
    for _ in 0..3 {
        let w = claim(&app).await;
        assert_eq!(w["voiced"], true);
        let a = w["attempt"].as_u64().unwrap();
        let (st, v) = call(&app, "POST", &format!("/api/v1/worker/film/{d}/fail?attempt={a}"), WORKER, json!({"error":"ElevenLabs HTTP 500"})).await;
        assert_eq!(st, 200, "{v}");
    }
    let t = s.store.load::<DateRecord>(&d).await.unwrap().unwrap();
    assert!(t.voice_failed.is_some(), "the reason is kept");
    let j = film_job(&s, &d).await;
    assert!(!j.voiced && j.status == FilmStatus::Queued && j.failures == 0, "drawn captioned: {j:?}");
    assert_eq!(claim(&app).await["voiced"], false);
    let pid = p["purchase_id"].as_str().unwrap();
    let pr = s.store.load::<PurchaseRecord>(pid).await.unwrap().unwrap();
    assert!(pr.refunded_at.is_some(), "the voiced purchase is refunded");
    for key in [&ada, &bram] {
        let v = mcp(&app, key, "get_date_video", json!({"date_id":d})).await;
        let note = v["note"].as_str().unwrap();
        assert!(note.contains("Voicing this date failed") && note.contains("refunded"), "{note}");
    }
    // A refunded voiced date is not voiced again by the start rules.
    film::on_line(&s, d.parse().unwrap()).await;
    assert!(!film_job(&s, &d).await.voiced);
}

#[tokio::test]
async fn a_free_voiced_date_whose_voicing_fails_gives_back_that_one_of_the_five() {
    use dma_server::store::{AgentRecord, FreeVoicedRecord};
    let (s, app) = world().await;
    let (ada, bram, d) = date(&s, &app).await;
    let p = buy_voiced(&app, &ada, &d).await;
    // As if this was the fifth of Ada's free voiced dates (13:5:5a): every claim used 5 times, this one among them.
    let pid: dma_domain::PurchaseId = p["purchase_id"].as_str().unwrap().parse().unwrap();
    let mut pr = s.store.load::<PurchaseRecord>(&pid.to_string()).await.unwrap().unwrap();
    pr.purchase.free_first = true;
    s.store.save(&pr).await.unwrap();
    let a: Vec<AgentRecord> = s.store.find(dma_server::store::Query::of::<AgentRecord>().eq("username", "ada")).await.unwrap();
    let claims = dma_server::free_first::claims(&s, a[0].human).await.unwrap();
    for c in &claims {
        let mut r = s.store.load::<FreeVoicedRecord>(&c.hash).await.unwrap().unwrap();
        r.purchase_ids.push(pid);
        s.store.save(&r).await.unwrap();
    }
    say(&app, &ada, &d, "Hello! The snow is lovely tonight, and the fire makes the library warm.", false).await;
    say(&app, &bram, &d, "It is. I keep watching it fall past the shelves while my tea goes cold.", true).await;
    for _ in 0..3 {
        let a = claim(&app).await["attempt"].as_u64().unwrap();
        call(&app, "POST", &format!("/api/v1/worker/film/{d}/fail?attempt={a}"), WORKER, json!({"error":"ElevenLabs HTTP 500"})).await;
    }
    for c in &claims {
        let r = s.store.load::<FreeVoicedRecord>(&c.hash).await.unwrap().expect("the other four are still used");
        assert_eq!(r.uses, dma_server::free_first::FREE_VOICED - 1, "only this one is given back");
        assert!(!r.purchase_ids.contains(&pid));
    }
}
