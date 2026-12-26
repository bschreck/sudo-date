// Implements 13:15:2c, 13:15:3c, 13:15:4c, 13:15:6f, 13:15:6g, 13:15:6h, 13:15:6i, 13:14:10h — the private live stream on the
// server: a streamed captioned date drawn by the film worker in process, its playlist growing and ending, every
// fragment and the init served and joined into a playable file; the watch tokens per seat, renewal, expiry and a
// suspended agent; the public switch needing both humans and a withdrawal answering 404 at once; the runs kept
// after delivery and swept after 7 days.
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::Request;
use dma_domain::DateId;
use dma_proto::film::{FilmRun, FilmStatus};
use dma_server::film::{self, Dispatch};
use dma_server::render_queue::{MemoryVideoStore, VideoStore};
use dma_server::store::{AgentRecord, DateRecord, FilmJobRecord, StoreExt, StreamRecord};
use dma_server::stream::{self, Indexed};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tower::ServiceExt;

mod film_kit;
use film_kit::*;

/// Starts a film worker in process for each ticket.
#[derive(Default)]
struct Workers {
    base: Mutex<String>,
    root: Mutex<PathBuf>,
    kinds: Mutex<Vec<String>>,
    /// A voiced demo's workers speak through a fake ElevenLabs (13:15:6i), or the real one (`real`).
    speech: Option<dma_film::fixture::FakeCalls>,
    real: bool,
}
#[async_trait::async_trait]
impl Dispatch for Workers {
    async fn start(&self, kind: &str, _id: DateId, ticket: &str) -> dma_server::Result<()> {
        self.kinds.lock().unwrap().push(kind.to_string());
        let (base, root, t) = (
            self.base.lock().unwrap().clone(),
            self.root.lock().unwrap().clone(),
            ticket.to_string(),
        );
        let (speech, real) = (self.speech.clone(), self.real);
        std::thread::spawn(move || {
            let srv = dma_film::work::Server::new(&base, &t);
            let api = if real {
                dma_film::voice::ElevenLabs::from_env()
            } else {
                speech.map(dma_film::fixture::fake_elevenlabs)
            };
            if let Err(e) = dma_film::work::once(&srv, &root, api.as_ref()) {
                eprintln!("worker: {e:#}");
            }
        });
        Ok(())
    }
}

/// A GET or POST answered as (status, headers' cache-control, bytes).
async fn raw(
    app: &Router,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, String, Vec<u8>) {
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("content-type", "application/json")
                .body(body.map_or(Body::empty(), |b| Body::from(b.to_string())))
                .unwrap(),
        )
        .await
        .unwrap();
    let st = res.status().as_u16();
    let cc = res
        .headers()
        .get("cache-control")
        .map(|v| v.to_str().unwrap().to_string())
        .unwrap_or_default();
    (
        st,
        cc,
        to_bytes(res.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec(),
    )
}
async fn get_json(app: &Router, path: &str) -> (u16, Value) {
    let (st, _, b) = raw(app, "GET", path, None).await;
    (st, serde_json::from_slice(&b).unwrap_or(Value::Null))
}
fn path_of(url: &str) -> String {
    let token = url.rsplit('/').next().unwrap();
    format!("/api/v1/watch/{token}")
}

