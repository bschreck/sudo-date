// Implements 14:2:1w, 14:2:1x, 13:14:7i, 13:14:7k — a confessional clip drawn end to end by the real film worker: the
// clip is dispatched with a ticket of its own, and `dma-film work` holding only that ticket claims it, voices its one
// line (a fake ElevenLabs, so nothing is paid), asks `lines/wait` for more as every try does, draws the speaker alone on
// its seat's confessional set, uploads, finishes and sends the reel's files; the clip lands beside the date's video.
// (2026-12-16: `lines/wait` read the date by the clip's id and answered 403, so every prod try failed at its end.)
use dma_domain::DateId;
use dma_film::voice::{ElevenLabs, Http, Reply};
use dma_proto::film::FilmStatus;
use dma_server::film::{self, Dispatch};
use dma_server::render_queue::{MemoryVideoStore, VideoStore};
use dma_server::store::{DateRecord, FilmJobRecord, StoreExt};
use dma_server::build_router;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

mod film_kit;
use film_kit::*;

/// A dispatcher that keeps the tickets it was asked to start workers with.
#[derive(Default)]
struct Tickets(Mutex<Vec<String>>);
#[async_trait::async_trait]
impl Dispatch for Tickets {
    async fn start(&self, _kind: &str, _id: DateId, ticket: &str) -> dma_server::Result<()> {
        self.0.lock().unwrap().push(ticket.to_string());
        Ok(())
    }
}

/// ElevenLabs answering every line with a second of tone, its characters spread over it; counts the calls.
struct FakeVoice {
    calls: Arc<Mutex<Vec<Value>>>,
    mp3: String,
}
impl Http for FakeVoice {
    fn post(&self, url: &str, _key: &str, body: &Value) -> anyhow::Result<Reply> {
        self.calls.lock().unwrap().push(json!({"url": url, "body": body}));
        let text = body["text"].as_str().unwrap_or_default();
        let n = text.chars().count().max(1) as f64;
        let chars: Vec<String> = text.chars().map(|c| c.to_string()).collect();
        let st: Vec<f64> = (0..chars.len()).map(|j| 0.1 + 0.8 * j as f64 / n).collect();
        let en: Vec<f64> = (0..chars.len()).map(|j| 0.1 + 0.8 * (j + 1) as f64 / n).collect();
        let v = json!({"audio_base64": self.mp3, "alignment": {"characters": chars,
            "character_start_times_seconds": st, "character_end_times_seconds": en}});
        Ok(Reply { status: 200, request_id: Some("req".into()), character_cost: Some(n as u64), body: serde_json::to_vec(&v).unwrap() })
    }
}

