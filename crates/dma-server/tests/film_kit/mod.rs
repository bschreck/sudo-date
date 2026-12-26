// Implements 13:14:7i, 13:14:5k — what the film tests share: agents, a date's lines, the made-up art published as
// the baker does, and the film job's state.
#![allow(dead_code)]
use axum::{
    Router,
    body::{Body, to_bytes},
    http::Request,
};
use dma_proto::film::FilmJob;
use dma_server::AppState;
use dma_server::film;
use dma_server::render_queue::{MemoryVideoStore, VideoStore};
use serde_json::{Value, json};
use std::path::Path;
use tower::ServiceExt;

pub const WORKER: &str = "worker-secret-0123456789abcdef0123456789";

pub async fn call(app: &Router, method: &str, path: &str, key: &str, body: Value) -> (u16, Value) {
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", format!("Bearer {key}"))
                .header("content-type", "application/json")
                .body(Body::from(if body.is_null() {
                    vec![]
                } else {
                    body.to_string().into_bytes()
                }))
                .unwrap(),
        )
        .await
        .unwrap();
    let st = res.status().as_u16();
    let b = to_bytes(res.into_body(), usize::MAX).await.unwrap();
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}
pub async fn mcp(app: &Router, key: &str, tool: &str, args: Value) -> Value {
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":args}});
    let (_, v) = call(app, "POST", "/mcp", key, body).await;
    assert_eq!(v["result"]["isError"], false, "{v}");
    v["result"]["structuredContent"].clone()
}
pub async fn onboard(app: &Router, user: &str, name: &str, gender: &str, seeking: &str) -> String {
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
pub fn line(date: &str, say: &str, end: bool) -> Value {
    json!({"date_id":date,"say":say,"tone":"warm","action":"sip","thought":"t","compatibility_0_to_100":70,"wants_to_end":end})
}

pub fn pack(dir: &Path) -> Vec<u8> {
    let enc = zstd::Encoder::new(vec![], 1).unwrap();
    let mut b = tar::Builder::new(enc);
    b.append_dir_all(".", dir).unwrap();
    b.into_inner().unwrap().finish().unwrap()
}

/// The made-up art of `dma_film::fixture`, packed and pointed at as the baker publishes it (13:14:3l).
pub async fn publish_art(videos: &MemoryVideoStore) {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("dma-server-film-art-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    dma_film::fixture::scene(&d.join("scene")).unwrap();
    dma_film::fixture::character(&d.join("left"), 0).unwrap();
    dma_film::fixture::character(&d.join("right"), 1).unwrap();
    let put = |o: &str, b: Vec<u8>| {
        let o = o.to_string();
        async move { videos.put(&o, &b).await.unwrap() }
    };
    put(
        "film/scene/atlas-1/test-scene.tar.zst",
        pack(&d.join("scene")),
    )
    .await;
    put(
        "film/atlas/atlas-1/test-left.tar.zst",
        pack(&d.join("left")),
    )
    .await;
    put(
        "film/atlas/atlas-1/test-right.tar.zst",
        pack(&d.join("right")),
    )
    .await;
    let _ = std::fs::remove_dir_all(&d);
    let scene = json!({"pack": "film/scene/atlas-1/test-scene.tar.zst", "music": []});
    put(
        &film::ref_object("scene-castle-library-cafe"),
        scene.to_string().into_bytes(),
    )
    .await;
    for who in ["ada", "bram"] {
        let p = json!({"right": "film/atlas/atlas-1/test-left.tar.zst", "left": "film/atlas/atlas-1/test-right.tar.zst"});
        put(
            &film::ref_object(&format!("builtin-{who}")),
            p.to_string().into_bytes(),
        )
        .await;
    }
}

pub async fn film_job(state: &AppState, date: &str) -> FilmJob {
    film::load(&*state.store, dma_domain::DateId(date.parse().unwrap()))
        .await
        .unwrap()
        .expect("a film job")
}

/// 13:14:10n: stand-in pointers for every built-in scene, the placeholder seats and `extra` (a kit's `kit-{id}` or a
/// default character's `default-…`), so a poll worker's claim finds its art; the packs behind them are never read.
pub async fn point_art(videos: &dyn VideoStore, extra: &[String]) {
    let p = json!({"pack": "film/test/pack.tar.zst", "left": "film/test/l.tar.zst", "right": "film/test/r.tar.zst", "music": []});
    let mut names: Vec<String> = dma_server::site::BUILTIN_SCENES.iter().map(|s| format!("scene-{}", s.slug)).collect();
    names.extend(dma_server::render_queue::PLACEHOLDER_RIGS.iter().map(|r| format!("builtin-{r}")));
    names.extend(extra.iter().cloned());
    for n in names {
        videos.put(&film::ref_object(&n), p.to_string().as_bytes()).await.unwrap();
    }
}

/// 13:14:10n: the oldest queued film job's work, taken by a poll worker with the worker token, its art pointed first.
pub async fn film_claim(app: &Router, state: &AppState, extra: &[String]) -> (u16, Value) {
    point_art(&*state.videos, extra).await;
    // The film job is made by a task spawned after the date's line (13:14:5k); give it a moment.
    for _ in 0..200 {
        let r = call(app, "POST", "/api/v1/worker/film/claim", WORKER, Value::Null).await;
        if r.0 != 204 {
            return r;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    (204, Value::Null)
}

/// A small MP4 head of `len` bytes.
pub fn fake_mp4(len: usize) -> Vec<u8> {
    let mut b = vec![0u8, 0, 0, 24];
    b.extend_from_slice(b"ftypisom");
    b.resize(len, 7);
    b
}

/// 13:14:10n: claims the oldest queued film job and delivers `mp4` as its video, then the reel's `files`, as a film
/// worker does; the date's id.
pub async fn film_deliver(app: &Router, state: &AppState, mp4: &[u8], files: &[(&str, Vec<u8>)]) -> String {
    let (st, w) = film_claim(app, state, &[]).await;
    assert_eq!(st, 200, "{w}");
    let date = w["date_id"].as_str().unwrap().to_string();
    let a = w["attempt"].as_u64().unwrap();
    let id = dma_domain::DateId(date.parse().unwrap());
    state.videos.put(&format!("{}upload-{a}.mp4", film::film_prefix(id)), mp4).await.unwrap();
    let (st, v) = call(app, "POST", &format!("/api/v1/worker/film/{date}/finished?attempt={a}"), WORKER, json!({"size": mp4.len()})).await;
    assert_eq!(st, 200, "{v}");
    for (name, bytes) in files {
        let (st, u) = call(app, "POST", &format!("/api/v1/worker/film/{date}/reel?attempt={a}"), WORKER, json!({"name": name, "size": bytes.len()})).await;
        assert_eq!(st, 200, "{name}: {u}");
        let put = u["upload_url"].as_str().unwrap().to_string();
        let res = app
            .clone()
            .oneshot(Request::put(&put).body(Body::from(bytes.clone())).unwrap())
            .await
            .unwrap();
        assert!(res.status().is_success(), "{name}: {}", res.status());
        let (st, v) = call(app, "POST", &format!("/api/v1/worker/film/{date}/reel/finished?attempt={a}"), WORKER, json!({"name": name, "size": bytes.len()})).await;
        assert_eq!(st, 200, "{name}: {v}");
    }
    date
}
