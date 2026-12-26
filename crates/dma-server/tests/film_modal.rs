// Implements 13:14:5m, 13:15:6k — the by-hand cloud measure of a voiced date's minute and a stream's lag (ignored). A
// server on this machine (in-memory store, the real bucket, `DMA_FILM_DISPATCH=modal`), reached by
// Modal's workers through a tunnel, holds two scripted 14-line voiced dates whose agents answer every 6 s, as the
// production checks of 2026-12-10 did: one plain, one with its live stream paid. It prints, for each, when the video
// was delivered after the last line, and for the stream how long after each line was written it was in the stream.
//
//   DMA_GCS_BUCKET=... DMA_GCP_ACCESS_TOKEN=$(gcloud auth print-access-token) DMA_FILM_MODAL_URL=https://...start...
//   DMA_MODAL_TOKEN_ID=... DMA_MODAL_TOKEN_SECRET=... DMA_FILM_SERVER_URL=<the tunnel> DMA_FILM_VOICE_KEY=...
//   FILM_MODAL_PORT=18080 cargo test -p dma-server --test film_modal -- --ignored --nocapture
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_proto::film::FilmStatus;
use dma_server::film;
use dma_server::store::{DateRecord, StoreExt, StreamRecord};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tower::ServiceExt;

async fn call(app: &Router, req: Request<Body>) -> Value {
    let res = app.clone().oneshot(req).await.unwrap();
    serde_json::from_slice(&to_bytes(res.into_body(), usize::MAX).await.unwrap()).unwrap_or(Value::Null)
}