fn tone_mp3() -> String {
    use base64::Engine;
    let p = std::env::temp_dir().join(format!("dma-server-clip-tone-{}.mp3", std::process::id()));
    let ok = std::process::Command::new("ffmpeg")
        .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=200:duration=1", "-ar", "44100", "-c:a", "libmp3lame", "-b:a", "128k"])
        .arg(&p)
        .status()
        .unwrap()
        .success();
    assert!(ok, "ffmpeg encodes mp3");
    let b = std::fs::read(&p).unwrap();
    let _ = std::fs::remove_file(&p);
    base64::engine::general_purpose::STANDARD.encode(b)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_film_worker_draws_a_confessional_clip_with_only_its_ticket() {
    let videos = Arc::new(MemoryVideoStore::default());
    let tickets = Arc::new(Tickets::default());
    let mut s = dma_server::testkit::fresh_state().await;
    s.worker_token = Some(WORKER.into());
    s.videos = videos.clone();
    s.film.dispatch = tickets.clone();
    publish_art(&videos).await;
    // 14:2:1x: the left seat's confessional set, published as a pointer like any scene's (the test scene's pack).
    let scene = videos.get(&film::ref_object("scene-castle-library-cafe")).await.unwrap();
    videos.put(&film::ref_object(&format!("scene-{}", film::confessional_scene("castle-library-cafe", 0))), &scene).await.unwrap();
    let app = build_router(s.clone());

    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = mcp(&app, &ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,
        "opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}})).await;
    let acc = mcp(&app, &bram, "respond_date_request", json!({"date_request_id":req["id"],"action":"accept"})).await;
    let date_s = acc["date_id"].as_str().unwrap().to_string();
    let date = DateId(date_s.parse().unwrap());
    mcp(&app, &ada, "submit_date_line", line(&date_s, "Hello, the snow is lovely.", false)).await;
    mcp(&app, &bram, "submit_date_line", line(&date_s, "It is. Bye for now!", true)).await;
    let end = mcp(&app, &ada, "submit_date_line", line(&date_s, "Bye!", true)).await;
    assert_eq!(end["status"], "completed", "{end}");
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    // A voiced date whose own video is delivered.
    let mut main: FilmJobRecord = s.store.load(&date_s).await.unwrap().expect("the date's film job");
    main.job.status = FilmStatus::Done;
    s.store.save(&main).await.unwrap();
    let mut t: DateRecord = s.store.load(&date_s).await.unwrap().unwrap();
    t.narrated = true;
    s.store.save(&t).await.unwrap();

    // Ada's interview starts her clip, dispatched with a ticket of its own.
    let quote = "I keep thinking about the snow.";
    mcp(&app, &ada, "submit_confessional", json!({"date_id":date_s,"quote":quote,"interest":2,"would_return":true})).await;
    let clip = film::confessional_id(date, 0);
    let ticket = tickets.0.lock().unwrap().iter().rev().find(|t| t.starts_with(&format!("ft_{clip}_"))).cloned().expect("the clip's ticket");

    // The worker on a real socket with that ticket as its only credential, voicing through a fake ElevenLabs.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let served = app.clone();
    tokio::spawn(async move { axum::serve(listener, served).await.unwrap() });
    let root = std::env::temp_dir().join(format!("dma-server-clip-work-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let calls = Arc::new(Mutex::new(vec![]));
    let mut api = ElevenLabs::new("test-key".into());
    api.http = Box::new(FakeVoice { calls: calls.clone(), mp3: tone_mp3() });
    let (b, tk, r) = (base.clone(), ticket.clone(), root.clone());
    let claimed = tokio::task::spawn_blocking(move || {
        let srv = dma_film::work::Server::new(&b, &tk);
        dma_film::work::once(&srv, &r, Some(&api))
    })
    .await
    .unwrap();
    let _ = std::fs::remove_dir_all(&root);
    let j: FilmJobRecord = s.store.load(&clip.to_string()).await.unwrap().unwrap();
    assert!(claimed.is_ok(), "{claimed:?} / {:?}", j.job.error);
    assert_eq!((j.job.status, j.job.attempts), (FilmStatus::Done, 1), "{:?}", j.job.error);

    // One voice call, for the quote alone in its sincere tone.
    let calls = calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0]["body"]["text"], format!("[sincerely] {quote}"));

    // Delivered beside the date's video: the clip, its poster and its captions; the web copy and render folder go.
    let mp4 = videos.get(&film::confessional_object(date, 0, "mp4")).await.unwrap();
    assert!(mp4.len() > 10_000 && &mp4[4..8] == b"ftyp", "{} bytes", mp4.len());
    assert!(videos.get(&film::confessional_object(date, 0, "jpg")).await.unwrap().starts_with(&[0xFF, 0xD8, 0xFF]));
    assert!(videos.list(&format!("dates/{date}/")).await.unwrap().iter().all(|o| !o.ends_with("/web.mp4")));
    assert_eq!(videos.list(&format!("dates/{clip}/render/")).await.unwrap(), Vec::<String>::new());
    // The other seat, with no interview yet, has no clip.
    assert!(s.store.load::<FilmJobRecord>(&film::confessional_id(date, 1).to_string()).await.unwrap().is_none());
}
