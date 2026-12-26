// Implements 13:14:7i, 13:14:7k, 13:14:5l, 13:10:1e, 13:14:7p, 13:14:7q, 13:14:7g, 13:14:10n — the film renderer's worker API: a
// finished date's film job is dispatched, a worker holding only its ticket (no worker token, no bucket credentials) draws the date
// through the server's links and sends the reel's files after its video, tickets, links and failures are fenced,
// and a job the Cloud Run API refuses to start stays queued and alerts the operator.
use axum::{Router, body::Body, http::Request};
use dma_proto::film::{FilmPurpose, FilmStatus};
use dma_server::film::{self, Dispatch};
use dma_server::render_queue::{MemoryVideoStore, VideoStore};
use dma_server::{AppState, build_router};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

mod film_kit;
use film_kit::*;

/// A dispatcher that keeps the tickets it was asked to start workers with.
#[derive(Default)]
struct Tickets(Mutex<Vec<String>>);
#[async_trait::async_trait]
impl Dispatch for Tickets {
    async fn start(
        &self,
        kind: &str,
        _id: dma_domain::DateId,
        ticket: &str,
    ) -> dma_server::Result<()> {
        let _ = kind;
        self.0.lock().unwrap().push(ticket.to_string());
        Ok(())
    }
}
impl Tickets {
    fn last(&self) -> String {
        self.0.lock().unwrap().last().cloned().expect("a ticket")
    }
    fn count(&self) -> usize {
        self.0.lock().unwrap().len()
    }
}

/// Two agents' finished captioned date: (app, date id).
async fn finished(state: AppState) -> (Router, String) {
    let app = build_router(state);
    let ada = onboard(&app, "ada", "Ada", "woman", "man").await;
    let bram = onboard(&app, "bram", "Bram", "man", "woman").await;
    let setting = dma_server::assets::builtin_settings()[0].setting_id;
    let req = mcp(&app, &ada, "request_date", json!({"target_username":"bram","proposed_setting_id":setting,"opening_note":"Coffee?","record_video_requested":true,"schedule_proposal":{"kind":"immediate"}})).await;
    let acc = mcp(
        &app,
        &bram,
        "respond_date_request",
        json!({"date_request_id":req["id"],"action":"accept"}),
    )
    .await;
    let date = acc["date_id"].as_str().unwrap().to_string();
    mcp(
        &app,
        &ada,
        "submit_date_line",
        line(&date, "Hello, the snow is lovely.", false),
    )
    .await;
    mcp(
        &app,
        &bram,
        "submit_date_line",
        line(&date, "It is. Bye for now!", true),
    )
    .await;
    mcp(&app, &ada, "submit_date_line", line(&date, "Bye!", true)).await;
    (app, date)
}

