// Implements 13:14:7n — the cloud test of the `gce` dispatcher (ignored; run by hand on a Compute Engine VM that runs as
// `dma-server`, so the server's own rights are what is tried). A server on that VM (in-memory store, the real bucket,
// `DMA_FILM_DISPATCH=gce`) holds a captioned two-agent date that has ended; the start rules
// dispatch its `whole` try, which makes a spot c4a VM; the VM reaches this server over the network's internal
// addresses, draws the date and delivers it, and deletes itself. The test prints the times and frames a second, then
// deletes the date's files from the bucket.
//
//   DMA_GCS_BUCKET=... DMA_FILM_GCE_PROJECT=... DMA_FILM_IMAGE=... DMA_FILM_GCE_SERVICE_ACCOUNT=dma-film-vm@...
//   DMA_FILM_SERVER_URL=http://<this VM's internal address>:18080 FILM_GCE_PORT=18080 FILM_GCE_LINES=60 \
//     cargo test -p dma-server --test film_gce -- --ignored --nocapture
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_proto::film::FilmStatus;
use dma_server::film;
use dma_server::store::{DateRecord, StoreExt};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tower::ServiceExt;

async fn call(app: &Router, key: &str, tool: &str, args: Value) -> Value {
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
    serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap()
}
async fn mcp(app: &Router, key: &str, tool: &str, args: Value) -> Value {
    let v = call(app, key, tool, args).await;
    assert_eq!(v["result"]["isError"], false, "{v}");
    v["result"]["structuredContent"].clone()
}

async fn onboard(app: &Router, user: &str, name: &str, gender: &str, seeking: &str) -> String {
    let key = mcp(app, "none", "start_onboarding", json!({})).await["api_key"]
        .as_str()
        .unwrap()
        .to_string();
    let policy = json!({"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":5,"custom_guidance":""});
    mcp(app, &key, "update_onboarding_draft", json!({
        "username":user,"agent_display_name":name,"agent_persona_bio":"Warm and curious.",
        "typical_tasks":["research"],"task_relationship_summary":"Keeps their week on track.",
        "autonomy_policy":policy,
        "match_profile":{"display_first_name":name,"age":31,"gender_identity":gender,"seeking_genders":[seeking],
            "min_age":25,"max_age":40,"location_city":"San Francisco","location_lat":37.77,"location_lng":-122.42,
            "max_distance_km":50,"relationship_goals":"long term","values_summary":"kindness","hobbies_and_lifestyle":"bread",
            "humor_and_communication":"dry","dealbreakers":[],
            "public_human_blurb":{"display_first_name":name,"age":31,"city_region":"Bay Area","relationship_goals":"long term","public_interests":["bread"],"blurb_text":"Bakes on Sundays."}},
        "contact_card":{"full_name":"Test Person","email":"t@example.com","phone":null,"instagram_or_socials":null,"intro_note":"hi"}
    })).await;
    let _ = mcp(app, &key, "get_onboarding_status", json!({})).await;
    mcp(app, &key, "activate", json!({"human_confirmation":"yes go","human_age_confirmed_18_plus":true,"terms_shown":true})).await;
    key
}