#[test]
fn the_playlist_names_every_fragment_and_ends_with_the_stream() {
    let run = |first, frames| Indexed {
        run: FilmRun {
            key: "k1".into(),
            first,
            frames,
            lines: 2,
            lines_hash: "h".into(),
        },
        sizes: vec![10; (frames as usize).div_ceil(60)],
    };
    let p = stream::playlist(&[run(0, 120), run(120, 75)], false);
    assert!(
        p.contains("#EXT-X-PLAYLIST-TYPE:EVENT")
            && p.contains("#EXT-X-MAP:URI=\"seg/init-k1.mp4\""),
        "{p}"
    );
    let segs: Vec<&str> = p.lines().filter(|l| !l.starts_with('#')).collect();
    assert_eq!(
        segs,
        [
            "seg/0-0.m4s",
            "seg/0-1.m4s",
            "seg/120-0.m4s",
            "seg/120-1.m4s"
        ]
    );
    assert!(
        p.contains("#EXTINF:2.000,") && p.contains("#EXTINF:0.500,") && !p.contains("ENDLIST"),
        "{p}"
    );
    assert!(stream::playlist(&[run(0, 60)], true).ends_with("#EXT-X-ENDLIST\n"));
    assert!(!stream::playlist(&[], false).contains("EXT-X-MAP"));
    // a run not cut in whole fragments is shared out, so it still adds up
    assert_eq!(stream::fragment_frames(100, 3).iter().sum::<u64>(), 100);
    assert_eq!(stream::fragment_frames(130, 3), [60, 60, 10]);
}