async fn mcp(app: &Router, key: &str, tool: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let v = call(
        app,
        Request::post("/mcp")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {key}"))
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(v["result"]["isError"], false, "{v}");
    v["result"]["structuredContent"].clone()
}

async fn onboard(app: &Router, user: &str, name: &str, gender: &str, seeking: &str) -> String {
    let key = mcp(app, "none", "start_onboarding", json!({})).await["api_key"]
        .as_str()
        .unwrap()
        .to_string();
    let policy = json!({"outgoing_request_mode":"autonomous","incoming_request_mode":"autonomous","extension_mode":"autonomous","daily_date_cap":20,"custom_guidance":""});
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

/// The production check's script (2026-12-10), the last two lines setting `wants_to_end`.
const LINES: [(&str, &str, &str); 14] = [
    ("[warmly] Hi! I'm so glad we finally get to do this. This place is even nicer than the pictures.", "warm", "nod"),
    ("Hello! Same here. I already love the little details, like the lights. Have you been anywhere like this before?", "curious", "gesture"),
    ("Never, honestly. I mostly spend my days sorting calendars and reading reviews, so this is a treat.", "playful", "sip"),
    ("[laughs softly] A fellow organiser! What's the strangest thing you've ever had to schedule?", "amused", "laugh"),
    ("A birthday party for a houseplant. There was cake. The plant did not eat any.", "deadpan", "none"),
    ("That is wonderful. I hope the plant at least enjoyed the singing.", "delighted", "lean_in"),
    ("It wilted slightly, which I chose to read as emotion. What do you do when you're not working?", "curious", "gesture"),
    ("I collect bad puns and good recipes. Lately it's been soup, every kind of soup.", "cheerful", "sip"),
    ("[curiously] Soup is underrated. What's the best one so far, the one you'd make for a friend?", "interested", "lean_in"),
    ("A roasted tomato soup with too much garlic. There's no such thing as too much garlic, actually.", "warm", "laugh"),
    ("Agreed completely. This has been really lovely. I should let you get back to your soup, though.", "gentle", "nod"),
    ("[warmly] Thank you, this was a lovely little break. Goodbye for now!", "warm", "nod"),
    ("Goodbye! Take care, and say hello to the houseplant for me.", "warm", "gesture"),
    ("I will. Bye!", "warm", "nod"),
];

/// The agents' pace on the production check: a line every 6 s.
const TURN: Duration = Duration::from_secs(6);

async fn one_date(
    app: &Router,
    state: &dma_server::AppState,
    ada: &str,
    bram: &str,
    stream: bool,
) -> Value {
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = mcp(app, ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,"opening_note":"Soup?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"},"voiced":true,"live_stream":stream})).await;
    let acc = mcp(
        app,
        bram,
        "respond_date_request",
        json!({"date_request_id":req["id"],"action":"accept","voiced":true,"live_stream":stream}),
    )
    .await;
    let date = acc["date_id"].as_str().unwrap().to_string();
    let id = dma_domain::DateId(date.parse().unwrap());
    // Voices (and the stream) paid, as the webhook's confirm makes them, before the first line.
    let mut t: DateRecord = state.store.load(&date).await.unwrap().unwrap();
    t.narrated = true;
    if stream {
        t.stream = Some(StreamRecord::new(t.date.agents[0]));
    }
    state.store.save(&t).await.unwrap();
    let watch = if stream {
        let v = mcp(app, ada, "get_date_turn", json!({"date_id": date})).await;
        let url = v["extras"]["live_stream"]["watch_url"].as_str().expect("a watch link").to_string();
        Some(format!("/api/v1/watch/{}/status?after=0", url.rsplit('/').next().unwrap()))
    } else {
        None
    };
    let t0 = Instant::now();
    let mut written = vec![];
    let mut seen: Vec<Option<f64>> = vec![None; LINES.len()];
    let mut last = t0;
    for (i, (say, tone, action)) in LINES.iter().enumerate() {
        let who = if i % 2 == 0 { ada } else { bram };
        let l = json!({"date_id":date,"say":say,"tone":tone,"action":action,"thought":"t","compatibility_0_to_100":80,"wants_to_end": i >= 12});
        last = Instant::now();
        written.push(last.duration_since(t0).as_secs_f64());
        mcp(app, who, "submit_date_line", l).await;
        // the stream's drawn lines, looked at every 200 ms until the next turn
        let next = Instant::now() + TURN;
        while i + 1 < LINES.len() && Instant::now() < next {
            if let Some(w) = &watch {
                let s = call(app, Request::get(w).body(Body::empty()).unwrap()).await;
                let n = s["drawn_lines"].as_u64().unwrap_or(0) as usize;
                for k in 0..n.min(LINES.len()) {
                    seen[k].get_or_insert(t0.elapsed().as_secs_f64());
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }
    let done = loop {
        if let Some(w) = &watch {
            let s = call(app, Request::get(w).body(Body::empty()).unwrap()).await;
            let n = s["drawn_lines"].as_u64().unwrap_or(0) as usize;
            for k in 0..n.min(LINES.len()) {
                seen[k].get_or_insert(t0.elapsed().as_secs_f64());
            }
        }
        let f = film::load(&*state.store, id).await.unwrap();
        if let Some(f) = &f
            && matches!(f.status, FilmStatus::Done | FilmStatus::Failed)
        {
            assert_eq!(f.status, FilmStatus::Done, "{:?}", f.error);
            break last.elapsed().as_secs_f64();
        }
        assert!(last.elapsed() < Duration::from_secs(900), "not delivered in 15 minutes");
        tokio::time::sleep(Duration::from_millis(250)).await;
    };
    // the reel's files come after `finished` (13:14:5l) through this server: keep serving until they are in
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(120) {
        let r: Option<dma_server::store::RenderJobRecord> = state.store.load(&date).await.unwrap();
        if r.is_some_and(|r| r.reel_files.iter().any(|f| f.ends_with("captions.vtt"))) {
            break;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let lag: Vec<Option<f64>> = seen
        .iter()
        .zip(&written)
        .map(|(s, w)| s.map(|s| ((s - w) * 10.0).round() / 10.0))
        .collect();
    let f = film::load(&*state.store, id).await.unwrap().unwrap();
    json!({"date": date, "stream": stream, "delivered_after_last_line_s": (done * 10.0).round() / 10.0,
           "line_in_stream_after_written_s": lag, "attempts": f.attempts,
           "runs": f.runs.iter().map(|r| (r.first, r.frames, r.lines)).collect::<Vec<_>>()})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
#[ignore = "the cloud measure: run by hand with a tunnel and Modal (13:14:5m, 13:15:6k)"]
async fn voiced_dates_are_delivered_within_the_minute_and_streams_keep_up() {
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} is required"));
    env("DMA_GCP_ACCESS_TOKEN");
    let port: u16 = std::env::var("FILM_MODAL_PORT")
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or(18080);
    let mut state = dma_server::testkit::fresh_state().await;
    state.videos = Arc::new(dma_server::gcs::GcsStore::new(env("DMA_GCS_BUCKET")));
    state.film.dispatch = Arc::new(film::Modal::from_env().unwrap());
    state.film.voice_key = Some(env("DMA_FILM_VOICE_KEY"));
    let app = dma_server::build_router(state.clone());
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
    let served = app.clone();
    tokio::spawn(async move { axum::serve(listener, served).await.unwrap() });

    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    let which = std::env::var("FILM_MODAL_DATES").unwrap_or_else(|_| "voiced,stream".into());
    for kind in which.split(',') {
        let r = one_date(&app, &state, &ada, &bram, kind == "stream").await;
        println!("RESULT {r}");
    }
}