async fn world() -> (AppState, Arc<MemoryVideoStore>, Arc<Tickets>) {
    let videos = Arc::new(MemoryVideoStore::default());
    let tickets = Arc::new(Tickets::default());
    let mut state = dma_server::testkit::fresh_state().await;
    state.worker_token = Some(WORKER.into());
    state.videos = videos.clone();
    state.film.dispatch = tickets.clone();
    (state, videos, tickets)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_finished_date_is_drawn_by_a_worker_holding_only_its_ticket() {
    let (state, videos, tickets) = world().await;
    publish_art(&videos).await;
    let (app, date) = finished(state.clone()).await;

    // 13:14:10n: the finished date's main film job is queued and dispatched with a ticket.
    let j = film_job(&state, &date).await;
    assert_eq!(
        (j.purpose, j.status, j.voiced),
        (FilmPurpose::Main, FilmStatus::Queued, false)
    );
    assert!(tickets.count() >= 1);
    let ticket = tickets.last();
    assert!(ticket.starts_with(&format!("ft_{date}_")));
    // A made-up ticket, or another date's, is refused.
    let bad = format!("ft_{date}_{}", "0".repeat(64));
    assert_eq!(
        call(&app, "POST", "/api/v1/worker/film/claim", &bad, Value::Null)
            .await
            .0,
        401
    );
    // The worker on a real socket, with the ticket as its only credential.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let served = app.clone();
    tokio::spawn(async move { axum::serve(listener, served).await.unwrap() });
    let root = std::env::temp_dir().join(format!("dma-server-film-work-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let (b, t, r) = (base.clone(), ticket.clone(), root.clone());
    let claimed = tokio::task::spawn_blocking(move || {
        let srv = dma_film::work::Server::new(&b, &t);
        dma_film::work::once(&srv, &r, None)
    })
    .await
    .unwrap()
    .unwrap();
    assert!(claimed);
    let _ = std::fs::remove_dir_all(&root);

    let j = film_job(&state, &date).await;
    assert_eq!(j.status, FilmStatus::Done, "{:?}", j.error);
    assert_eq!(j.attempts, 1);
    let video = j.video_object.clone().unwrap();
    assert_eq!(video, format!("dates/{date}/date.mp4"));
    let mp4 = videos.get(&video).await.unwrap();
    assert!(
        mp4.len() > 10_000 && &mp4[4..8] == b"ftyp",
        "{} bytes",
        mp4.len()
    );
    // The reel's files sit beside the video (13:14:5l: a captioned date has no captions.vtt); the render folder
    // is cleared (13:4:2c).
    let web = format!("dates/{date}/web.mp4");
    let poster = format!("dates/{date}/poster.jpg");
    assert_eq!(
        videos.list(&format!("dates/{date}/render/")).await.unwrap(),
        Vec::<String>::new()
    );
    let w = videos.get(&web).await.unwrap();
    assert!(w.len() > 1024 && &w[4..8] == b"ftyp" && w.len() < mp4.len());
    assert!(
        videos
            .get(&poster)
            .await
            .unwrap()
            .starts_with(&[0xFF, 0xD8, 0xFF])
    );
    assert_eq!(
        reel_size(
            &w,
            &std::env::temp_dir().join(format!("dma-server-film-web-{}.mp4", std::process::id()))
        ),
        Some("960x540".into())
    );
    // 13:14:5l: the delivering try's ticket may still send reel files, only for itself and only the reel's names.
    let reel = |attempt: u32, name: &str, size: u64| {
        let (app, ticket, date) = (app.clone(), ticket.clone(), date.clone());
        let name = name.to_string();
        async move {
            call(
                &app,
                "POST",
                &format!("/api/v1/worker/film/{date}/reel?attempt={attempt}"),
                &ticket,
                json!({"name": name, "size": size}),
            )
            .await
            .0
        }
    };
    assert_eq!(reel(1, "poster.jpg", 2000).await, 200);
    assert_eq!(
        reel(2, "poster.jpg", 2000).await,
        401,
        "another try's ticket"
    );
    assert_eq!(reel(1, "date.mp4", 2000).await, 400);
    assert_eq!(
        reel(1, "poster.jpg", 2 * 1024 * 1024).await,
        400,
        "too large"
    );
    let (st, _) = call(
        &app,
        "POST",
        &format!("/api/v1/worker/film/{date}/reel/finished?attempt=1"),
        &ticket,
        json!({"name": "captions.vtt", "size": 10}),
    )
    .await;
    assert_eq!(st, 400, "nothing uploaded");
    // The used ticket claims nothing again.
    assert_ne!(
        call(
            &app,
            "POST",
            "/api/v1/worker/film/claim",
            &ticket,
            Value::Null
        )
        .await
        .0,
        200
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn links_tickets_and_failures_are_fenced() {
    let (state, videos, tickets) = world().await;
    let (app, date) = finished(state.clone()).await;
    // No art published: the claim names what is missing and counts a bad try, and the job is dispatched again.
    let (st, v) = call(
        &app,
        "POST",
        "/api/v1/worker/film/claim",
        &tickets.last(),
        Value::Null,
    )
    .await;
    assert_eq!(st, 424, "{v}");
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("film/ref/atlas-1/scene-castle-library-cafe.json"),
        "{v}"
    );
    let j = film_job(&state, &date).await;
    assert_eq!((j.status, j.failures), (FilmStatus::Queued, 1));

    publish_art(&videos).await;
    // A poll worker with the worker token takes the oldest queued job.
    let (st, w) = call(
        &app,
        "POST",
        "/api/v1/worker/film/claim",
        WORKER,
        Value::Null,
    )
    .await;
    assert_eq!(st, 200, "{w}");
    assert_eq!(w["attempt"], 2);
    assert_eq!(w["lines"].as_array().unwrap().len(), 3);
    assert_eq!(w["lines"][0]["slot"], 0);
    assert_eq!(w["lines"][1]["slot"], 1);
    assert_eq!(w["names"], json!(["Ada", "Bram"]));
    let link = w["scene_pack"]["url"].as_str().unwrap().to_string();
    assert!(link.starts_with("/api/v1/film/blob/"));
    // A read link reads its object and nothing else; a changed one is refused.
    let res = app
        .clone()
        .oneshot(Request::get(&link).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 200);
    let mut forged = link.clone();
    forged.insert(link.find('.').unwrap() - 2, 'x');
    let res = app
        .clone()
        .oneshot(Request::get(&forged).body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status().as_u16(), 403);

    let at = |what: &str, a: u32| format!("/api/v1/worker/film/{date}/{what}?attempt={a}");
    // Only the try's own names, at sizes they may have.
    for (name, size) in [
        ("../video.mp4", 4096),
        ("upload-1.mp4", 4096),
        ("speech/dlg-xyz.json", 10),
        ("upload-2.mp4", 10),
    ] {
        let (st, _) = call(
            &app,
            "POST",
            &at("upload", 2),
            WORKER,
            json!({"name": name, "size": size}),
        )
        .await;
        assert_eq!(st, 400, "{name}");
    }
    let (st, u) = call(
        &app,
        "POST",
        &at("upload", 2),
        WORKER,
        json!({"name": "upload-2.mp4", "size": 4096}),
    )
    .await;
    assert_eq!(st, 200);
    assert!(
        u["upload_url"]
            .as_str()
            .unwrap()
            .starts_with("/api/v1/film/put/")
    );
    // A stale try is told so; finishing before uploading is refused.
    assert_eq!(
        call(
            &app,
            "POST",
            &at("progress", 1),
            WORKER,
            json!({"stage":"rendering","frames_done":1,"frames_total":2})
        )
        .await
        .0,
        409
    );
    assert_eq!(
        call(
            &app,
            "POST",
            &at("progress", 2),
            WORKER,
            json!({"stage":"rendering","frames_done":1,"frames_total":2})
        )
        .await
        .0,
        200
    );
    assert_eq!(
        call(
            &app,
            "POST",
            &at("finished", 2),
            WORKER,
            json!({"size": 4096})
        )
        .await
        .0,
        400
    );
    // Two more failed tries fail the job; the ticket of a dispatched try is that try's only.
    assert_eq!(
        call(
            &app,
            "POST",
            &at("fail", 2),
            WORKER,
            json!({"error": "boom"})
        )
        .await
        .1["status"],
        "queued"
    );
    let t = tickets.last();
    let (st, w) = call(&app, "POST", "/api/v1/worker/film/claim", &t, Value::Null).await;
    assert_eq!((st, w["attempt"].as_u64()), (200, Some(3)));
    assert_eq!(
        call(
            &app,
            "POST",
            &at("progress", 3),
            &tickets.last(),
            json!({"stage":"preparing","frames_done":0,"frames_total":0})
        )
        .await
        .0,
        200
    );
    assert_eq!(
        call(
            &app,
            "POST",
            &at("fail", 3),
            &t,
            json!({"error": "boom again"})
        )
        .await
        .1["status"],
        "failed"
    );
    let j = film_job(&state, &date).await;
    assert_eq!(
        (j.status, j.failures, j.error.as_deref()),
        (FilmStatus::Failed, 3, Some("boom again"))
    );
    // Nothing was delivered.
    assert_eq!(
        videos
            .size(&dma_server::render_queue::video_object(dma_domain::DateId(
                date.parse().unwrap()
            )))
            .await
            .unwrap(),
        None
    );
}

/// The video's picture size by ffprobe (None without it).
fn reel_size(mp4: &[u8], p: &std::path::Path) -> Option<String> {
    std::fs::write(p, mp4).ok()?;
    let o = std::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height",
            "-of",
            "csv=s=x:p=0",
        ])
        .arg(p)
        .output()
        .ok()?;
    let _ = std::fs::remove_file(p);
    o.status
        .success()
        .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// A dispatcher the Cloud Run API refuses, as it did on 2026-12-10 without `run.jobs.runWithOverrides` (13:14:7j).
struct Refused;
#[async_trait::async_trait]
impl Dispatch for Refused {
    async fn start(
        &self,
        _kind: &str,
        _id: dma_domain::DateId,
        _ticket: &str,
    ) -> dma_server::Result<()> {
        Err(dma_server::ApiError::unavailable(
            "film job could not be started: 403 Forbidden",
        ))
    }
}

// 13:10:1e: a film job that cannot be started stays queued for the sweep and tells the operator, once a day.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_dispatch_stays_queued_and_alerts_the_operator() {
    let (mut state, videos, _) = world().await;
    let mail = Arc::new(dma_server::intros::RecordingMailer::default());
    state.mailer = Some(mail.clone());
    state.alert_email = Some("operator@example.com".into());
    state.film.dispatch = Arc::new(Refused);
    publish_art(&videos).await;
    let (_app, date) = finished(state.clone()).await;
    let j = film_job(&state, &date).await;
    assert_eq!(
        (j.status, j.attempts, j.failures),
        (FilmStatus::Queued, 0, 0)
    );
    assert!(j.dispatched_at.is_none(), "the sweep may try again at once");
    // The sweep's next try is refused too: still one email.
    assert!(!film::dispatch_one(&state, j.date_id, "whole").await);
    let mails: Vec<(String, String)> = mail
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|(_, subject, text, _)| (subject.clone(), text.clone()))
        .collect();
    assert_eq!(mails.len(), 1, "{mails:?}");
    assert_eq!(mails[0].0, "sudo.date alert: film_dispatch_failed");
    assert!(
        mails[0].1.contains(&date) && mails[0].1.contains("403"),
        "{}",
        mails[0].1
    );
}

/// 13:14:7q: the `modal` dispatcher posts the start request with the Modal token's headers, falls through when Modal
/// refuses, and the ticketed claim carries the voice key while the worker token's does not (13:14:7h).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn modal_is_started_with_the_ticket_and_hands_the_voice_key_to_ticketed_claims() {
    use axum::{Json, extract::State as AxState, http::HeaderMap, routing::post};
    type Seen = Arc<Mutex<Vec<(Option<String>, Option<String>, Value)>>>;
    let seen: Seen = Default::default();
    async fn start(
        AxState(seen): AxState<Seen>,
        h: HeaderMap,
        Json(b): Json<Value>,
    ) -> axum::http::StatusCode {
        let hv = |k: &str| h.get(k).map(|v| v.to_str().unwrap().to_string());
        // As deploy/modal/film.py's `check`: a kind not in its `KINDS` is refused.
        let ok = film::KINDS.contains(&b["kind"].as_str().unwrap_or_default());
        seen.lock()
            .unwrap()
            .push((hv("x-modal-token-id"), hv("x-modal-token-secret"), b));
        if ok {
            axum::http::StatusCode::OK
        } else {
            axum::http::StatusCode::SERVICE_UNAVAILABLE
        }
    }
    let modal_app = Router::new()
        .route("/", post(start))
        .with_state(seen.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, modal_app).await.unwrap() });
    let m = film::Modal::new(
        url,
        "ak-id".into(),
        "as-secret".into(),
        "https://sudo.date/".into(),
    );
    let id = dma_domain::DateId(uuid::Uuid::new_v4());
    let ticket = format!("ft_{id}_{}", "a".repeat(64));
    m.start("whole", id, &ticket).await.unwrap();
    m.start("stay", id, &ticket).await.unwrap();
    assert!(film::falls_through(
        &m.start("live", id, &ticket).await.unwrap_err()
    ));
    assert!(m.gpu() && m.whole_first() && m.name() == "modal");

    // The deployed chain's order (13:14:7q): GPUs first for a stretch or a stream; Modal, then the CPU links, for a
    // whole date.
    struct Cpu(&'static str);
    #[async_trait::async_trait]
    impl Dispatch for Cpu {
        fn name(&self) -> &str {
            self.0
        }
        async fn start(&self, _: &str, _: dma_domain::DateId, _: &str) -> dma_server::Result<()> {
            Ok(())
        }
    }
    let chain = film::Chain {
        links: vec![
            Arc::new(film::Modal::new(
                "http://x/".into(),
                "a".into(),
                "b".into(),
                "https://s".into(),
            )),
            Arc::new(film::CloudRun::gpu(
                "projects/p/locations/r/jobs/dma-film-gpu".into(),
            )),
            Arc::new(Cpu("gce")),
            Arc::new(Cpu("cloud-run")),
        ],
    };
    let names = |k: &str| {
        chain
            .order(k)
            .iter()
            .map(|d| d.name().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names("stay"),
        ["modal", "cloud-run-gpu", "gce", "cloud-run"]
    );
    assert_eq!(
        names("stretch"),
        ["modal", "cloud-run-gpu", "gce", "cloud-run"]
    );
    assert_eq!(
        names("whole"),
        ["modal", "gce", "cloud-run", "cloud-run-gpu"]
    );
    let s = seen.lock().unwrap().clone();
    assert_eq!(s.len(), 3);
    assert_eq!(
        (s[0].0.as_deref(), s[0].1.as_deref()),
        (Some("ak-id"), Some("as-secret"))
    );
    assert_eq!(
        s[0].2,
        json!({"kind": "whole", "date_id": id.to_string(), "ticket": ticket, "server": "https://sudo.date"})
    );

    // The voice key: with the ticket, yes; with the worker token, no.
    let (mut state, videos, tickets) = world().await;
    state.film.voice_key = Some("el-key".into());
    publish_art(&videos).await;
    let (app, date) = finished(state.clone()).await;
    let (st, w) = call(
        &app,
        "POST",
        "/api/v1/worker/film/claim",
        &tickets.last(),
        Value::Null,
    )
    .await;
    assert_eq!(st, 200, "{w}");
    assert_eq!(w["voice_key"], "el-key");
    let (st, _) = call(
        &app,
        "POST",
        &format!("/api/v1/worker/film/{date}/fail?attempt=1"),
        &tickets.last(),
        json!({"error": "test"}),
    )
    .await;
    assert_eq!(st, 200);
    let (st, w) = call(
        &app,
        "POST",
        "/api/v1/worker/film/claim",
        WORKER,
        Value::Null,
    )
    .await;
    assert_eq!(st, 200, "{w}");
    assert!(w.get("voice_key").is_none(), "{w}");
}

/// 13:14:7q, end to end on Modal: a finished date's ticket is dispatched by the `modal` link to the deployed app, a GPU worker
/// there claims it from this server (served on port 8787, which the caller forwards to a public `https` address,
/// `DMA_E2E_SERVER_URL`), draws the date on its GPU and delivers the video. Run by hand with the Modal token:
/// `DMA_FILM_MODAL_URL=… DMA_MODAL_TOKEN_ID=… DMA_MODAL_TOKEN_SECRET=… DMA_E2E_SERVER_URL=… cargo test -p dma-server
/// --test film modal_end_to_end -- --ignored`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "starts a worker on Modal; needs its token and a public address for this server"]
async fn modal_end_to_end() {
    let server = std::env::var("DMA_E2E_SERVER_URL").expect("DMA_E2E_SERVER_URL");
    let m = film::Modal::new(
        std::env::var("DMA_FILM_MODAL_URL").expect("DMA_FILM_MODAL_URL"),
        std::env::var("DMA_MODAL_TOKEN_ID").expect("DMA_MODAL_TOKEN_ID"),
        std::env::var("DMA_MODAL_TOKEN_SECRET").expect("DMA_MODAL_TOKEN_SECRET"),
        server,
    );
    let (mut state, videos, _) = world().await;
    state.film.dispatch = Arc::new(film::Chain {
        links: vec![Arc::new(m)],
    });
    publish_art(&videos).await;
    // Served before the date ends, so the worker finds it; both routers share the state.
    let listener = tokio::net::TcpListener::bind("0.0.0.0:8787").await.unwrap();
    let served = build_router(state.clone());
    tokio::spawn(async move { axum::serve(listener, served).await.unwrap() });
    let (_app, date) = finished(state.clone()).await;
    let t0 = std::time::Instant::now();
    let j = film_job(&state, &date).await;
    assert!(
        j.dispatched_at.is_some(),
        "modal did not take the try: {:?}",
        j.error
    );
    loop {
        let j = film_job(&state, &date).await;
        if j.status == FilmStatus::Done {
            let mp4 = videos
                .get(j.video_object.as_deref().unwrap())
                .await
                .unwrap();
            assert!(mp4.len() > 10_000 && &mp4[4..8] == b"ftyp");
            eprintln!(
                "modal end to end: done in {:.1} s, {} bytes",
                t0.elapsed().as_secs_f64(),
                mp4.len()
            );
            return;
        }
        assert!(
            j.status != FilmStatus::Failed && j.failures == 0,
            "{:?}",
            j.error
        );
        assert!(
            t0.elapsed().as_secs() < 600,
            "not done in 10 minutes: {:?}",
            j.status
        );
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
    }
}

/// 13:14:7g, 13:14:7p: every kind the server can send is one the Modal app's start check accepts, and no other.
/// On 2026-12-10 the app took `live` while the server sent `stay`, so every stream fell through to a VM.
#[test]
fn the_modal_app_accepts_every_kind_the_server_sends() {
    let py = std::fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../deploy/modal/film.py"),
    )
    .unwrap();
    let line = py
        .lines()
        .find(|l| l.starts_with("KINDS = {"))
        .expect("film.py has a KINDS = {...} line");
    let mut theirs: Vec<&str> = line.split('"').skip(1).step_by(2).collect();
    theirs.sort_unstable();
    let mut ours = film::KINDS.to_vec();
    ours.sort_unstable();
    assert_eq!(theirs, ours, "{line}");
    // The kinds the start rules and the after-the-date dispatch use are all in the list.
    for k in [film::STRETCH, film::STAY, film::WHOLE] {
        assert!(film::KINDS.contains(&k));
    }
    // A stream's try runs on `work_live` (T4, L4, A10G), only a whole date on `work`.
    assert!(py.contains(r#""work" if kind == "whole" else "work_live""#));
}

/// 13:14:7q: a Cloud Run job that does not exist (403 or 404) is absent: the chain goes on, and when another link
/// fails for a reason of its own, that reason is the one reported.
#[tokio::test]
async fn a_missing_cloud_run_job_is_passed_over_quietly() {
    struct Link(&'static str, Option<dma_server::ApiError>, bool);
    #[async_trait::async_trait]
    impl Dispatch for Link {
        fn name(&self) -> &str {
            self.0
        }
        fn gpu(&self) -> bool {
            self.2
        }
        async fn start(&self, _: &str, _: dma_domain::DateId, _: &str) -> dma_server::Result<()> {
            match &self.1 {
                None => Ok(()),
                Some(e) => Err(dma_server::ApiError(e.0, e.1.clone())),
            }
        }
    }
    let gone = film::CloudRun::missing("projects/p/locations/r/jobs/dma-film-gpu", 403);
    assert!(film::absent(&gone) && film::falls_through(&gone));
    assert!(
        gone.1.contains("dma-film-gpu") && gone.1.contains("403"),
        "{}",
        gone.1
    );
    let id = dma_domain::DateId(uuid::Uuid::new_v4());
    // Absent, then a link that starts it.
    let chain = film::Chain {
        links: vec![
            Arc::new(Link(
                "cloud-run-gpu",
                Some(film::CloudRun::missing("j", 404)),
                true,
            )),
            Arc::new(Link("gce", None, false)),
        ],
    };
    chain.start(film::STAY, id, "t").await.unwrap();
    // Absent and unavailable: the unavailable link's reason is reported, whatever the order.
    for links in [
        vec![
            Arc::new(Link(
                "cloud-run-gpu",
                Some(film::CloudRun::missing("j", 403)),
                true,
            )) as Arc<dyn Dispatch>,
            Arc::new(Link(
                "gce",
                Some(dma_server::ApiError::unavailable("no capacity")),
                false,
            )),
        ],
        vec![
            Arc::new(Link(
                "gce",
                Some(dma_server::ApiError::unavailable("no capacity")),
                false,
            )) as Arc<dyn Dispatch>,
            Arc::new(Link(
                "cloud-run-gpu",
                Some(film::CloudRun::missing("j", 403)),
                true,
            )),
        ],
    ] {
        let e = film::Chain { links }
            .start(film::WHOLE, id, "t")
            .await
            .unwrap_err();
        assert_eq!(e.1, "no capacity");
    }
    // Only absent links: that is what is reported.
    let e = film::Chain {
        links: vec![Arc::new(Link(
            "cloud-run-gpu",
            Some(film::CloudRun::missing("j", 404)),
            true,
        ))],
    }
    .start(film::STRETCH, id, "t")
    .await
    .unwrap_err();
    assert!(film::absent(&e));
}

/// 13:14:7i: a try whose date was erased mid-render (2026-12-11: the sign-up harness's purge took a live trial's
/// date while its second try was sending the reel) is told 410 Gone, so the worker stops quietly instead of reading
/// a bare 403 as a refused ticket; a stranger's bearer still learns nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_try_whose_date_was_erased_is_told_it_is_gone() {
    use dma_server::store::{AgentRecord, DateRecord, FilmJobRecord, StoreExt};
    let (state, videos, tickets) = world().await;
    publish_art(&videos).await;
    let (app, date) = finished(state.clone()).await;
    let ticket = tickets.last();
    let (st, v) = call(&app, "POST", "/api/v1/worker/film/claim", &ticket, Value::Null).await;
    assert_eq!(st, 200, "{v}");
    let (st, _) = call(&app, "POST", &format!("/api/v1/worker/film/{date}/progress?attempt=1"), &ticket,
        json!({"stage": "rendering", "frames_done": 1, "frames_total": 10})).await;
    assert_eq!(st, 200);

    // A participant's account is erased, as the purge erased the trial's.
    let t: DateRecord = state.store.load(&date).await.unwrap().unwrap();
    let a: AgentRecord = state.store.load(&t.agents[0].to_string()).await.unwrap().unwrap();
    dma_server::store::erase::erase_human(&state, a.human).await.unwrap();
    assert!(state.store.load::<FilmJobRecord>(&date).await.unwrap().is_none());

    let body = json!({"name": "poster.jpg", "size": 2000, "stage": "rendering", "frames_done": 2, "frames_total": 10});
    for what in ["progress", "reel", "reel/finished", "finished", "pause", "upload", "fail"] {
        let path = format!("/api/v1/worker/film/{date}/{what}?attempt=1");
        let (st, v) = call(&app, "POST", &path, &ticket, body.clone()).await;
        assert_eq!(st, 410, "{what} with the ticket: {v}");
        assert_eq!(v["error"], film::GONE, "{what}");
        assert_eq!(call(&app, "POST", &path, WORKER, body.clone()).await.0, 410, "{what} with the worker token");
        // Another date's ticket, or a made-up bearer, gets what it got before.
        let stranger = format!("ft_{}_{}", uuid::Uuid::new_v4(), "0".repeat(64));
        assert_eq!(call(&app, "POST", &path, &stranger, body.clone()).await.0, 403, "{what} with a stranger's ticket");
        assert_eq!(call(&app, "POST", &path, "nonsense", body.clone()).await.0, 403, "{what} with a made-up bearer");
    }
    // The worker reads 410 as "stop quietly".
    assert!(dma_film::work::stop_for(410).is_some_and(|e| e.is::<dma_film::work::Gone>()));
}