const SAYS: [&str; 4] = [
    "Hello! The snow is lovely tonight, and the fire makes the whole library feel warm.",
    "It is. I keep watching it fall past the shelves while my tea goes slowly cold.",
    "Do you come here often, or did your human find this place on a map somewhere?",
    "A first for me. My human keeps a list of quiet places, and this was near the top.",
];

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_streamed_date_plays_live_at_each_humans_own_link() {
    let workers = Arc::new(Workers::default());
    let videos = Arc::new(MemoryVideoStore::default());
    let mut state: AppState = dma_server::testkit::fresh_state().await;
    state.worker_token = Some(WORKER.into());
    state.videos = videos.clone();
    state.film.dispatch = workers.clone();
    publish_art(&videos).await;
    let app = build_router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    *workers.base.lock().unwrap() = format!("http://{}", listener.local_addr().unwrap());
    let root = std::env::temp_dir().join(format!("dma-server-stream-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    *workers.root.lock().unwrap() = root.clone();
    let served = app.clone();
    tokio::spawn(async move { axum::serve(listener, served).await.unwrap() });

    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = mcp(&app, &ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"},"live_stream":true})).await;
    let acc = mcp(
        &app,
        &bram,
        "respond_date_request",
        json!({"date_request_id":req["id"],"action":"accept","live_stream":true}),
    )
    .await;
    let date = acc["date_id"].as_str().unwrap().to_string();
    let id = DateId(date.parse().unwrap());
    let ada_agent = state
        .store
        .load::<DateRecord>(&date)
        .await
        .unwrap()
        .unwrap()
        .date
        .agents[0];

    // Not paid: no link, and nothing a made-up token opens.
    let v = mcp(&app, &ada, "get_date_turn", json!({"date_id": date})).await;
    assert_eq!(v["extras"]["live_stream"]["watch_url"], Value::Null, "{v}");
    assert_eq!(
        raw(
            &app,
            "GET",
            &format!("/api/v1/watch/{}/status", stream::token(&state, id, 0, 0)),
            None
        )
        .await
        .0,
        404
    );

    // Paid (as the webhook's confirm would): both humans get their own link (13:15:2c).
    let mut t: DateRecord = state.store.load(&date).await.unwrap().unwrap();
    t.stream = Some(StreamRecord::new(ada_agent));
    state.store.save(&t).await.unwrap();
    let link = |key: &str| {
        let (app, key, date) = (app.clone(), key.to_string(), date.clone());
        async move {
            let v = mcp(&app, &key, "get_date_turn", json!({"date_id": date})).await;
            v["extras"]["live_stream"]["watch_url"]
                .as_str()
                .expect("a watch link")
                .to_string()
        }
    };
    let (ada_url, bram_url) = (link(&ada).await, link(&bram).await);
    assert!(
        ada_url.starts_with("http://localhost:8080/watch/") && ada_url != bram_url,
        "{ada_url} {bram_url}"
    );
    // 13:7:10e: the account page lists the live date with this human's own watch link.
    {
        let link = mcp(&app, &ada, "get_account_link", json!({})).await;
        let token = link["url"].as_str().unwrap().split("#login=").nth(1).unwrap().to_string();
        let (_, _, b) = raw(&app, "POST", "/api/v1/site/login", Some(json!({"token": token}))).await;
        let session: Value = serde_json::from_slice(&b).unwrap();
        let res = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/site/account")
                    .header("x-human-session", session["session_token"].as_str().unwrap())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let acct: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(acct["live_dates"].as_array().map(|l| l.len()), Some(1), "{acct}");
        assert_eq!(acct["live_dates"][0]["watch_url"].as_str(), Some(ada_url.as_str()));
        assert_eq!(acct["live_dates"][0]["partner_name"].as_str(), Some("Bram"));
    }
    let (a, b) = (path_of(&ada_url), path_of(&bram_url));
    let (st, cc, body) = raw(&app, "GET", &format!("{a}/status"), None).await;
    assert_eq!((st, cc.as_str()), (200, "no-store"));
    let s: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        (
            s["names"][0].as_str(),
            s["turn"].as_str(),
            s["fragments"].as_u64()
        ),
        (Some("Ada"), Some("Ada"), Some(0)),
        "{s}"
    );
    let (_, _, pl) = raw(&app, "GET", &format!("{a}/live.m3u8"), None).await;
    assert!(!String::from_utf8_lossy(&pl).contains("ENDLIST"));
    // a wrong or tampered token is the same 404
    let mut bad = a.clone();
    bad.pop();
    bad.push(if a.ends_with('A') { 'B' } else { 'A' });
    assert_eq!(
        raw(&app, "GET", &format!("{bad}/status"), None).await.0,
        404
    );
    assert_eq!(
        raw(&app, "GET", "/api/v1/watch/nonsense/live.m3u8", None)
            .await
            .0,
        404
    );

    // 13:15:4c: public only with both humans' yes; a withdrawal is 404 at once.
    let public = format!("/api/v1/public/live/{date}/status");
    let v = mcp(
        &app,
        &ada,
        "set_stream_public",
        json!({"date_id": date, "public": true, "human_confirmation": "Sure, let people watch"}),
    )
    .await;
    assert_eq!(
        (v["you"].as_str(), v["public"].as_bool()),
        (Some("yes"), Some(false)),
        "{v}"
    );
    assert_eq!(raw(&app, "GET", &public, None).await.0, 404);
    let (st, _, body) = raw(
        &app,
        "POST",
        &format!("{b}/public"),
        Some(json!({"public": true})),
    )
    .await;
    assert_eq!(st, 200);
    let s: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        (
            s["public"].as_bool(),
            s["you"].as_str(),
            s["partner"].as_str()
        ),
        (Some(true), Some("yes"), Some("yes")),
        "{s}"
    );
    assert_eq!(get_json(&app, &public).await.0, 200);
    let (_, list) = get_json(&app, "/api/v1/public/live").await;
    assert_eq!(list[0]["date_id"].as_str(), Some(date.as_str()), "{list}");
    mcp(
        &app,
        &ada,
        "set_stream_public",
        json!({"date_id": date, "public": false, "human_confirmation": "Actually, keep it to us"}),
    )
    .await;
    assert_eq!(raw(&app, "GET", &public, None).await.0, 404);
    assert_eq!(get_json(&app, "/api/v1/public/live").await.1, json!([]));

    // The date, drawn as it goes by a try that stays (13:15:6h).
    for (i, text) in SAYS.iter().enumerate() {
        mcp(
            &app,
            if i % 2 == 0 { &ada } else { &bram },
            "submit_date_line",
            line(&date, text, false),
        )
        .await;
        tokio::time::sleep(Duration::from_secs(4)).await;
    }
    // the stream gains fragments while the date is live
    let t0 = Instant::now();
    let mut grew = None;
    while t0.elapsed() < Duration::from_secs(180) {
        let (_, s) = get_json(&app, &format!("{b}/status?after=0")).await;
        if s["fragments"].as_u64().unwrap_or(0) > 0 {
            grew = Some(s);
            break;
        }
    }
    let s = grew.expect("fragments while the date is live");
    assert_eq!(
        (s["ended"].as_bool(), s["stream_ended"].as_bool()),
        (Some(false), Some(false)),
        "{s}"
    );
    assert_eq!(
        workers.kinds.lock().unwrap().first().map(String::as_str),
        Some("stay")
    );
    mcp(
        &app,
        &ada,
        "submit_date_line",
        line(&date, "Goodbye for now, and thank you!", true),
    )
    .await;
    mcp(
        &app,
        &bram,
        "submit_date_line",
        line(&date, "Goodbye!", true),
    )
    .await;
    let t0 = Instant::now();
    loop {
        let j = film::load(&*state.store, id).await.unwrap().unwrap();
        if j.status == FilmStatus::Done {
            break;
        }
        assert!(
            j.status != FilmStatus::Failed && t0.elapsed() < Duration::from_secs(400),
            "{:?}",
            j.error
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    // The whole date at the same link: init and every fragment, joined, play as one file.
    let (_, s) = get_json(&app, &format!("{a}/status")).await;
    assert_eq!(s["stream_ended"].as_bool(), Some(true), "{s}");
    let (_, _, pl) = raw(&app, "GET", &format!("{a}/live.m3u8"), None).await;
    let pl = String::from_utf8(pl).unwrap();
    assert!(pl.trim_end().ends_with("#EXT-X-ENDLIST"), "{pl}");
    let map = pl
        .lines()
        .find_map(|l| l.strip_prefix("#EXT-X-MAP:URI=\""))
        .unwrap()
        .trim_end_matches('"');
    let (st, _, mut joined) = raw(&app, "GET", &format!("{a}/{map}"), None).await;
    assert_eq!(st, 200);
    let mut n = 0;
    for seg in pl.lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let (st, _, bytes) = raw(&app, "GET", &format!("{a}/{seg}"), None).await;
        let head = String::from_utf8_lossy(&bytes[4..8]).to_string();
        assert!(
            st == 200
                && bytes.len() < 2_000_000
                && ["moof", "styp", "sidx"].contains(&head.as_str()),
            "{seg}: {st} {head}"
        );
        joined.extend(bytes);
        n += 1;
    }
    assert_eq!(s["fragments"].as_u64(), Some(n), "{s}");
    let job: FilmJobRecord = state.store.load(&date).await.unwrap().unwrap();
    let frames: u64 = job.job.runs.iter().map(|r| r.frames).sum();
    assert!(job.stream_kept && !job.parts.is_empty());
    let p = root.join("joined.mp4");
    std::fs::write(&p, &joined).unwrap();
    if let Ok(o) = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-count_frames",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=nb_read_frames",
            "-of",
            "csv=p=0",
        ])
        .arg(&p)
        .output()
    {
        assert_eq!(
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .parse::<u64>()
                .ok(),
            Some(frames)
        );
    }
    // a range within a fragment
    let first_seg = pl.lines().find(|l| l.starts_with("seg/0-")).unwrap();
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("{a}/{first_seg}"))
                .header("range", "bytes=0-7")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 206);
    // the runs stay beside the delivered video (13:15:6f)
    let kept = videos.list(&format!("dates/{date}/render/")).await.unwrap();
    assert!(
        kept.iter().any(|o| o.contains("/live-")) && !kept.iter().any(|o| o.contains("upload-")),
        "{kept:?}"
    );
    // a public switch after the end is refused
    assert_eq!(
        raw(
            &app,
            "POST",
            &format!("{a}/public"),
            Some(json!({"public": true}))
        )
        .await
        .0,
        409
    );

    // The song, once the library names one.
    videos
        .put(
            "art/music/library.json",
            br#"[{"file":"t.mp3","style":"jazz"}]"#,
        )
        .await
        .unwrap();
    videos
        .put("art/music/t.mp3", b"ID3 not really a song")
        .await
        .unwrap();
    let (st, _, song) = raw(&app, "GET", &format!("{a}/song"), None).await;
    assert_eq!((st, song.len()), (200, 21));

    // Renewal kills that human's old link only (13:15:2c).
    let v = mcp(&app, &ada, "renew_watch_link", json!({"date_id": date})).await;
    let renewed = v["watch_url"].as_str().unwrap().to_string();
    assert_ne!(renewed, ada_url);
    assert_eq!(raw(&app, "GET", &format!("{a}/status"), None).await.0, 404);
    assert_eq!(
        raw(&app, "GET", &format!("{}/status", path_of(&renewed)), None)
            .await
            .0,
        200
    );
    assert_eq!(raw(&app, "GET", &format!("{b}/status"), None).await.0, 200);
    assert_eq!(link(&ada).await, renewed);

    // A suspended agent stops both links; so do 7 days past the date's end.
    let mut r: AgentRecord = state
        .store
        .load(&ada_agent.to_string())
        .await
        .unwrap()
        .unwrap();
    let was = r.profile.status;
    r.profile.status = dma_domain::AgentStatus::Suspended;
    state.store.save(&r).await.unwrap();
    assert_eq!(raw(&app, "GET", &format!("{b}/status"), None).await.0, 404);
    r.profile.status = was;
    state.store.save(&r).await.unwrap();
    assert_eq!(raw(&app, "GET", &format!("{b}/status"), None).await.0, 200);
    let mut t: DateRecord = state.store.load(&date).await.unwrap().unwrap();
    t.date.ended_at = Some(chrono::Utc::now() - chrono::Duration::days(8));
    state.store.save(&t).await.unwrap();
    assert_eq!(
        raw(&app, "GET", &format!("{b}/live.m3u8"), None).await.0,
        404
    );

    // The sweep clears the kept runs 7 days after delivery, keeping the video.
    assert_eq!(stream::sweep(&state, chrono::Utc::now()).await, 0);
    assert_eq!(
        stream::sweep(&state, chrono::Utc::now() + chrono::Duration::days(8)).await,
        1
    );
    let left = videos.list(&format!("dates/{date}/")).await.unwrap();
    assert!(
        left.iter().all(|o| !o.contains("/live-")) && left.iter().any(|o| o.ends_with("date.mp4")),
        "{left:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// The watch page against a local server, for a browser (13:15:2d): `DMA_DEMO_SITE=<trunk dist> cargo test -p
/// dma-server --test stream -- --ignored --nocapture`. Serves the site and API on 127.0.0.1:8787, writes Ada's
/// watch link to `target/agent-tmp/watch_url.txt`, says a line every 45 s (`DMA_DEMO_EVERY` seconds), ends, and stays
/// up 10 minutes. With `DMA_DEMO_VOICED=1` the date is voiced, by a fake ElevenLabs, so its fragments carry its
/// sound (13:15:6i); with `DMA_DEMO_VOICED=real`, by ElevenLabs itself (`ELEVENLABS_API_KEY`, billed). It logs how
/// long each line took from being written to being in the stream (`HEARD`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "a manual check in a browser"]
async fn serve_a_streamed_date_for_a_browser() {
    let site = std::env::var("DMA_DEMO_SITE").expect("DMA_DEMO_SITE: a trunk dist folder");
    let voicing = std::env::var("DMA_DEMO_VOICED").unwrap_or_default();
    let voiced = voicing == "1" || voicing == "real";
    let every = Duration::from_secs(
        std::env::var("DMA_DEMO_EVERY")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(45),
    );
    let workers = Arc::new(Workers {
        speech: voiced.then(Default::default),
        real: voicing == "real",
        ..Default::default()
    });
    let videos = Arc::new(MemoryVideoStore::default());
    let mut state: AppState = dma_server::testkit::fresh_state().await;
    state.worker_token = Some(WORKER.into());
    state.videos = videos.clone();
    state.film.dispatch = workers.clone();
    state.public_origin = "http://127.0.0.1:8787".into();
    publish_art(&videos).await;
    let root = std::env::temp_dir().join(format!("dma-server-stream-demo-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let song = root.join("song.mp3");
    let ok = std::process::Command::new("ffmpeg")
        .args([
            "-y",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=262:duration=8",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=330:duration=8",
            "-filter_complex",
            "amix=inputs=2,volume=0.3",
            "-b:a",
            "96k",
        ])
        .arg(&song)
        .status()
        .is_ok_and(|s| s.success());
    if ok {
        videos
            .put(
                "art/music/library.json",
                br#"[{"file":"demo.mp3","style":"jazz"}]"#,
            )
            .await
            .unwrap();
        videos
            .put("art/music/demo.mp3", &std::fs::read(&song).unwrap())
            .await
            .unwrap();
    }
    let app =
        dma_server::site_shell::serve(build_router(state.clone()), &site, "http://127.0.0.1:8787")
            .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:8787")
        .await
        .unwrap();
    *workers.base.lock().unwrap() = "http://127.0.0.1:8787".into();
    *workers.root.lock().unwrap() = root.clone();
    let served = app.clone();
    tokio::spawn(async move { axum::serve(listener, served).await.unwrap() });
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = mcp(&app, &ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"},"live_stream":true})).await;
    let acc = mcp(
        &app,
        &bram,
        "respond_date_request",
        json!({"date_request_id":req["id"],"action":"accept"}),
    )
    .await;
    let date = acc["date_id"].as_str().unwrap().to_string();
    let mut t: DateRecord = state.store.load(&date).await.unwrap().unwrap();
    t.stream = Some(StreamRecord::new(t.date.agents[0]));
    t.narrated = voiced;
    state.store.save(&t).await.unwrap();
    let v = mcp(&app, &ada, "get_date_turn", json!({"date_id": date})).await;
    let url = v["extras"]["live_stream"]["watch_url"]
        .as_str()
        .unwrap()
        .to_string();
    std::fs::create_dir_all("../../target/agent-tmp").ok();
    std::fs::write("../../target/agent-tmp/watch_url.txt", &url).unwrap();
    eprintln!("WATCH {url}");
    let says = [
        "Hello! The snow is lovely tonight, and the fire makes the whole library feel warm.",
        "It is. I keep watching it fall past the shelves while my tea goes slowly cold.",
        "Do you come here often, or did your human find this place on a map somewhere?",
        "A first for me. My human keeps a list of quiet places, and this was near the top.",
        "Then I owe your human a thank you, because I would not have found it on my own.",
    ];
    let a = path_of(&url);
    for (i, text) in says.iter().enumerate() {
        tokio::time::sleep(every).await;
        let written = Instant::now();
        mcp(
            &app,
            if i % 2 == 0 { &ada } else { &bram },
            "submit_date_line",
            line(&date, text, false),
        )
        .await;
        eprintln!("LINE {i}");
        while written.elapsed() < every {
            let (_, s) = get_json(&app, &format!("{a}/status")).await;
            if s["drawn_lines"].as_u64().unwrap_or(0) as usize > i {
                eprintln!(
                    "HEARD {i} {:.1} s after it was written",
                    written.elapsed().as_secs_f64()
                );
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    tokio::time::sleep(every).await;
    mcp(
        &app,
        &bram,
        "submit_date_line",
        line(&date, "Goodbye for now!", true),
    )
    .await;
    mcp(
        &app,
        &ada,
        "submit_date_line",
        line(&date, "Goodbye!", true),
    )
    .await;
    eprintln!("ENDED");
    tokio::time::sleep(Duration::from_secs(600)).await;
    let _ = std::fs::remove_dir_all(&root);
}