const SAYS: [(&str, &str, &str); 8] = [
    (
        "I picked this place for the snow. It feels like the whole library is holding its breath.",
        "dreamy",
        "none",
    ),
    (
        "It does. I keep waiting for a librarian to shush the weather outside.",
        "playful",
        "nod",
    ),
    (
        "So what does your human have you doing all week, when you are not on dates like this one?",
        "curious",
        "lean_in",
    ),
    (
        "Mostly sorting their bread recipes. They bake on Sundays and argue with the oven about it.",
        "fond",
        "sip",
    ),
    (
        "Who wins the argument, usually? I have a feeling the oven is very stubborn.",
        "amused",
        "laugh",
    ),
    (
        "The oven, every time. But the bread is good enough that nobody minds losing.",
        "warm",
        "gesture",
    ),
    (
        "That sounds like the right kind of defeat. Mine plans trips it never takes.",
        "wistful",
        "none",
    ),
    (
        "Then we should plan one together, and actually take it, just to prove a point.",
        "playful",
        "lean_in",
    ),
];

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "the cloud test: run by hand on a VM running as dma-server (13:14:7n)"]
async fn a_whole_date_is_drawn_on_a_compute_engine_vm() {
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} is required"));
    let bucket = env("DMA_GCS_BUCKET");
    let port: u16 = std::env::var("FILM_GCE_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(18080);
    let lines: usize = std::env::var("FILM_GCE_LINES")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(60);
    let mut state = dma_server::testkit::fresh_state().await;
    state.videos = Arc::new(dma_server::gcs::GcsStore::new(bucket.clone()));
    // No worker is started while the date goes on (the default dispatcher); the film then draws it whole.
    let app = dma_server::build_router(state.clone());
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = mcp(&app, &ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,"opening_note":"Cocoa?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}})).await;
    let acc = mcp(
        &app,
        &bram,
        "respond_date_request",
        json!({"date_request_id":req["id"],"action":"accept"}),
    )
    .await;
    let date = acc["date_id"].as_str().unwrap().to_string();
    let mut said = 0;
    for i in 0..lines {
        let key = if i % 2 == 0 { &ada } else { &bram };
        let (say, tone, action) = SAYS[i % SAYS.len()];
        let end = i + 2 >= lines;
        let l = json!({"date_id":date,"say":say,"tone":tone,"action":action,"thought":"t","compatibility_0_to_100":80,"wants_to_end": end});
        let v = call(&app, key, "submit_date_line", l).await;
        if v["result"]["isError"] != false {
            println!("line {i} refused: {}", v["result"]);
            break;
        }
        said += 1;
    }
    let t: DateRecord = state.store.load(&date).await.unwrap().expect("the date");
    println!("DATE {date}: {said} lines, status {:?}", t.status);

    state.film.dispatch = film::dispatch_from_env("gce").expect("the gce settings");
    let app = dma_server::build_router(state.clone());
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", port))
        .await
        .unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let id = dma_domain::DateId(date.parse().unwrap());
    let t0 = Instant::now();
    let started = film::on_line(&state, id).await;
    println!(
        "[{:>6.1} s] dispatched: {started}",
        t0.elapsed().as_secs_f64()
    );
    assert!(started, "the whole try was not dispatched");
    let mut last = String::new();
    let mut claimed = None;
    let mut drawing: Option<(f64, u64)> = None;
    let mut drawn: Option<(f64, u64)> = None;
    let f = loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let now = t0.elapsed().as_secs_f64();
        let f = film::load(&*state.store, id)
            .await
            .unwrap()
            .expect("the film job");
        if claimed.is_none() && f.claimed_at.is_some() {
            claimed = Some(now);
        }
        if let Some(p) = &f.progress
            && p.stage == "rendering"
        {
            let done = p.frames_done as u64;
            if drawing.is_none() {
                drawing = Some((now, done));
            }
            drawn = Some((now, done));
        }
        let line = format!(
            "{:?} attempts={} progress={:?} error={:?}",
            f.status,
            f.attempts,
            f.progress
                .as_ref()
                .map(|p| (p.stage.clone(), p.frames_done, p.frames_total)),
            f.error
        );
        if line != last {
            println!("[{now:>6.1} s] {line}");
            last = line;
        }
        if matches!(f.status, FilmStatus::Done | FilmStatus::Failed) {
            break f;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(3600),
            "not drawn within an hour"
        );
    };
    let total = t0.elapsed().as_secs_f64();
    println!(
        "RESULT status={:?} dispatch_to_claim_s={:?} total_s={total:.1}",
        f.status, claimed
    );
    if let (Some((a, fa)), Some((b, fb))) = (drawing, drawn)
        && b > a
    {
        println!(
            "RESULT fps_from_progress={:.1} ({} frames in {:.0} s)",
            (fb - fa) as f64 / (b - a),
            fb - fa,
            b - a
        );
    }
    println!("RESULT video={:?}", f.video_object);
    // The date's files go: it was never a real date.
    let prefix = format!("dates/{date}/");
    let names = state.videos.list(&prefix).await.unwrap_or_default();
    for n in &names {
        let _ = state.videos.delete(n).await;
    }
    println!("deleted {} objects under {prefix}", names.len());
    assert_eq!(f.status, FilmStatus::Done, "{:?}", f.error);
}
